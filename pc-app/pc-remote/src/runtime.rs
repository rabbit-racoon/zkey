//! 编排层纯逻辑内核（阶段 7.4）。
//!
//! 把「事件进来 → 状态机迁移 → 该做哪些动作」做成**不依赖 Windows** 的 [`Runtime`]，
//! 全部副作用经 [`Host`] trait 外抛。这样阶段 7 最复杂、最容易出错的 `Effects` 兑现表
//! 可以在 `FakeHost` 上逐条断言——托盘/串口那层只剩薄薄一层 IO（7.5–7.7）。
//!
//! ## 契约
//!
//! - **状态唯一事实来源**是 [`Machine`]；本文件不另设「是否捕获」的布尔字段。
//! - **时间外部注入**：`handle` / `should_ping` / `heartbeat_timed_out` 全部收 `now: u64`
//!   （红线：`Heartbeat` 不调 `Instant::now()`，见 `docs/phase5.md` 附 2）。
//! - **只有 Capturing 才转发帧**（阶段 4 契约）：`AppEvent::Frames` 在非捕获态整批丢弃。
//! - `Translator::reset()` 返回的批次**必须写出**（含 `RELEASE_ALL`），否则本地清槽而
//!   手机端残留按下键（阶段 6 §6.6 红线）。

use hid_translator::{Config, FrameBatch, Translator};
use serial_com::heartbeat::Heartbeat;
use serial_com::link::LinkEvent;
use serial_protocol::{release_all, Encoded, ERR_KBD_FULL};
use state_machine::{BleLink, Effect, Effects, Event, Machine, State, TrayState};
use tray::TrayAction;

/// 汇聚到主线程的统一事件（各条线程只投事件，不直接改状态）。
///
/// ⚠️ 线程约定（docs/phase7.md 附 1）：钩子 / 热键 / 串口线程**只投事件**，
/// `Machine` / `Translator` / 串口写句柄只在主线程。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppEvent {
    /// 串口线程打开 COM 成功（句柄随后移交主线程）。
    UsbConnected,
    /// 拔线 / IO 错误 / 重连放弃。
    UsbDisconnected,
    /// `ComLink::feed` 解出的上行事件（PONG→`BleLink`、NACK、`Unexpected`）。
    Link(LinkEvent),
    /// 心跳看门狗判定 PING 无 PONG。
    HeartbeatTimeout,
    /// 热键线程 / LL 钩子内的 K、Q 信号（仅 `Capture` / `Release` 有意义）。
    Hotkey(Event),
    /// 钩子线程翻译出的帧批次（仅在 Capturing 才写出）。
    Frames(FrameBatch),
    /// 托盘菜单 / 双击动作。
    Tray(TrayAction),
    /// 退出请求（编排层保证：若仍在捕获，先兑现一次 Release 再退出）。
    Quit,
}

/// 阶段 8.1：主循环是否应**忽略**这个事件（心跳误报保护，防回退红线）。
///
/// 阶段 7 收口时真机验收暴露的致命 BUG：`HeartbeatTimeout ≡ UsbDisconnected`
/// 会把 `Capturing` 静默打到 `Disconnected`；手机一连上，固件在 BLE 握手期
/// 可能暂停状态广播 / >4s 不回 PONG，正好踩中这条路径（且 `Capture` 从
/// `Disconnected` 是 no-op，再按 K 也救不回来）。
///
/// 抽出纯函数的理由：这条修复原本埋在 `main.rs` 的 `if` 里，无法被自动断言，
/// 后续重构极易被「让超时生效」的冲动删掉。行为与原判断完全一致：
///
/// - 句柄存活（`has_port = true`）+ `HeartbeatTimeout` → **忽略**；
/// - 句柄已关（`has_port = false`，说明 `poll_rx` 已判真断线）→ **不忽略**，
///   让状态机正常收尾（心跳忽略绝不能掩盖真断线）；
/// - 其它事件一律不忽略。
///
/// 真断连的正规路径：`poll_rx → Lost → drop_port + notify_lost → 串口线程
/// 发 UsbDisconnected`（7.5），与心跳无关。
pub fn should_ignore_heartbeat_timeout(ev: AppEvent, has_port: bool) -> bool {
    has_port && matches!(ev, AppEvent::HeartbeatTimeout)
}

