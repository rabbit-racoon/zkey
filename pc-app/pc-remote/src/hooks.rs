//! 7.7：把 LL 钩子与全局热键接入主循环（统一投 `AppEvent`）。
//!
//! 设计要点（plan §7「单一消息循环 + 单一写者」在输入侧的落地）：
//! - **钩子回调零锁零 IO**：`HookBridge` 实现 [`input_hook::HookSink`]，只做两件事——
//!   读原子位判断 `is_capturing`、用 `try_send` 把 `FrameBatch` / `Event` 投到主线程的
//!   `SyncSender<AppEvent>`。绝不碰互斥锁、绝不读写串口（否则 LL 钩子被 Windows 静默卸载）。
//! - **热键双保险**：`HotkeyHandle` 起独立线程跑 `RegisterHotKey` 消息泵，把 `WM_HOTKEY`
//!   经 [`hotkey::id_to_event`] 映射成 `Event::Capture/Release` 同样投给主线程。
//!   钩子与热键都投同一事件，但状态机对「重复 Capture / 重复 Release」是**幂等**的
//!   （`state-machine` 已固化用例），因此双重信号不会产生副作用。
//! - **干净卸载**：`Drop` 各自向子线程投 `WM_QUIT` 并 join；`input_hook::HookGuard` 的
//!   `Drop` 同理。主循环在 [`shutdown_plan`] 的 `UninstallHooks` / `UnregisterHotkeys` 步骤
//!   显式 `take()` 触发，保证退出前钩子/热键已注销。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use hid_translator::FrameBatch;
use hotkey::spec::HotkeySpec;
use input_hook::HookSink;
use pc_remote::runtime::AppEvent;
use state_machine::Event;

/// 8.2：钩子 / 热键 → 主循环的 `AppEvent` 通道**溢出丢弃计数**。
///
/// ⚠️ 语义区分（8.1 真机实测移交，三者不可混用、不可相加）：
/// - `dropped_events`：**PC 侧** `SyncSender::try_send` 失败（本计数）。
/// - `[STAT] dropped`：`serial-com::link` 的**上行协议解析**丢弃（坏字节 / 未知帧）。
/// - 固件 `dropped ... not connected`：BLE 未连时固件侧丢 HID 报告（PC 侧不可见）。
///
/// 钩子线程只调 [`DropCounter::record`]（一次 `Relaxed fetch_add`），严守「零锁零 IO」红线；
/// 读取与打印只在主线程的 `[STAT]` / 退出摘要里发生。
#[derive(Clone, Debug, Default)]
pub struct DropCounter(Arc<AtomicU64>);

impl DropCounter {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU64::new(0)))
    }

    /// 记录一次丢弃（钩子 / 热键线程调用）。
    #[inline]
    pub fn record(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// 读取累计丢弃数（主线程调用）。
    pub fn load(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// A6：主线程 → 热键线程的事务命令。
///
/// 因为 `RegisterHotKey(hWnd=NULL)` 绑定调用线程的消息队列，注销/重注册**必须**在热键线程内
/// 完成（红线 2）：主线程只通过 [`HotkeyHandle::command`] 发命令 + 等回执，绝不直接调 Win32。
// A6 阶段命令由热键线程内部执行、主循环接线在 A7，故变体暂未在别处构造。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCommand {
    /// 注销本程序当前两个热键（弹窗打开前调用，避免探测时误判自己的另一热键为冲突）。
    Pause,
    /// 用新组合替换注册（内部先注销旧键，再注册两个新键）。
    Apply((HotkeySpec, HotkeySpec)),
    /// 回滚到 `spawn` 时的初始组合（事务失败/取消时恢复）。
    Resume,
    /// 干净退出消息泵（可选；`Drop` 的 `WM_QUIT` 是主路径）。
    Shutdown,
}

/// A6：热键线程对每条 [`HotkeyCommand`] 的回执。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyReply {
    /// 命令执行成功。
    Ok,
    /// 命令执行失败（携带 Win32 错误文本）。
    Err(String),
}

