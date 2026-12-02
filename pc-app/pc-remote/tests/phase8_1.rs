//! 阶段 8.1「断线重连 / BLE 状态恢复」场景 A–E 的纯逻辑回归。
//!
//! 对应 `docs/phase8.md` §8.1 的场景矩阵与单元测试清单。这里刻意做成**集成测试**
//! （只依赖 `pc_remote` 的公开 API），与 `runtime.rs` 内部的 `FakeHost` 用例解耦：
//! 真机验收前后可以单独跑
//!
//! ```bash
//! cargo test -p pc-remote --test phase8_1
//! ```
//!
//! 全部走纯逻辑，不碰真实串口（红线：COM3 只能由 `pc-remote.exe` 单进程长持）。
//! 真机侧的物理拔插 / 手机蓝牙开关见 `docs/phase8.md` §8.8 场景表。

use std::io;

use hid_translator::FrameBatch;
use pc_remote::runtime::{
    should_ignore_heartbeat_timeout, AppEvent, Host, Outcome, Runtime,
};
use pc_remote::serial_worker::{is_fatal_io_error, SerialSupervisor, Step};
use serial_com::link::LinkEvent;
use serial_com::reconnect::LinkState;
use serial_protocol::{key_down_plain, release_all, Encoded};
use state_machine::{Event, State, TrayState};

const NOW: u64 = 1_000;

// ---------------------------------------------------------------------------
// 测试宿主：只记录动作序列，不做任何 IO
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
enum Action {
    Frame(Vec<u8>),
    Hooks(bool),
    Tray(TrayState),
    Heartbeat(bool),
}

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

fn bytes(f: Encoded) -> Vec<u8> {
    f.as_slice().to_vec()
}

/// 启动到 `ConnectedIdle`（串口线程移交句柄后投 `UsbConnected`）。
fn boot_idle() -> (Runtime, FakeHost) {
    let mut rt = Runtime::new();
    let mut h = FakeHost::default();
    assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
    assert_eq!(rt.state(), State::ConnectedIdle);
    (rt, h)
}

/// 启动到 `Capturing`（按 K 接管）。
fn boot_capturing() -> (Runtime, FakeHost) {
    let (mut rt, mut h) = boot_idle();
    assert_eq!(
        rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Capturing);
    (rt, h)
}

fn ble(connected: bool) -> AppEvent {
    AppEvent::Link(LinkEvent::BleLink {
        connected,
        encrypted: connected,
    })
}

fn one_frame() -> FrameBatch {
    let mut b = FrameBatch::new();
    b.push(key_down_plain(0x04)).unwrap(); // HID 'a'
    b
}

/// 从 `Capturing` 断连时期望的 4 个 Effect（顺序即「先停钩子 + 全松，再停心跳」）。
fn expected_disconnect_effects() -> Vec<Action> {
    vec![
        Action::Hooks(false),
        Action::Frame(bytes(release_all())),
        Action::Heartbeat(false),
        Action::Tray(TrayState::Disconnected),
    ]
}

// ---------------------------------------------------------------------------
// 场景 A / E：捕获中拔 USB
// ---------------------------------------------------------------------------