/// 编排层的全部副作用出口（测试注入 `FakeHost` 记录动作序列）。
///
/// ⚠️ 红线：不得在此出现 `SerialPortWriter` 之类的真实 IO 类型——否则纯逻辑测试被迫拉真实串口。
pub trait Host {
    /// 写出一帧到串口（唯一写出口）。
    fn write_frame(&mut self, f: &Encoded);
    /// 打开 / 关闭输入钩子（阶段 7 简化为「写帧门控」的原子位）。
    fn set_hooks(&mut self, on: bool);
    /// 刷新托盘（tooltip + 菜单可用项）。
    fn update_tray(&mut self, s: TrayState);
    /// 心跳启停。
    fn heartbeat(&mut self, on: bool);

    /// 8.2：每个 `Effect` 兑现**之前**的可观测钩子（默认空，不破坏既有 `FakeHost`）。
    ///
    /// 解决 8.1 真机实测移交的「状态迁移 / 清槽帧在日志里完全不可见」缺口：
    /// `RealHost` 实现它打印 `[EFFECT] ...`，`Runtime` 不必直接碰日志。
    /// ⚠️ 只在主线程调用；钩子线程不得触碰。
    fn on_effect(&mut self, _e: Effect) {}
}

/// `handle` 的结果：`Quit` 表示请求退出主循环。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Continue,
    Quit,
}

// ---- 优雅退出（7.6）：纯逻辑，可单测 ----

/// 退出时要依次执行的资源卸载步骤。
///
/// 抽出纯函数的理由：「先释放再关串口」这个顺序是**防手机端卡键**的红线
/// （`RELEASE_ALL` 必须在串口关闭前发出），值得被自动断言而不是埋在 `main` 里。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShutdownStep {
    /// 仍在捕获 → 先兑现一次 Release（含 `RELEASE_ALL` + 清槽）。
    ReleaseCapture,
    /// 卸载 LL 钩子（`HookGuard` 的 `Drop`，7.7 接线后生效）。
    UninstallHooks,
    /// 注销全局热键（7.7 接线后生效）。
    UnregisterHotkeys,
    /// 停心跳（不再发 PING）。
    StopHeartbeat,
    /// 关串口句柄。
    CloseSerial,
    /// 隐藏托盘图标。
    HideTray,
    /// 收口：停串口链路线程并 join。
    JoinSerialWorker,
}

/// 按当前是否在捕获，给出有序的退出步骤。
pub fn shutdown_plan(is_capturing: bool) -> Vec<ShutdownStep> {
    let mut v = Vec::new();
    if is_capturing {
        v.push(ShutdownStep::ReleaseCapture);
    }
    v.extend_from_slice(&[
        ShutdownStep::UninstallHooks,
        ShutdownStep::UnregisterHotkeys,
        ShutdownStep::StopHeartbeat,
        ShutdownStep::CloseSerial,
        ShutdownStep::HideTray,
        ShutdownStep::JoinSerialWorker,
    ]);
    v
}

/// 编排内核：状态机 + 翻译器 + 心跳看门狗。
pub struct Runtime {
    machine: Machine,
    translator: Translator,
    hb: Heartbeat,
}

impl Runtime {
    pub fn new() -> Self {
        Self::with_config(Config::default(), Heartbeat::with_defaults())
    }

    /// 阶段 8.3：把 `config.toml` 的翻译器参数与心跳周期注入编排内核。
    ///
    /// `Heartbeat::new(interval, timeout)` 的契约（timeout 严格大于 interval）由
    /// `config::AppConfig::validate` 保证；默认值路径仍走 [`Runtime::new`]，
    /// 阶段 7 的既有断言不受影响。
    pub fn with_config(translator: Config, hb: Heartbeat) -> Self {
        Runtime {
            machine: Machine::new(),
            translator: Translator::new(translator),
            hb,
        }
    }

    /// 当前主状态（唯一事实来源）。
    pub fn state(&self) -> State {
        self.machine.state()
    }

