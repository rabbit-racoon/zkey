//! 串口链路线程 + 主线程侧读写/心跳轮询（阶段 7.5）。
//!
//! 把阶段 5 的 `filter` / `link` / `heartbeat` / `reconnect` / `port` 五个模块接成一条
//! **常驻链路**，并把「上行字节」与「断线重连」翻译成 7.4 的 [`AppEvent`]。
//!
//! ## 所有权模型（docs/phase7.md 决策 6 —— 本步最重要的约束）
//!
//! ```text
//!   串口线程                              主线程
//!   ┌──────────────┐   PortHandover       ┌──────────────────┐
//!   │ 检测/打开/重连 │ ──(句柄所有权)────▶ │ SerialIo 长持句柄 │
//!   │ SerialSupervisor│                   │ 读/写/PING        │
//!   └──────────────┘ ◀─── PortLost ────── └──────────────────┘
//!         │  AppEvent::UsbConnected / UsbDisconnected
//!         └──────────────────────────▶  Runtime
//! ```
//!
//! - 串口线程只负责「检测 + 打开 + 重连」；打开成功后把 `Box<dyn SerialPort>`
//!   **所有权移交主线程**（[`PortHandover`]），之后阻塞等待「断线通知」。
//! - ⚠️ **禁止 `try_clone()`**：Windows 上等于再 `CreateFile` 一次，本环境会再复位一次
//!   ESP32-C3 并断 BLE（phase6 §6.10.2）。读与写共用主线程那一个句柄。
//! - ⚠️ **禁止探活式反复开关**：只在「尚未连接」或「已确认断线」时打开。
//!
//! ## 断线事件的唯一发出者
//!
//! 主线程读到非超时 IO 错误时**只做两件事**：关掉句柄（[`SerialIo::drop_port`]）+
//! 投 [`PortLost`] 给串口线程；`AppEvent::UsbDisconnected` 由**串口线程**发出
//! （它才持有 [`SerialSupervisor`]，知道这是「首次断线」还是「已在退避中」）。
//! 这样避免主线程与串口线程各报一次、语义打架。
//!
//! ## 可测性
//!
//! [`SerialSupervisor`]（重连状态机 → `AppEvent`）、[`is_fatal_io_error`]（区分
//! 「短超时无数据」与「真断线」）都是**纯函数**，不碰真实串口，可跨平台单测。

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serial_com::filter;
use serial_com::link::{ComLink, LinkEvent};
use serial_com::port::{self, PortBox, SerialPortWriter};
use serial_com::reconnect::{LinkState, ReconnectPolicy};
use serial_protocol::{ping, Encoded};

use crate::runtime::{AppEvent, Runtime};

/// 读缓冲区大小（一帧最长 12B，`serial-protocol::MAX_FRAME`；留足余量一次读多帧）。
const RX_BUF: usize = 256;

/// 连续失败上限（超过则放弃自动重试，等「端口重现」再给机会）。
pub const DEFAULT_MAX_RETRIES: usize = 5;

/// 退避基础值（线性退避 `retry_delay_ms × attempt`）。
pub const DEFAULT_RETRY_DELAY_MS: u64 = 800;

/// 放弃重连后的端口重现探测周期（**只枚举不打开**）。
pub const PORT_SCAN_INTERVAL_MS: u64 = 1_000;

/// 串口线程的可响应粒度：等待/阻塞都以这个时长切片，保证 `stop` 能被及时看到。
pub const IDLE_POLL_MS: u64 = 200;

// ---------------------------------------------------------------------------
// 句柄移交与断线通知（两条独立通道，不进 AppEvent）
// ---------------------------------------------------------------------------

/// 串口线程移交给主线程的**已打开句柄**。
///
/// ⚠️ 刻意走**独立通道**而不放进 `AppEvent`：这样 `AppEvent` 保持纯数据
/// （`Copy + Debug + PartialEq`），7.4 的 19 条 `FakeHost` 用例与断言不受影响。
pub struct PortHandover {
    /// 已打开的串口句柄（所有权移交；主线程放进 [`SerialIo`] 长持）。
    pub port: PortBox,
    /// 端口名（诊断打印，如 `COM3`）。
    pub name: String,
}