/// 场景 A：`Capturing` + `UsbDisconnected` → 精确 4 个 Effect、`Disconnected`、
/// 且 `RELEASE_ALL` 在关串口之前写出（防手机端残留按键）。
#[test]
fn scene_a_unplug_while_capturing_releases_everything() {
    let (mut rt, mut h) = boot_capturing();
    h.log.clear();

    assert_eq!(
        rt.handle(AppEvent::UsbDisconnected, &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Disconnected);
    assert!(!rt.is_capturing());
    assert_eq!(h.log, expected_disconnect_effects());
}

/// 场景 A 补充：断连后再来键鼠帧必须整批丢弃（不得误发到已断的链路）。
#[test]
fn scene_a_frames_after_unplug_are_dropped() {
    let (mut rt, mut h) = boot_capturing();
    let _ = rt.handle(AppEvent::UsbDisconnected, &mut h, NOW);
    h.log.clear();

    assert_eq!(
        rt.handle(AppEvent::Frames(one_frame()), &mut h, NOW),
        Outcome::Continue
    );
    assert!(h.log.is_empty(), "断连后不得写出任何帧：{:?}", h.log);
    assert_eq!(rt.state(), State::Disconnected);
}

/// 场景 A 判定：`HeartbeatTimeout` 与 `UsbDisconnected` 在状态机层等价（7.x 语义），
/// 因此**必须**靠主循环的门控来区分误报与真断连（见心跳抑制用例）。
#[test]
fn scene_a_heartbeat_timeout_has_same_effects_as_usb_disconnected() {
    let (mut rt, mut h) = boot_capturing();
    h.log.clear();
    let _ = rt.handle(AppEvent::HeartbeatTimeout, &mut h, NOW);
    assert_eq!(h.log, expected_disconnect_effects());
    assert_eq!(rt.state(), State::Disconnected);
}

// ---------------------------------------------------------------------------
// 场景 B / E：插回 USB，无需重启程序 / 无需重配对
// ---------------------------------------------------------------------------

/// 场景 B：断线 → 插回 → `ConnectedIdle`，重复 `UsbConnected` 幂等，按 K 一次即进捕获。
#[test]
fn scene_b_replug_recovers_without_restart() {
    let (mut rt, mut h) = boot_capturing();
    let _ = rt.handle(AppEvent::UsbDisconnected, &mut h, NOW);
    h.log.clear();

    assert_eq!(
        rt.handle(AppEvent::UsbConnected, &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::ConnectedIdle);
    assert_eq!(
        h.log,
        vec![
            Action::Heartbeat(true),
            Action::Tray(TrayState::ConnectedIdle)
        ]
    );

    // 重复上报（端口枚举抖动 / 线程重投）零动作
    h.log.clear();
    assert_eq!(
        rt.handle(AppEvent::UsbConnected, &mut h, NOW),
        Outcome::Continue
    );
    assert!(h.log.is_empty(), "重连后重复 UsbConnected 必须幂等");
    assert_eq!(rt.state(), State::ConnectedIdle);

    // 按 K 一次即可接管（无需手机重配对）
    assert_eq!(
        rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Capturing);
}

/// 场景 E 组合：拔线（A）→ 插回（B）→ K → 发帧 → Q，全链干净收口。
#[test]
fn scene_e_unplug_replug_k_frames_q_roundtrip() {
    let (mut rt, mut h) = boot_capturing();
    let _ = rt.handle(AppEvent::UsbDisconnected, &mut h, NOW);
    let _ = rt.handle(AppEvent::UsbConnected, &mut h, NOW);
    let _ = rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW);
    assert_eq!(rt.state(), State::Capturing);

    h.log.clear();
    assert_eq!(
        rt.handle(AppEvent::Frames(one_frame()), &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(h.log, vec![Action::Frame(bytes(key_down_plain(0x04)))]);

    h.log.clear();
    assert_eq!(
        rt.handle(AppEvent::Hotkey(Event::Release), &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Released);
    // Release 产出 [DisableHooks, SendReleaseAll, ResetTranslator, UpdateTray]：
    // reset() 批次自带一帧 RELEASE_ALL，故共两帧（幂等重复，7.4 已断言）。
    let ra = bytes(release_all());
    assert_eq!(
        h.log,
        vec![
            Action::Hooks(false),
            Action::Frame(ra.clone()),
            Action::Frame(ra),
            Action::Tray(TrayState::Released),
        ]
    );
}

// ---------------------------------------------------------------------------
// 场景 C / D：手机蓝牙开关
// ---------------------------------------------------------------------------

/// 场景 C：手机关 BLE → PONG status 降级，但**主状态不变、零 Effect、不得误回 Disconnected**，
/// 且捕获仍在进行（帧继续写出）。
#[test]
fn scene_c_phone_bluetooth_off_does_not_touch_main_state() {
    let (mut rt, mut h) = boot_capturing();
    // 先建立「已连已加密」(status=0x03)；此次断→连会补发清槽帧，随后清掉日志。
    let _ = rt.handle(ble(true), &mut h, NOW);
    h.log.clear();

    assert_eq!(rt.handle(ble(false), &mut h, NOW + 100), Outcome::Continue);
    assert_eq!(rt.state(), State::Capturing, "BLE 降级不得改主状态");
    assert!(rt.is_capturing());
    assert!(!rt.ble().connected && !rt.ble().encrypted);
    assert!(h.log.is_empty(), "BLE 事件不得产出 Effect：{:?}", h.log);

    h.log.clear();
    let _ = rt.handle(AppEvent::Frames(one_frame()), &mut h, NOW + 100);
    assert_eq!(h.log, vec![Action::Frame(bytes(key_down_plain(0x04)))]);
}

/// 场景 D：手机开 BLE → 5~10s 内 `status=0x03`，无需重连 USB / 重新配对；
/// PONG 同时给心跳续命（这正是 8.1 要防的「握手期误报」路径）。
#[test]
fn scene_d_phone_bluetooth_on_resumes_and_refreshes_heartbeat() {
    let (mut rt, mut h) = boot_capturing();
    let _ = rt.handle(ble(true), &mut h, NOW);
    let _ = rt.handle(ble(false), &mut h, NOW);

    // 先让看门狗报一次超时（模拟握手期 >4s 无 PONG；主循环会在句柄存活时忽略它）
    assert!(rt.heartbeat_timed_out(NOW + 4_001));
    assert_eq!(rt.state(), State::Capturing, "纯计时器不改状态");

    h.log.clear();
    let back = NOW + 5_000;
    assert_eq!(rt.handle(ble(true), &mut h, back), Outcome::Continue);
    assert_eq!(rt.state(), State::Capturing);
    assert!(rt.ble().connected && rt.ble().encrypted);
    // ⭐ 实测设计行为（state-machine 4.7 `capturing_ble_reconnect_reissues_release_all`）：
    // Capturing 下「BLE 断→连」会补发 SendReleaseAll + ResetTranslator 清对端/本地残留，
    // 即两帧 RELEASE_ALL。这是防卡键的正确行为，**不是**误迁移；8.1 判据据此修正。
    let ra = bytes(release_all());
    assert_eq!(
        h.log,
        vec![Action::Frame(ra.clone()), Action::Frame(ra)],
        "BLE 恢复只许补发清槽帧，不得产出状态类 Effect"
    );

    // PONG 续命：flagged 被清，且要再等满一个 timeout 才再报（严格大于边界）
    assert!(!rt.heartbeat_timed_out(back + 1));
    assert!(!rt.heartbeat_timed_out(back + 4_000));
    assert!(rt.heartbeat_timed_out(back + 4_001));

    // 恢复后仍可转发帧
    h.log.clear();
    let _ = rt.handle(AppEvent::Frames(one_frame()), &mut h, back);
    assert_eq!(h.log, vec![Action::Frame(bytes(key_down_plain(0x04)))]);
}

/// 场景 C/D 通用不变量：四种主状态下，BLE 上/下行事件都**不得迁移主状态**，
/// 也不得产出「状态类」Effect（Hooks / Tray / Heartbeat）。
/// Capturing 下断→连允许补发清槽帧（见 scene_d），属独立字段语义的例外。
#[test]
fn ble_link_never_changes_state_in_any_of_four_states() {
    let (rt_idle, h_idle) = boot_idle();
    let (rt_cap, h_cap) = boot_capturing();
    let (mut rt_rel, mut h_rel) = boot_capturing();
    let _ = rt_rel.handle(AppEvent::Hotkey(Event::Release), &mut h_rel, NOW);

    let cases: Vec<(&str, Runtime, FakeHost)> = vec![
        ("Disconnected", Runtime::new(), FakeHost::default()),
        ("ConnectedIdle", rt_idle, h_idle),
        ("Capturing", rt_cap, h_cap),
        ("Released", rt_rel, h_rel),
    ];

    for (label, mut rt, mut h) in cases {
        let before = rt.state();
        h.log.clear();
        let _ = rt.handle(ble(false), &mut h, NOW);
        assert_eq!(rt.state(), before, "{label}: BLE 降级不得改主状态");
        let _ = rt.handle(ble(true), &mut h, NOW);
        assert_eq!(rt.state(), before, "{label}: BLE 恢复不得改主状态");
        assert!(
            h.log.iter().all(|a| matches!(a, Action::Frame(_))),
            "{label}: BLE 不得产出状态类 Effect（只允许补发清槽帧）：{:?}",
            h.log
        );
    }
}

// ---------------------------------------------------------------------------
// 心跳误报门控（阶段 7 致命 BUG 的防回退断言）
// ---------------------------------------------------------------------------

/// 门控四象限：只在「句柄存活 + HeartbeatTimeout」时忽略，其余一律放行。
#[test]
fn heartbeat_suppression_matrix() {
    assert!(should_ignore_heartbeat_timeout(
        AppEvent::HeartbeatTimeout,
        true
    ));
    assert!(!should_ignore_heartbeat_timeout(
        AppEvent::HeartbeatTimeout,
        false
    ));
    // 真断连事件绝不能被门控吞掉
    assert!(!should_ignore_heartbeat_timeout(
        AppEvent::UsbDisconnected,
        true
    ));
    assert!(!should_ignore_heartbeat_timeout(
        AppEvent::UsbConnected,
        true
    ));
    assert!(!should_ignore_heartbeat_timeout(AppEvent::Quit, true));
    assert!(!should_ignore_heartbeat_timeout(ble(false), true));
}

/// 核心回归：句柄存活时连续误报不腰斩捕获；句柄关闭后真断连仍能回到 `Disconnected`。
/// 即「心跳忽略不得掩盖真断线」（8.1 操作 3 的两个方向都要验）。
#[test]
fn heartbeat_suppression_does_not_mask_real_disconnect() {
    let (mut rt, mut h) = boot_capturing();
    h.log.clear();
    for _ in 0..8 {
        let ev = AppEvent::HeartbeatTimeout;
        if should_ignore_heartbeat_timeout(ev, true) {
            continue; // 主循环行为：句柄存活 → 丢弃误报
        }
        let _ = rt.handle(ev, &mut h, NOW);
    }
    assert_eq!(rt.state(), State::Capturing, "误报不得腰斩捕获");
    assert!(h.log.is_empty(), "被忽略的事件不该产出任何 Effect");

    // 句柄已关（poll_rx → Lost → drop_port）→ 不再忽略，状态机正常收尾
    let ev = AppEvent::HeartbeatTimeout;
    assert!(!should_ignore_heartbeat_timeout(ev, false));
    let _ = rt.handle(ev, &mut h, NOW);
    assert_eq!(rt.state(), State::Disconnected);
    assert_eq!(h.log, expected_disconnect_effects());

    // 正规路径：串口线程发的 UsbDisconnected 在句柄存活时也不被吞
    let (mut rt2, mut h2) = boot_capturing();
    h2.log.clear();
    let down = AppEvent::UsbDisconnected;
    assert!(!should_ignore_heartbeat_timeout(down, true));
    let _ = rt2.handle(down, &mut h2, NOW);
    assert_eq!(rt2.state(), State::Disconnected);
}

// ---------------------------------------------------------------------------
// 串口线程侧事件链（8.1 现状清单回归）
// ---------------------------------------------------------------------------

/// A→B 一轮：`on_failure` 只报一次 down → 端口重现 → `TryOpen` → `on_opened` 报一次 up。
#[test]
fn supervisor_maps_unplug_replug_to_one_down_and_one_up() {
    let mut s = SerialSupervisor::new(5, 800);
    assert_eq!(s.state(), LinkState::Disconnected);
    assert_eq!(s.next_step(0), Step::ScanPorts, "未连接时只枚举不打开");

    assert_eq!(s.on_opened(), AppEvent::UsbConnected);
    assert_eq!(s.state(), LinkState::Connected);
    assert_eq!(s.next_step(0), Step::Idle, "连接后长持句柄，不许探活");

    // 拔线：首次报 down，后续退避只记失败不再刷屏
    assert_eq!(s.on_failure(100), Some(AppEvent::UsbDisconnected));
    assert!(s.down_reported());
    assert_eq!(s.next_step(100), Step::Wait(800)); // next_try = 100 + 800×1 = 900
    assert_eq!(s.on_failure(200), None);
    assert_eq!(s.on_failure(300), None);

    // 插回：枚举到端口 → 清零 attempt，立即给一次重连机会
    s.on_port_seen(900);
    assert_eq!(s.next_step(900), Step::TryOpen);
    assert_eq!(s.on_opened(), AppEvent::UsbConnected);
    assert_eq!(s.state(), LinkState::Connected);
    assert!(!s.down_reported(), "重连成功后必须清上报标记");
    assert_eq!(s.next_step(900), Step::Idle);
}

/// 断线判定：短超时是正常现象，其余 IO 错误才是真拔线。
#[test]
fn read_timeout_is_not_a_disconnect() {
    assert!(!is_fatal_io_error(io::ErrorKind::TimedOut));
    assert!(!is_fatal_io_error(io::ErrorKind::WouldBlock));
    assert!(!is_fatal_io_error(io::ErrorKind::Interrupted));
    assert!(is_fatal_io_error(io::ErrorKind::BrokenPipe));
    assert!(is_fatal_io_error(io::ErrorKind::NotFound));
    assert!(is_fatal_io_error(io::ErrorKind::PermissionDenied));
}