    /// 是否正在捕获（阶段 7 判断「要不要发帧」的唯一依据）。
    pub fn is_capturing(&self) -> bool {
        self.machine.is_capturing()
    }

    /// BLE 链路（独立字段，不参与主迁移）。
    pub fn ble(&self) -> BleLink {
        self.machine.ble()
    }

    /// 是否该发下一个 PING（副作用由主循环兑现，此处只判时刻）。
    pub fn should_ping(&self, now: u64) -> bool {
        self.hb.should_ping(now)
    }

    /// 推进心跳时钟；`true` = 超时（主循环据此投 [`AppEvent::HeartbeatTimeout`]）。
    pub fn heartbeat_timed_out(&mut self, now: u64) -> bool {
        self.hb.tick(now).is_some()
    }

    /// 翻译器（钩子线程产帧之外的场景用，如本地按键维护 6KRO 槽）。
    pub fn translator(&mut self) -> &mut Translator {
        &mut self.translator
    }

    /// 处理一个事件：喂状态机 → 兑现 `Effects` → 返回是否请求退出。
    pub fn handle(&mut self, ev: AppEvent, host: &mut dyn Host, now: u64) -> Outcome {
        match ev {
            AppEvent::UsbConnected => {
                let fx = self.machine.handle(Event::UsbConnected);
                self.apply(fx, host, now);
            }
            AppEvent::UsbDisconnected => {
                let fx = self.machine.handle(Event::UsbDisconnected);
                self.apply(fx, host, now);
            }
            AppEvent::HeartbeatTimeout => {
                let fx = self.machine.handle(Event::HeartbeatTimeout);
                self.apply(fx, host, now);
            }
            AppEvent::Link(le) => match le {
                LinkEvent::BleLink { .. } => {
                    // PONG 是「设备还活着」的证据：先续命，再让状态机更新 BLE 字段。
                    self.hb.on_pong(now);
                    if let Some(e) = le.to_state_event() {
                        let fx = self.machine.handle(e);
                        self.apply(fx, host, now);
                    }
                }
                // KBD_FULL(0x05)：固件 6 键槽满 → 本地清槽 + 强制全松（phase5 留给编排层的动作）。
                LinkEvent::Nack { err, .. } if err == ERR_KBD_FULL => {
                    let b = self.translator.reset();
                    for f in b.iter() {
                        let f = *f;
                        host.write_frame(&f);
                    }
                    let ra = release_all();
                    host.write_frame(&ra);
                }
                // 其它 NACK / Unexpected：仅诊断，不打断链路（与 ComLink::feed 吞错误同款红线）。
                LinkEvent::Nack { .. } | LinkEvent::Unexpected { .. } => {}
            },
            AppEvent::Hotkey(e) => match e {
                Event::Capture | Event::Release => {
                    let fx = self.machine.handle(e);
                    self.apply(fx, host, now);
                }
                // 其它 Event 不该从热键/钩子进来，忽略（状态机事件集合是封闭的）。
                _ => {}
            },
            AppEvent::Frames(batch) => {
                // 只有 Capturing 才转发（阶段 4 契约）；非捕获态整批丢弃，绝不误发。
                if self.machine.is_capturing() {
                    for f in batch.iter() {
                        let f = *f;
                        host.write_frame(&f);
                    }
                }
            }
            AppEvent::Tray(a) => {
                let e = match a {
                    TrayAction::Capture => Some(Event::Capture),
                    TrayAction::Release => Some(Event::Release),
                    // 双击：按当前状态折叠（托盘层不持有状态，编排层才是唯一事实来源）
                    TrayAction::Toggle => Some(if self.machine.is_capturing() {
                        Event::Release
                    } else {
                        Event::Capture
                    }),
                    // Quit 单独走退出流程（含「捕获中先释放」）
                    TrayAction::Quit => None,
                    // 阶段 8：鼠标速度是**纯运行时配置**，不进状态机 —— 主循环在投事件前
                    // 已直接处理（写共享原子量 + 刷新菜单勾选）。此处提前返回 `Continue`
                    // 兜底，绝不落进 `None → shutdown` 分支（那会被误判成退出）。
                    TrayAction::SetMoveScale(_) => return Outcome::Continue,
                    // 8.3：开机自启同样与捕获状态无关（写 HKCU Run + 回写配置），
                    // 若真漏进这里也只当空操作，绝不误触发退出。
                    TrayAction::ToggleAutostart => return Outcome::Continue,
                    // hotkey-config A4：改键请求由主循环在投递前 `continue` 消费（A7 接线）。
                    // 若真漏进这里也只当空操作，绝不落进 `None → shutdown` 分支。
                    TrayAction::ConfigureCaptureHotkey | TrayAction::ConfigureReleaseHotkey => {
                        return Outcome::Continue
                    }
                };
                match e {
                    Some(ev) => {
                        let fx = self.machine.handle(ev);
                        self.apply(fx, host, now);
                    }
                    None => return self.shutdown(host, now),
                }
            }
            AppEvent::Quit => return self.shutdown(host, now),
        }
        Outcome::Continue
    }