/// 主线程 → 串口线程：「真断线了，请进入重连循环」。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PortLost;

// ---------------------------------------------------------------------------
// 纯逻辑：重连监督者（端口事件 → AppEvent）
// ---------------------------------------------------------------------------

/// 串口线程下一步该做什么（纯逻辑，可单测）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// 已连接：阻塞等「断线通知」，什么都不做。
    Idle,
    /// 该尝试打开端口了。
    TryOpen,
    /// 退避中（还需等待的毫秒数）。
    Wait(u64),
    /// 该枚举一次端口（**只枚举不开**）看设备是否重现。
    ScanPorts,
}

/// 重连监督者：包一层 [`ReconnectPolicy`]，负责把「打开成功 / 失败 / 端口重现」
/// 翻译成 [`AppEvent`]，并保证 **`UsbDisconnected` 一轮只报一次**。
///
/// 全部时间由外部注入 `now: u64`（沿用阶段 5 红线：纯逻辑不调 `Instant::now()`）。
pub struct SerialSupervisor {
    policy: ReconnectPolicy,
    /// 本轮断线是否已上报过（防每 200ms 重复投 `UsbDisconnected`）。
    down_reported: bool,
}

impl SerialSupervisor {
    pub fn new(max_retries: usize, retry_delay_ms: u64) -> Self {
        SerialSupervisor {
            policy: ReconnectPolicy::new(max_retries, retry_delay_ms),
            down_reported: false,
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(DEFAULT_MAX_RETRIES, DEFAULT_RETRY_DELAY_MS)
    }

    /// 当前物理链路状态。
    pub fn state(&self) -> LinkState {
        self.policy.state()
    }

    /// 本轮断线是否已上报过（诊断）。
    pub fn down_reported(&self) -> bool {
        self.down_reported
    }

    /// 打开成功 → `Connected`，清上报标记，产出 `UsbConnected`。
    pub fn on_opened(&mut self) -> AppEvent {
        self.policy.on_connected();
        self.down_reported = false;
        AppEvent::UsbConnected
    }

    /// 打开失败 / IO 错误 → 记一次失败；**首次**断线才产出 `UsbDisconnected`。
    ///
    /// 之后无论是继续退避还是超限放弃，都不再重复上报（状态机已在 `Disconnected`，
    /// 重复事件幂等但会刷屏）。
    pub fn on_failure(&mut self, now: u64) -> Option<AppEvent> {
        self.policy.on_error(now);
        if self.down_reported {
            None
        } else {
            self.down_reported = true;
            Some(AppEvent::UsbDisconnected)
        }
    }

    /// 退避期间重新枚举到目标端口：清零失败计数，尽快再给一次机会。
    pub fn on_port_seen(&mut self, now: u64) {
        self.policy.on_port_seen(now);
    }

    /// 下一步该做什么（纯函数，不碰 IO）。
    pub fn next_step(&self, now: u64) -> Step {
        match self.policy.state() {
            LinkState::Connected => Step::Idle,
            LinkState::Reconnecting => {
                if self.policy.should_retry(now) {
                    Step::TryOpen
                } else {
                    Step::Wait(self.policy.next_try_ms().saturating_sub(now))
                }
            }
            // 已放弃自动重试：周期性探测端口是否重现（只枚举不开）。
            LinkState::Disconnected => Step::ScanPorts,
        }
    }
}

impl Default for SerialSupervisor {
    fn default() -> Self {
        Self::with_defaults()
    }
}

/// 区分「短超时无数据」与「真断线」（阶段 7.5 风险 2）。
///
/// `TimedOut` / `WouldBlock` 是 [`port::READ_TIMEOUT_MS`] 短超时的**正常**表现，
/// 必须忽略；`BrokenPipe` / `NotFound` 之类才是拔线，才该触发重连。
pub fn is_fatal_io_error(kind: io::ErrorKind) -> bool {
    !matches!(
        kind,
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

// ---------------------------------------------------------------------------
// 主线程侧：长持句柄 + 非阻塞读 + 写出
// ---------------------------------------------------------------------------

/// 读轮询的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RxStatus {
    /// 无数据（或仅短超时）——正常，继续下一轮。
    Idle,
    /// 读到并解出上行事件（非空）。
    Events(Vec<LinkEvent>),
    /// 真断线（读错误非超时）——调用方应关句柄 + 通知串口线程重连。
    Lost,
}

/// 写出的结果（区分「本来就没连」与「写着写着断了」）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WriteStatus {
    /// 已写出。
    Ok,
    /// 尚无端口（未连接）——**不算错误**，不要据此触发重连。
    NoPort,
    /// 写出失败 → 真断线。
    Lost,
}

/// 主线程持有的串口 IO：长持句柄 + 解码器 + 读缓冲。
///
/// ⚠️ 唯一句柄：读与写都走它（禁止 `try_clone`）。
pub struct SerialIo {
    writer: Option<SerialPortWriter>,
    link: ComLink,
    buf: [u8; RX_BUF],
}

impl SerialIo {
    pub fn new() -> Self {
        SerialIo {
            writer: None,
            link: ComLink::new(),
            buf: [0u8; RX_BUF],
        }
    }