/// A6：热键注册后端的抽象（跨平台）。
///
/// Windows 侧由 `HotkeySet` 实现（注册/注销都走 `RegisterHotKey`，线程亲和）；单测用 Fake
/// 记录调用序列。抽出 trait 的目的：让「命令如何改变注册状态」成为**可单测的纯逻辑**，
/// 线程代码与测试共用同一函数 [`execute_hotkey_command`]，避免语义漂移。
pub trait HotkeyRegistrar {
    /// 注销当前已注册的全部热键（幂等：未注册时调用也应安全返回）。
    fn unregister_all(&mut self);
    /// 注册一对新热键（接管, 释放）。失败返回错误文本。
    fn register(&mut self, specs: (HotkeySpec, HotkeySpec)) -> Result<(), String>;
}

/// A6：在给定注册后端上执行一条事务命令，返回回执（跨平台纯逻辑）。
///
/// 语义（对应清单 D7 / A6 线程事务）：
/// - `Pause` / `Shutdown`：注销全部（弹窗打开期间 OS 层无本程序热键），回 `Ok`；
/// - `Apply(new)`：**先注销旧的再注册新的**（防止只注册一半残留），成功回 `Ok`，失败回 `Err`；
/// - `Resume`：先注销再注册 `initial`（回滚到事务前的初始组合）。
///
/// ⚠️ 调用方须保证本函数只在热键线程内被调用（`RegisterHotKey` 线程亲和红线 2）。
#[inline]
pub fn execute_hotkey_command<R: HotkeyRegistrar>(
    reg: &mut R,
    cmd: HotkeyCommand,
    initial: (HotkeySpec, HotkeySpec),
) -> HotkeyReply {
    match cmd {
        HotkeyCommand::Pause | HotkeyCommand::Shutdown => {
            reg.unregister_all();
            HotkeyReply::Ok
        }
        HotkeyCommand::Apply(new) => {
            reg.unregister_all();
            match reg.register(new) {
                Ok(()) => HotkeyReply::Ok,
                Err(e) => HotkeyReply::Err(e),
            }
        }
        HotkeyCommand::Resume => {
            reg.unregister_all();
            match reg.register(initial) {
                Ok(()) => HotkeyReply::Ok,
                Err(e) => HotkeyReply::Err(e),
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::mpsc::{self, SyncSender as CmdSender};
    use std::time::Duration;

    use hotkey::{id_to_event, HotkeySet};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_APP,
        WM_HOTKEY, WM_QUIT,
    };

    const WM_HOTKEY_U32: u32 = WM_HOTKEY;
    /// A6：主线程用它唤醒热键线程的消息泵，以便泵内 `try_recv` 事务命令。
    const WM_HOTKEY_COMMAND: u32 = WM_APP + 1;
    /// 命令回执等待上限（防热键线程异常卡死时主线程永久阻塞）。
    const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

    /// A6：命令通道元素 =（命令, 该命令的一次性回执 sender）。
    type CommandEnvelope = (HotkeyCommand, CmdSender<HotkeyReply>);

    /// 钩子 → 主循环的桥：线程间只靠原子位（捕获态快照）+ 单向 channel。
    pub struct HookBridge {
        capturing: Arc<AtomicBool>,
        tx: SyncSender<AppEvent>,
        /// 8.2：通道溢出丢弃计数（共享句柄；主线程读、钩子线程只 fetch_add）。
        drops: DropCounter,
    }

    impl HookBridge {
        pub fn new(
            capturing: Arc<AtomicBool>,
            tx: SyncSender<AppEvent>,
            drops: DropCounter,
        ) -> Self {
            HookBridge { capturing, tx, drops }
        }
    }

    impl HookSink for HookBridge {
        fn is_capturing(&self) -> bool {
            // 快照读：钩子回调绝不锁，避免被卡顿后遭系统卸载。
            self.capturing.load(Ordering::Relaxed)
        }

        fn emit_frames(&mut self, batch: &FrameBatch) {
            // `FrameBatch` 是 `Copy`：拷贝后投出，不阻塞钩子回调。
            // 8.2：通道满 / 接收端已走不再「静默」——只做原子计数，绝不在钩子线程打日志。
            if self.tx.try_send(AppEvent::Frames(*batch)).is_err() {
                self.drops.record();
            }
        }

        fn signal(&mut self, ev: Event) {
            if self.tx.try_send(AppEvent::Hotkey(ev)).is_err() {
                self.drops.record();
            }
        }
    }

    /// `HotkeySet` 的 Windows 注册后端：把注册状态存进 `Option`，`unregister_all` 即 take+drop
    /// （`HotkeySet::drop` 会 `UnregisterHotKey`），保证注销/重注册都在本线程完成。
    struct WinRegistrar {
        set: Option<HotkeySet>,
    }

    impl HotkeyRegistrar for WinRegistrar {
        fn unregister_all(&mut self) {
            // take() → Option::None → 旧 set Drop → 注销两个旧 id（幂等）。
            self.set = None;
        }

        fn register(&mut self, specs: (HotkeySpec, HotkeySpec)) -> Result<(), String> {
            let set = HotkeySet::register(specs).map_err(|e| format!("{e:?}"))?;
            self.set = Some(set);
            Ok(())
        }
    }

    /// 全局热键把手：持有命令通道，事务由热键线程在同一线程内执行。
    ///
    /// - [`HotkeyHandle::command`] 发命令 + 唤醒 + 等回执（跨平台接口在 `win` 内实现）；
    /// - `Drop` 向线程投 `WM_QUIT` 并 join，线程退出时 `WinRegistrar.set` 自然 Drop → 注销热键。
    pub struct HotkeyHandle {
        tid: Arc<Mutex<Option<u32>>>,
        thread: Option<JoinHandle<()>>,
        /// 命令通道：每条命令自带 `sync_channel(1)` 的一次性回执，避免多命令回执错位。
        cmd_tx: mpsc::Sender<CommandEnvelope>,
        /// 事务前加载的初始组合（`Resume` 回滚目标）；`Copy` 值，主线程也留一份仅作日志。
        initial: (HotkeySpec, HotkeySpec),
    }

    impl HotkeyHandle {
        /// 按配置注册接管 / 释放热键并在独立线程跑消息泵（hotkey-config A3/A6）。
        ///
        /// `specs` 来自 `config.toml [hotkeys]`；注册/注销/重注册在该线程内完成（`RegisterHotKey`
        /// 的 hWnd=NULL 线程亲和约束）。初始注册失败不致命——线程仍启动并接受后续 `Apply`
        /// （钩子是主入口，热键只是双保险）。
        pub fn spawn(
            tx: SyncSender<AppEvent>,
            drops: DropCounter,
            specs: (HotkeySpec, HotkeySpec),
        ) -> Result<Self, String> {
            let tid: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
            let tid_in = Arc::clone(&tid);
            let (cmd_tx, cmd_rx): (mpsc::Sender<CommandEnvelope>, mpsc::Receiver<CommandEnvelope>) =
                mpsc::channel();

            let handle = thread::spawn(move || {
                // 记录线程 id，供主线程投递 WM_HOTKEY_COMMAND / WM_QUIT 唤醒消息泵。
                let my_tid = unsafe { GetCurrentThreadId() };
                *tid_in.lock().unwrap_or_else(|p| p.into_inner()) = Some(my_tid);

                let mut reg = WinRegistrar { set: None };
                if let Err(e) = reg.register(specs) {
                    pc_remote::log_warn!(
                        "[HOTKEY] 初始 RegisterHotKey 失败（热键线程仍运行，可 Apply 重试）：{e}"
                    );
                }

                // 自定义泵：WM_HOTKEY → 投事件；WM_HOTKEY_COMMAND → drain 命令并回执；
                // WM_QUIT → 干净 break（避免 HotkeySet::run 的 unreachable 恐慌）。
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, HWND::default(), 0, 0).0 != 0 {
                        if msg.message == WM_HOTKEY_U32 {
                            if let Some(ev) = id_to_event(msg.wParam.0 as i32) {
                                // 8.2：热键信号丢弃同样计数（低频但丢失影响大）。
                                if tx.try_send(AppEvent::Hotkey(ev)).is_err() {
                                    drops.record();
                                }
                            }
                        } else if msg.message == WM_HOTKEY_COMMAND {
                            // 一次性 drain 当前所有命令（休止期通常命令很少）。每条都在同一线程
                            // 执行 execute_hotkey_command → 注册/注销线程亲和红线守住。
                            while let Ok((cmd, reply_tx)) = cmd_rx.try_recv() {
                                let is_shutdown = matches!(cmd, HotkeyCommand::Shutdown);
                                let reply = execute_hotkey_command(&mut reg, cmd, specs);
                                let _ = reply_tx.send(reply);
                                if is_shutdown {
                                    // Shutdown 回执已发，退出泵；set 随 reg Drop 注销。
                                    return;
                                }
                            }
                        }
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                }
                // 收到 WM_QUIT → 循环结束 → `reg.set` Drop → 注销热键。
            });
            Ok(HotkeyHandle {
                tid,
                thread: Some(handle),
                cmd_tx,
                initial: specs,
            })
        }

        /// A6：向热键线程发一条事务命令并等待回执。
        ///
        /// 用 `PostThreadMessageW(WM_HOTKEY_COMMAND)` 唤醒阻塞在 `GetMessageW` 的泵（命令数据
        /// 走 channel，唤醒走消息，避免用窗口/定时器）；`recv_timeout` 防止线程异常卡死时主线程
        /// 永久阻塞。返回 `HotkeyReply::Err` 表示命令未成功（主线程事务据此决定是否回滚）。
        ///
        /// A6 阶段本方法尚未被主循环调用（命令事务接线属 A7），故标注以保留此公共 API。
        #[allow(dead_code)]
        pub fn command(&self, cmd: HotkeyCommand) -> HotkeyReply {
            let (reply_tx, reply_rx) = mpsc::sync_channel::<HotkeyReply>(1);
            if self.cmd_tx.send((cmd, reply_tx)).is_err() {
                return HotkeyReply::Err("热键线程已退出，命令无法送达".to_string());
            }
            let tid: Option<u32> = match self.tid.lock() {
                Ok(g) => *g,
                Err(poisoned) => *poisoned.into_inner(),
            };
            if let Some(tid) = tid {
                unsafe {
                    let _ = PostThreadMessageW(
                        tid,
                        WM_HOTKEY_COMMAND,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            match reply_rx.recv_timeout(REPLY_TIMEOUT) {
                Ok(reply) => reply,
                Err(_) => HotkeyReply::Err(format!("{cmd:?} 等待热键线程回执超时")),
            }
        }

        /// 事务前加载的初始热键组合（供 A7 主线程在失败路径打日志/断言）。
        #[allow(dead_code)]
        pub fn initial_specs(&self) -> (HotkeySpec, HotkeySpec) {
            self.initial
        }
    }

    impl Drop for HotkeyHandle {
        fn drop(&mut self) {
            // 8.2：Mutex poison 不能在 Drop 里 unwrap（double-panic → abort）。
            let tid: Option<u32> = match self.tid.lock() {
                Ok(g) => *g,
                Err(poisoned) => *poisoned.into_inner(),
            };
            if let Some(tid) = tid {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(h) = self.thread.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(windows)]
pub use win::{HookBridge, HotkeyHandle};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// 8.2：计数器初值 0、record 递增、Clone 共享同一句柄（主线程读 / 钩子线程写）。
    #[test]
    fn drop_counter_starts_at_zero_and_clones_share_state() {
        let c = DropCounter::new();
        assert_eq!(c.load(), 0);
        let c2 = c.clone();
        c2.record();
        c2.record();
        assert_eq!(c.load(), 2);
        assert_eq!(c2.load(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn hook_bridge_counts_channel_full_and_disconnected_receiver() {
        let capturing = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::sync_channel::<AppEvent>(1);
        let drops = DropCounter::new();
        let mut bridge = HookBridge::new(Arc::clone(&capturing), tx.clone(), drops.clone());

        // 成功投递不计数。
        bridge.emit_frames(&FrameBatch::new());
        assert_eq!(drops.load(), 0, "成功投递不得计为丢弃");
        assert!(rx.try_recv().is_ok());

        // 填满通道后再投：帧批次 + 热键信号各计 1 次。
        tx.send(AppEvent::HeartbeatTimeout).unwrap();
        bridge.emit_frames(&FrameBatch::new());
        assert_eq!(drops.load(), 1);
        bridge.signal(Event::Capture);
        assert_eq!(drops.load(), 2, "signal 丢弃也要计数");

        // 腾出空位后继续投递，计数不再增长。
        let _ = rx.try_recv();
        bridge.emit_frames(&FrameBatch::new());
        assert_eq!(drops.load(), 2);

        // 接收端已走：两种投递都计为丢弃。
        drop(rx);
        bridge.emit_frames(&FrameBatch::new());
        bridge.signal(Event::Release);
        assert_eq!(drops.load(), 4);
    }

    #[cfg(windows)]
    #[test]
    fn hook_bridge_is_capturing_reads_atomic_snapshot() {
        let capturing = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = mpsc::sync_channel::<AppEvent>(1);
        let bridge = HookBridge::new(Arc::clone(&capturing), tx, DropCounter::new());
        assert!(!bridge.is_capturing());
        capturing.store(true, Ordering::Relaxed);
        assert!(bridge.is_capturing());
    }

    // ---- hotkey-config A6：热键线程事务命令序列（Fake registrar，跨平台）----
    /// Fake 记录所有 register/unregister 调用，并可注入注册失败，验证事务语义。
    struct FakeRegistrar {
        /// 操作序列："U" = unregister_all, "R:<spec>" = register。
        log: Vec<String>,
        /// 注册次数达到该值时返回失败（模拟被占用）。
        fail_on_register: Option<usize>,
        registers: usize,
    }

    impl FakeRegistrar {
        fn new() -> Self {
            FakeRegistrar {
                log: Vec::new(),
                fail_on_register: None,
                registers: 0,
            }
        }
    }

    impl HotkeyRegistrar for FakeRegistrar {
        fn unregister_all(&mut self) {
            self.log.push("U".to_string());
        }

        fn register(&mut self, specs: (HotkeySpec, HotkeySpec)) -> Result<(), String> {
            self.registers += 1;
            if self.fail_on_register == Some(self.registers) {
                self.log.push("R:FAIL".to_string());
                return Err("占用".to_string());
            }
            self.log.push(format!("R:{},{}", specs.0, specs.1));
            Ok(())
        }
    }

    fn cap() -> HotkeySpec {
        hotkey::spec::DEFAULT_CAPTURE
    }
    fn rel() -> HotkeySpec {
        hotkey::spec::DEFAULT_RELEASE
    }
    fn custom() -> HotkeySpec {
        hotkey::spec::parse("Ctrl+Alt+Shift+K").unwrap()
    }

    #[test]
    fn a6_pause_unregisters_only() {
        let mut reg = FakeRegistrar::new();
        let reply = execute_hotkey_command(&mut reg, HotkeyCommand::Pause, (cap(), rel()));
        assert_eq!(reply, HotkeyReply::Ok);
        assert_eq!(reg.log, ["U"], "Pause 只注销，不注册");
    }

    #[test]
    fn a6_apply_unregisters_old_then_registers_new() {
        let mut reg = FakeRegistrar::new();
        let new = (custom(), rel());
        let reply = execute_hotkey_command(&mut reg, HotkeyCommand::Apply(new), (cap(), rel()));
        assert_eq!(reply, HotkeyReply::Ok);
        assert_eq!(
            reg.log,
            vec!["U".to_string(), format!("R:{},{}", new.0, new.1)],
            "Apply 必须先注销旧键再注册新键"
        );
    }

    #[test]
    fn a6_resume_restores_initial_specs() {
        let mut reg = FakeRegistrar::new();
        let reply = execute_hotkey_command(&mut reg, HotkeyCommand::Resume, (cap(), rel()));
        assert_eq!(reply, HotkeyReply::Ok);
        assert_eq!(
            reg.log,
            vec!["U".to_string(), format!("R:{},{}", cap(), rel())],
            "Resume 必须回滚到 initial 组合"
        );
    }

    #[test]
    fn a6_apply_failure_returns_err_and_can_resume_rollback() {
        let mut reg = FakeRegistrar::new();
        reg.fail_on_register = Some(1); // 第一次注册（Apply）失败
        let bad = execute_hotkey_command(&mut reg, HotkeyCommand::Apply((custom(), rel())), (cap(), rel()));
        assert!(matches!(bad, HotkeyReply::Err(_)), "被占用应返回 Err");
        assert_eq!(reg.log, ["U", "R:FAIL"], "Apply 失败后不应留下半注册状态");
        // 失败路径回滚：Resume 再注册 initial（第二次注册，不受 fail_on_register=1 影响）。
        let rollback = execute_hotkey_command(&mut reg, HotkeyCommand::Resume, (cap(), rel()));
        assert_eq!(rollback, HotkeyReply::Ok);
        assert_eq!(reg.log.last().unwrap(), &format!("R:{},{}", cap(), rel()));
    }

    #[test]
    fn a6_shutdown_unregisters_only() {
        let mut reg = FakeRegistrar::new();
        let reply = execute_hotkey_command(&mut reg, HotkeyCommand::Shutdown, (cap(), rel()));
        assert_eq!(reply, HotkeyReply::Ok);
        assert_eq!(reg.log, ["U"], "Shutdown 只注销，不留残留");
    }
}