    /// 退出流程：若仍在捕获，先兑现一次 Release（含 `RELEASE_ALL` + 清槽），再返回 `Quit`。
    fn shutdown(&mut self, host: &mut dyn Host, now: u64) -> Outcome {
        if self.machine.is_capturing() {
            let fx = self.machine.handle(Event::Release);
            self.apply(fx, host, now);
        }
        Outcome::Quit
    }

    /// 逐个兑现 `state-machine` 产出的纯意图 `Effect`。
    fn apply(&mut self, fx: Effects, host: &mut dyn Host, now: u64) {
        for e in fx.iter() {
            // 8.2：兑现前先让宿主记录 / 打印，便于真机判据可观测（默认实现为空）。
            host.on_effect(*e);
            match e {
                Effect::EnableHooks => host.set_hooks(true),
                Effect::DisableHooks => host.set_hooks(false),
                Effect::SendReleaseAll => {
                    let f = release_all();
                    host.write_frame(&f);
                }
                // ⚠️ reset() 返回的批次**必须写出**（含 RELEASE_ALL），否则手机端残留按下键。
                Effect::ResetTranslator => {
                    let b = self.translator.reset();
                    for f in b.iter() {
                        let f = *f;
                        host.write_frame(&f);
                    }
                }
                Effect::UpdateTray(s) => host.update_tray(*s),
                Effect::StartHeartbeat => {
                    self.hb.arm(now);
                    host.heartbeat(true);
                }
                Effect::StopHeartbeat => {
                    self.hb.disarm();
                    host.heartbeat(false);
                }
            }
        }
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hid_translator::{InputEvent, KeyEvent};
    use serial_protocol::{key_down_plain, mouse_move, CMD_KEY_DOWN};

    /// 记录下来的宿主动作（FakeHost 的断言对象）。
    #[derive(Clone, PartialEq, Eq, Debug)]
    enum Action {
        Frame(Vec<u8>),
        Hooks(bool),
        Tray(TrayState),
        Heartbeat(bool),
    }

    /// 测试用宿主：只记录动作序列，不做任何 IO。
    #[derive(Default)]
    struct FakeHost {
        log: Vec<Action>,
    }

    impl Host for FakeHost {
        fn write_frame(&mut self, f: &Encoded) {
            self.log.push(Action::Frame(f.as_slice().to_vec()));
        }
        fn set_hooks(&mut self, on: bool) {
            self.log.push(Action::Hooks(on));
        }
        fn update_tray(&mut self, s: TrayState) {
            self.log.push(Action::Tray(s));
        }
        fn heartbeat(&mut self, on: bool) {
            self.log.push(Action::Heartbeat(on));
        }
    }

    const NOW: u64 = 1_000;

    fn frame_bytes(f: Encoded) -> Vec<u8> {
        f.as_slice().to_vec()
    }

    /// 把 Runtime 带到 `Capturing`（UsbConnected → Capture），返回已记录的动作。
    fn boot_to_capturing() -> (Runtime, FakeHost) {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
        assert_eq!(rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW), Outcome::Continue);
        assert_eq!(rt.state(), State::Capturing);
        (rt, h)
    }