    /// 装上串口线程移交过来的句柄（长持，直到断线或退出）。
    pub fn install(&mut self, h: PortHandover) {
        self.writer = Some(SerialPortWriter::new(h.port));
    }

    /// 是否已持有端口。
    pub fn has_port(&self) -> bool {
        self.writer.is_some()
    }

    /// 端口名（诊断）。
    pub fn port_name(&self) -> Option<String> {
        self.writer.as_ref().and_then(|w| w.name())
    }

    /// 关掉并丢弃句柄（断线 / 退出时）。此后 [`Self::has_port`] 为 false。
    pub fn drop_port(&mut self) {
        self.writer = None;
    }

    /// 坏帧计数（诊断；`ComLink::feed` 吞错误但记数）。
    pub fn dropped(&self) -> u64 {
        self.link.dropped()
    }

    /// **非阻塞**读一轮：先问 `bytes_to_read()`，>0 才 `read`（避免 50ms 短超时卡住主循环）。
    ///
    /// ⚠️ 待真机确认：`bytes_to_read()` 在 `usbser.sys`（ESP32-C3 原生 USB CDC）下是否可靠。
    /// 若它恒为 0，症状是「PING 发出但永不收 PONG → 4s 后心跳超时反复断连」；
    /// 届时改成本函数直接 `read()`，并把 `port::READ_TIMEOUT_MS` 调到 1ms 量级。
    pub fn poll_rx(&mut self) -> RxStatus {
        let Some(w) = self.writer.as_mut() else {
            return RxStatus::Idle;
        };
        let avail = match w.bytes_to_read() {
            Ok(n) => n as usize,
            Err(e) if is_fatal_io_error(e.kind()) => return RxStatus::Lost,
            Err(_) => return RxStatus::Idle,
        };
        if avail == 0 {
            return RxStatus::Idle;
        }
        let n = avail.min(self.buf.len());
        match w.read(&mut self.buf[..n]) {
            Ok(0) => RxStatus::Idle,
            Ok(k) => {
                let evs = self.link.feed(&self.buf[..k]);
                if evs.is_empty() {
                    RxStatus::Idle
                } else {
                    RxStatus::Events(evs)
                }
            }
            Err(e) if is_fatal_io_error(e.kind()) => RxStatus::Lost,
            Err(_) => RxStatus::Idle,
        }
    }

    /// 写一帧（唯一写出口）。`Lost` = 真断线，调用方据此触发重连。
    pub fn write_frame(&mut self, f: &Encoded) -> WriteStatus {
        match self.writer.as_mut() {
            None => WriteStatus::NoPort,
            Some(w) => match w.write_raw(f.as_slice()) {
                Ok(()) => WriteStatus::Ok,
                Err(_) => WriteStatus::Lost,
            },
        }
    }
}

impl Default for SerialIo {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 主线程侧：心跳 PING / 超时（7.5 操作 3）
// ---------------------------------------------------------------------------

/// 到周期就发一个 PING；返回 `false` = 写出失败（链路已断）。未到周期恒返回 `true`。
///
/// PONG 回来由 `Runtime` 在 `AppEvent::Link(BleLink)` 分支里 `hb.on_pong(now)` 续命
/// （7.4 已实装），本函数只管「该发就发」。
pub fn maybe_ping(rt: &Runtime, io: &mut SerialIo, now: u64) -> bool {
    if !rt.should_ping(now) {
        return true;
    }
    let p = ping();
    matches!(io.write_frame(&p), WriteStatus::Ok)
}

/// 推进心跳时钟；超时则把 `AppEvent::HeartbeatTimeout` 推进 `out`，由主循环交给 `Runtime`。
pub fn collect_heartbeat(rt: &mut Runtime, now: u64, out: &mut Vec<AppEvent>) {
    if rt.heartbeat_timed_out(now) {
        out.push(AppEvent::HeartbeatTimeout);
    }
}

// ---------------------------------------------------------------------------
// 串口线程
// ---------------------------------------------------------------------------

/// 串口线程参数。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WorkerConfig {
    /// 8.3：目标 USB VID（来自 `config.toml [serial].vid`；实现「COM 白名单」）。
    /// 旧默认固定为 `filter::VID_ESPRESSIF`，行为完全不变。
    pub vid: u16,
    /// 波特率（USB CDC 实际忽略，填 [`port::DEFAULT_BAUD`]）。
    pub baud: u32,
    /// `Some(pid)` 精确匹配 PID；`None` 仅按 VID(0x303A) 过滤。
    pub require_pid: Option<u16>,
    /// 连续失败上限。
    pub max_retries: usize,
    /// 退避基础值（毫秒）。
    pub retry_delay_ms: u64,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        WorkerConfig {
            vid: filter::VID_ESPRESSIF,
            baud: port::DEFAULT_BAUD,
            require_pid: Some(filter::PID_ESP32C3_USB),
            max_retries: DEFAULT_MAX_RETRIES,
            retry_delay_ms: DEFAULT_RETRY_DELAY_MS,
        }
    }
}