    #[test]
    fn usb_connected_arms_heartbeat_and_updates_tray() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
        assert_eq!(
            h.log,
            vec![
                Action::Heartbeat(true),
                Action::Tray(TrayState::ConnectedIdle)
            ]
        );
        assert_eq!(rt.state(), State::ConnectedIdle);
    }

    #[test]
    fn usb_connected_is_idempotent() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
        h.log.clear();
        // 已连接态重复上报 = 幂等，零动作
        assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
        assert!(h.log.is_empty(), "重复 UsbConnected 不应有副作用：{:?}", h.log);
    }

    #[test]
    fn capture_enables_hooks_and_tray() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
        h.log.clear();
        assert_eq!(rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW), Outcome::Continue);
        assert_eq!(
            h.log,
            vec![Action::Hooks(true), Action::Tray(TrayState::Capturing)]
        );
        assert!(rt.is_capturing());
    }

    #[test]
    fn release_disables_hooks_and_flushes_keys() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        assert_eq!(rt.handle(AppEvent::Hotkey(Event::Release), &mut h, NOW), Outcome::Continue);
        let ra = frame_bytes(release_all());
        // DisableHooks → RELEASE_ALL → reset 批次（自带 RELEASE_ALL，幂等重复一次）→ 托盘
        assert_eq!(
            h.log,
            vec![
                Action::Hooks(false),
                Action::Frame(ra.clone()),
                Action::Frame(ra),
                Action::Tray(TrayState::Released),
            ]
        );
        assert_eq!(rt.state(), State::Released);
    }

    #[test]
    fn frames_are_written_when_capturing() {
        let (mut rt, mut h) = boot_to_capturing();
        let mut batch = FrameBatch::new();
        let f1 = key_down_plain(0x04); // HID 'a'
        let f2 = mouse_move(0, 10, -5);
        batch.push(f1).unwrap();
        batch.push(f2).unwrap();
        h.log.clear();

        assert_eq!(rt.handle(AppEvent::Frames(batch), &mut h, NOW), Outcome::Continue);
        assert_eq!(
            h.log,
            vec![
                Action::Frame(frame_bytes(f1)),
                Action::Frame(frame_bytes(f2))
            ],
            "捕获态必须逐帧写出且顺序一致"
        );
    }

    #[test]
    fn frames_are_dropped_when_not_capturing() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
        let mut batch = FrameBatch::new();
        batch.push(key_down_plain(0x04)).unwrap();
        h.log.clear();

        // ConnectedIdle（非捕获）：整批丢弃，零写出
        assert_eq!(rt.handle(AppEvent::Frames(batch), &mut h, NOW), Outcome::Continue);
        assert!(h.log.is_empty(), "非捕获态不得写出帧：{:?}", h.log);
    }

    #[test]
    fn ble_link_does_not_change_main_state() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        let _ = rt.handle(
            AppEvent::Link(LinkEvent::BleLink {
                connected: true,
                encrypted: true,
            }),
            &mut h,
            NOW,
        );
        assert_eq!(rt.state(), State::Capturing, "BLE 事件不得改主状态");
        assert!(rt.ble().connected && rt.ble().encrypted);
    }

    #[test]
    fn released_state_keeps_ble_link() {
        let (mut rt, mut h) = boot_to_capturing();
        let _ = rt.handle(
            AppEvent::Link(LinkEvent::BleLink {
                connected: true,
                encrypted: true,
            }),
            &mut h,
            NOW,
        );
        let _ = rt.handle(AppEvent::Hotkey(Event::Release), &mut h, NOW);
        assert_eq!(rt.state(), State::Released);
        assert!(
            rt.ble().connected && rt.ble().encrypted,
            "释放后 BLE 必须保持（plan §2 验收）"
        );
    }

    #[test]
    fn re_capture_after_release_needs_no_new_usb() {
        let (mut rt, mut h) = boot_to_capturing();
        let _ = rt.handle(AppEvent::Hotkey(Event::Release), &mut h, NOW);
        h.log.clear();
        // 释放后直接 Capture（无需再喂 UsbConnected，也无需手机重配对）
        assert_eq!(rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW), Outcome::Continue);
        assert_eq!(rt.state(), State::Capturing);
        assert_eq!(
            h.log,
            vec![Action::Hooks(true), Action::Tray(TrayState::Capturing)]
        );
    }

    #[test]
    fn heartbeat_timeout_returns_to_disconnected() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        assert_eq!(rt.handle(AppEvent::HeartbeatTimeout, &mut h, NOW), Outcome::Continue);
        assert_eq!(rt.state(), State::Disconnected);
        // 从 Capturing 断连：先停钩子 + 全松（防手机端卡键），再停心跳 + 刷新托盘。
        // 恰好 4 个 Effect —— 正是阶段 4 把 `Effects` 容量定为 4 的依据。
        let ra = frame_bytes(release_all());
        assert_eq!(
            h.log,
            vec![
                Action::Hooks(false),
                Action::Frame(ra),
                Action::Heartbeat(false),
                Action::Tray(TrayState::Disconnected),
            ]
        );
    }

    #[test]
    fn heartbeat_tick_reports_timeout_once() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, 0);
        assert!(rt.should_ping(2_000), "到周期应发 PING");
        assert!(!rt.heartbeat_timed_out(2_000), "未超窗口不报超时");
        assert!(rt.heartbeat_timed_out(9_000), "超窗口应报一次");
        assert!(!rt.heartbeat_timed_out(9_500), "同一轮不得重复上报");
        // PONG 续命后可再次上报
        let _ = rt.handle(
            AppEvent::Link(LinkEvent::BleLink {
                connected: true,
                encrypted: true,
            }),
            &mut h,
            9_600,
        );
        assert!(!rt.heartbeat_timed_out(9_700), "PONG 后应续命");
    }

    #[test]
    fn nack_kbd_full_resets_translator() {
        let (mut rt, mut h) = boot_to_capturing();
        // 先按住一个普通键，让 6KRO 槽非空
        let _ = rt.translator().translate(InputEvent::Key(KeyEvent::Down {
            vk: 0x41,
            extended: false,
        }));
        assert_eq!(rt.translator().pressed_count(), 1);
        h.log.clear();

        let _ = rt.handle(
            AppEvent::Link(LinkEvent::Nack {
                err: ERR_KBD_FULL,
                orig_cmd: CMD_KEY_DOWN,
            }),
            &mut h,
            NOW,
        );
        assert_eq!(rt.translator().pressed_count(), 0, "KBD_FULL 必须清槽");
        let ra = frame_bytes(release_all());
        assert_eq!(
            h.log,
            vec![Action::Frame(ra.clone()), Action::Frame(ra)],
            "清槽帧 + RELEASE_ALL 都要写出"
        );
    }

    #[test]
    fn nack_other_error_writes_nothing() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        // 坏校验(0x02) 等非 KBD_FULL：只诊断，不得清键/写帧
        let _ = rt.handle(
            AppEvent::Link(LinkEvent::Nack {
                err: serial_protocol::ERR_BAD_CHKSUM,
                orig_cmd: CMD_KEY_DOWN,
            }),
            &mut h,
            NOW,
        );
        assert!(h.log.is_empty(), "非 KBD_FULL 的 NACK 不得误清键：{:?}", h.log);
    }

    #[test]
    fn unexpected_link_event_is_ignored() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        let _ = rt.handle(
            AppEvent::Link(LinkEvent::Unexpected { cmd: 0x01 }),
            &mut h,
            NOW,
        );
        assert!(h.log.is_empty());
        assert_eq!(rt.state(), State::Capturing);
    }

    #[test]
    fn tray_toggle_captures_when_idle() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
        h.log.clear();
        let _ = rt.handle(AppEvent::Tray(TrayAction::Toggle), &mut h, NOW);
        assert_eq!(rt.state(), State::Capturing);
        assert_eq!(
            h.log,
            vec![Action::Hooks(true), Action::Tray(TrayState::Capturing)]
        );
    }

    #[test]
    fn tray_toggle_releases_when_capturing() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        let _ = rt.handle(AppEvent::Tray(TrayAction::Toggle), &mut h, NOW);
        assert_eq!(rt.state(), State::Released);
        assert_eq!(h.log.first(), Some(&Action::Hooks(false)));
    }

    #[test]
    fn tray_quit_releases_first_when_capturing() {
        let (mut rt, mut h) = boot_to_capturing();
        h.log.clear();
        assert_eq!(rt.handle(AppEvent::Tray(TrayAction::Quit), &mut h, NOW), Outcome::Quit);
        assert_eq!(rt.state(), State::Released, "退出前必须先释放");
        let ra = frame_bytes(release_all());
        assert_eq!(h.log[0], Action::Hooks(false));
        assert!(h.log.contains(&Action::Frame(ra)), "退出前必须发 RELEASE_ALL");
    }

    /// hotkey-config A4：两个「设置热键」动作绝不触发状态迁移 / 退出 / 副作用。
    /// 主循环在投递前就 `continue` 消费，这里是兜底防线：万一漏进来也必须空操作
    /// （否则会被 `None → shutdown` 误判成退出）。
    #[test]
    fn configure_hotkey_actions_never_touch_state_machine() {
        for action in [
            TrayAction::ConfigureCaptureHotkey,
            TrayAction::ConfigureReleaseHotkey,
        ] {
            let (mut rt, mut h) = boot_to_capturing();
            h.log.clear();
            assert_eq!(
                rt.handle(AppEvent::Tray(action), &mut h, NOW),
                Outcome::Continue,
                "{action:?} 不得被误判成退出"
            );
            assert_eq!(rt.state(), State::Capturing, "{action:?} 不得改状态");
            assert!(h.log.is_empty(), "{action:?} 不得产生副作用：{:?}", h.log);
        }
    }

    #[test]
    fn quit_when_idle_does_not_flush_keys() {
        let mut rt = Runtime::new();
        let mut h = FakeHost::default();
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
        h.log.clear();
        assert_eq!(rt.handle(AppEvent::Quit, &mut h, NOW), Outcome::Quit);
        assert!(h.log.is_empty(), "空闲态退出无需清键：{:?}", h.log);
    }

    // ===================== 7.6 优雅退出（纯逻辑） =====================

    #[test]
    fn shutdown_plan_releases_first_when_capturing() {
        let p = shutdown_plan(true);
        assert_eq!(p.first(), Some(&ShutdownStep::ReleaseCapture));
        assert_eq!(p.last(), Some(&ShutdownStep::JoinSerialWorker));
        // 顺序红线：Release → 卸钩子/热键 → 停心跳 → 关串口 → 隐托盘 → join
        assert_eq!(
            p,
            vec![
                ShutdownStep::ReleaseCapture,
                ShutdownStep::UninstallHooks,
                ShutdownStep::UnregisterHotkeys,
                ShutdownStep::StopHeartbeat,
                ShutdownStep::CloseSerial,
                ShutdownStep::HideTray,
                ShutdownStep::JoinSerialWorker,
            ]
        );
    }

    #[test]
    fn shutdown_plan_skips_release_when_idle() {
        let p = shutdown_plan(false);
        assert!(!p.contains(&ShutdownStep::ReleaseCapture), "空闲态无需清键");
        assert_eq!(p.len(), 6);
        assert_eq!(p.first(), Some(&ShutdownStep::UninstallHooks));
    }

    #[test]
    fn shutdown_plan_closes_serial_before_hiding_tray() {
        for capturing in [true, false] {
            let p = shutdown_plan(capturing);
            let serial = p.iter().position(|s| *s == ShutdownStep::CloseSerial).unwrap();
            let tray = p.iter().position(|s| *s == ShutdownStep::HideTray).unwrap();
            assert!(serial < tray, "必须先关串口再隐托盘（防残留）");
        }
    }

    #[test]
    fn runtime_default_matches_new() {
        let a = Runtime::new();
        let b = Runtime::default();
        assert_eq!(a.state(), b.state());
        assert_eq!(a.state(), State::Disconnected, "初始必须是 Disconnected");
    }
}