/// 串口线程的句柄（主线程侧）：通知断线 / 请求停止。
pub struct SerialWorkerHandle {
    tx_lost: SyncSender<PortLost>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl SerialWorkerHandle {
    /// 通知「真断线」（主线程已关掉句柄之后调用）。
    pub fn notify_lost(&self) {
        // 通道容量 1：退避期间重复通知无意义，send 失败直接丢弃。
        let _ = self.tx_lost.try_send(PortLost);
    }

    /// 请求线程退出。
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for SerialWorkerHandle {
    fn drop(&mut self) {
        self.stop();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// 启动串口链路线程。
///
/// 返回 `(线程句柄, 句柄移交通道的接收端)`——主线程每轮 `try_recv()` 收句柄。
pub fn spawn_serial_worker(
    cfg: WorkerConfig,
    tx_event: SyncSender<AppEvent>,
) -> io::Result<(SerialWorkerHandle, Receiver<PortHandover>)> {
    let (tx_port, rx_port) = mpsc::sync_channel::<PortHandover>(1);
    let (tx_lost, rx_lost) = mpsc::sync_channel::<PortLost>(1);
    let stop = Arc::new(AtomicBool::new(false));

    let stop_t = Arc::clone(&stop);
    let join = thread::Builder::new()
        .name("serial-link".into())
        .spawn(move || worker_loop(cfg, tx_event, tx_port, rx_lost, &stop_t))?;

    Ok((
        SerialWorkerHandle {
            tx_lost,
            stop,
            join: Some(join),
        },
        rx_port,
    ))
}

fn worker_loop(
    cfg: WorkerConfig,
    tx_event: SyncSender<AppEvent>,
    tx_port: SyncSender<PortHandover>,
    rx_lost: Receiver<PortLost>,
    stop: &AtomicBool,
) {
    let start = Instant::now();
    let mut sup = SerialSupervisor::new(cfg.max_retries, cfg.retry_delay_ms);
    let now_ms = || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

    while !stop.load(Ordering::SeqCst) {
        match sup.next_step(now_ms()) {
            // 已连接：句柄在主线程，本线程只等「断线通知」。
            Step::Idle => match rx_lost.recv_timeout(Duration::from_millis(IDLE_POLL_MS)) {
                Ok(_) => {
                    if let Some(ev) = sup.on_failure(now_ms()) {
                        let _ = tx_event.send(ev);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break, // 主线程没了
            },
            Step::TryOpen => match port::open_target_vid(cfg.baud, cfg.vid, cfg.require_pid) {
                Ok(p) => {
                    let name = p.name().unwrap_or_else(|| "?".to_string());
                    let ev = sup.on_opened();
                    let _ = tx_event.send(ev);
                    if tx_port.send(PortHandover { port: p, name }).is_err() {
                        break; // 主线程没了
                    }
                }
                Err(_) => {
                    if let Some(ev) = sup.on_failure(now_ms()) {
                        let _ = tx_event.send(ev);
                    }
                }
            },
            Step::Wait(ms) => sleep_capped(ms, stop),
            Step::ScanPorts => {
                if port::target_present_vid(cfg.vid, cfg.require_pid) {
                    sup.on_port_seen(now_ms());
                } else {
                    sleep_capped(PORT_SCAN_INTERVAL_MS, stop);
                }
            }
        }
    }
}

/// 分段睡眠：每片 ≤ [`IDLE_POLL_MS`]，让 `stop` 能被及时看到（否则退出要等整个退避期）。
fn sleep_capped(ms: u64, stop: &AtomicBool) {
    let mut left = ms.max(1);
    while left > 0 && !stop.load(Ordering::SeqCst) {
        let d = left.min(IDLE_POLL_MS);
        thread::sleep(Duration::from_millis(d));
        left = left.saturating_sub(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Host, Outcome};
    use serial_com::link::LinkEvent;
    use serial_protocol::release_all;
    use state_machine::TrayState;

    /// 什么都不做的宿主（本文件只关心链路侧，动作丢弃）。
    struct NoopHost;
    impl Host for NoopHost {
        fn write_frame(&mut self, _f: &Encoded) {}
        fn set_hooks(&mut self, _on: bool) {}
        fn update_tray(&mut self, _s: TrayState) {}
        fn heartbeat(&mut self, _on: bool) {}
    }

    // ---------------- 纯逻辑：IO 错误分类 ----------------

    #[test]
    fn timeout_is_not_fatal() {
        assert!(!is_fatal_io_error(io::ErrorKind::TimedOut));
        assert!(!is_fatal_io_error(io::ErrorKind::WouldBlock));
        assert!(!is_fatal_io_error(io::ErrorKind::Interrupted));
    }

    #[test]
    fn broken_pipe_is_fatal() {
        assert!(is_fatal_io_error(io::ErrorKind::BrokenPipe));
        assert!(is_fatal_io_error(io::ErrorKind::NotFound));
        assert!(is_fatal_io_error(io::ErrorKind::Other));
    }

    // ---------------- 纯逻辑：监督者 → AppEvent ----------------

    #[test]
    fn opened_emits_usb_connected() {
        let mut sup = SerialSupervisor::with_defaults();
        assert_eq!(sup.on_opened(), AppEvent::UsbConnected);
        assert_eq!(sup.state(), LinkState::Connected);
        assert!(!sup.down_reported());
    }

    #[test]
    fn first_failure_emits_usb_disconnected_only_once() {
        let mut sup = SerialSupervisor::with_defaults();
        sup.on_opened();
        assert_eq!(sup.on_failure(100), Some(AppEvent::UsbDisconnected));
        // 退避中再失败：不再重复上报（状态机已在 Disconnected，重复事件只会刷屏）
        assert_eq!(sup.on_failure(200), None);
        assert!(sup.down_reported());
    }

    #[test]
    fn failure_at_startup_also_reports_down_once() {
        // 从未连上就打开失败：同样只报一次（Machine 起始就是 Disconnected，幂等）
        let mut sup = SerialSupervisor::with_defaults();
        assert_eq!(sup.on_failure(0), Some(AppEvent::UsbDisconnected));
        assert_eq!(sup.on_failure(10), None);
    }

    #[test]
    fn failure_then_port_seen_then_opened_roundtrip() {
        let mut sup = SerialSupervisor::with_defaults();
        sup.on_opened();
        let _ = sup.on_failure(100); // 断线 → 退避
        assert_eq!(sup.next_step(100), Step::Wait(DEFAULT_RETRY_DELAY_MS));

        sup.on_port_seen(200); // 端口重现 → 立即给机会
        assert_eq!(sup.next_step(200), Step::TryOpen);

        assert_eq!(sup.on_opened(), AppEvent::UsbConnected);
        assert_eq!(sup.next_step(300), Step::Idle);
        assert!(!sup.down_reported(), "重连成功后必须允许再次上报断线");
    }

    #[test]
    fn gives_up_after_max_retries_and_scans() {
        let mut sup = SerialSupervisor::new(2, 1000);
        sup.on_opened();
        assert_eq!(sup.on_failure(0), Some(AppEvent::UsbDisconnected));
        assert_eq!(sup.on_failure(10), None); // attempt=2 == max_retries → 仍 Reconnecting
        assert_eq!(sup.state(), LinkState::Reconnecting);
        assert_eq!(sup.on_failure(20), None); // attempt=3 > max_retries → 放弃
        assert_eq!(sup.state(), LinkState::Disconnected);
        // 放弃后改为周期性探测端口重现（只枚举不开）
        assert_eq!(sup.next_step(9_999_999), Step::ScanPorts);
    }

    #[test]
    fn initial_step_is_scan_ports() {
        let sup = SerialSupervisor::with_defaults();
        assert_eq!(sup.state(), LinkState::Disconnected);
        assert_eq!(sup.next_step(0), Step::ScanPorts);
    }

    #[test]
    fn port_seen_when_connected_is_noop() {
        let mut sup = SerialSupervisor::with_defaults();
        sup.on_opened();
        sup.on_port_seen(5_000);
        assert_eq!(sup.state(), LinkState::Connected, "端口重现不得降级健康链路");
        assert_eq!(sup.next_step(5_000), Step::Idle);
    }

    // ---------------- 主线程侧：SerialIo（无真实端口也可测） ----------------

    #[test]
    fn io_without_port_never_reports_lost() {
        let mut io = SerialIo::new();
        assert!(!io.has_port());
        // 无端口时既不算「读到东西」也不算「断线」（本来就没连，别触发重连）
        assert!(matches!(io.poll_rx(), RxStatus::Idle));
        let f = release_all();
        assert_eq!(io.write_frame(&f), WriteStatus::NoPort);
    }

    // ---------------- 主线程侧：心跳 ----------------

    #[test]
    fn ping_is_sent_when_due_and_fails_without_port() {
        let mut rt = Runtime::new();
        let mut h = NoopHost;
        let mut io = SerialIo::new();
        assert!(maybe_ping(&rt, &mut io, 0), "未 arm 时不应发 PING");

        let _ = rt.handle(AppEvent::UsbConnected, &mut h, 0); // arm(now=0)
        assert!(rt.should_ping(2_000));
        assert!(!maybe_ping(&rt, &mut io, 2_000), "无端口时 PING 写不出去");
        assert!(maybe_ping(&rt, &mut io, 1_999), "未到周期不发");
    }

    #[test]
    fn heartbeat_timeout_is_collected_once() {
        let mut rt = Runtime::new();
        let mut h = NoopHost;
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, 0);

        let mut out = Vec::new();
        collect_heartbeat(&mut rt, 4_000, &mut out); // 恰好不报
        assert!(out.is_empty());
        collect_heartbeat(&mut rt, 4_001, &mut out);
        assert_eq!(out, vec![AppEvent::HeartbeatTimeout]);
        collect_heartbeat(&mut rt, 4_500, &mut out); // 同一轮不重复
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn link_events_survive_runtime_roundtrip() {
        // 7.4 已覆盖映射，这里只钉住「上行事件的类型路径」在 7.5 仍然可达
        let mut rt = Runtime::new();
        let mut h = NoopHost;
        let _ = rt.handle(AppEvent::UsbConnected, &mut h, 0);
        assert_eq!(
            rt.handle(
                AppEvent::Link(LinkEvent::BleLink {
                    connected: true,
                    encrypted: true
                }),
                &mut h,
            100
            ),
            Outcome::Continue
        );
        assert!(rt.ble().connected);
    }
}
