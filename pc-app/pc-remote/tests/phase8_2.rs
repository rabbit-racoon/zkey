//! 阶段 8.2「异常保护与错误边界」场景级回归。
//!
//! 覆盖 `docs/phase8.md` §8.2 的单元测试清单，以及 8.1 真机移交的两条缺口：
//! - `Host::on_effect` 让状态机的 4 个 Effect 在真机日志里可观测（旧版只能靠单测推断）；
//! - 「RELEASE_ALL 先发出、再关串口」的退出顺序与 NACK(0x05) 清槽路径，用集成测试锁死。
//!
//! 全部纯逻辑，不碰真实串口（红线：COM3 只能由 `pc-remote.exe` 单进程长持）。
//! 真机故障注入（物理 7 键 NACK 等）见 `docs/phase8.md` §8.2 故障注入表与 §8.8。

use hid_translator::FrameBatch;
use pc_remote::runtime::{shutdown_plan, AppEvent, Host, Outcome, Runtime, ShutdownStep};
use serial_com::link::LinkEvent;
use serial_protocol::{key_down_plain, release_all, Encoded, ERR_KBD_FULL};
use state_machine::{Effect, Event, State, TrayState};

const NOW: u64 = 1_000;

fn bytes(f: Encoded) -> Vec<u8> {
    f.as_slice().to_vec()
}

/// 8.2 新增：记录 `Host::on_effect` 的上报序列，验证「Effects 可观测」。
#[derive(Default)]
struct TraceHost {
    effects: Vec<Effect>,
    frames: Vec<Vec<u8>>,
}

impl Host for TraceHost {
    fn write_frame(&mut self, f: &Encoded) {
        self.frames.push(f.as_slice().to_vec());
    }
    fn set_hooks(&mut self, _on: bool) {}
    fn update_tray(&mut self, _s: TrayState) {}
    fn heartbeat(&mut self, _on: bool) {}
    fn on_effect(&mut self, e: Effect) {
        self.effects.push(e);
    }
}

/// 不实现 `on_effect` 的旧式宿主：验证默认空实现不破坏既有 `FakeHost`。
#[derive(Default)]
struct SilentHost;

impl Host for SilentHost {
    fn write_frame(&mut self, _f: &Encoded) {}
    fn set_hooks(&mut self, _on: bool) {}
    fn update_tray(&mut self, _s: TrayState) {}
    fn heartbeat(&mut self, _on: bool) {}
}

fn boot_capturing() -> (Runtime, TraceHost) {
    let mut rt = Runtime::new();
    let mut h = TraceHost::default();
    assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
    assert_eq!(rt.state(), State::ConnectedIdle);
    assert_eq!(
        rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Capturing);
    (rt, h)
}

/// 8.1 移交缺口①：A 场景（捕获中拔 USB）的四个 Effect 必须全部能被宿主观测，
/// 且 `translator.reset()` 产出的 RELEASE_ALL 必须在关串口之前写出。
#[test]
fn usb_disconnect_effects_are_fully_observable_and_clear_slots() {
    let (mut rt, mut h) = boot_capturing();
    h.effects.clear();
    h.frames.clear();

    assert_eq!(
        rt.handle(AppEvent::UsbDisconnected, &mut h, NOW),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Disconnected);
    assert_eq!(
        h.effects,
        vec![
            Effect::DisableHooks,
            Effect::ResetTranslator,
            Effect::StopHeartbeat,
            Effect::UpdateTray(TrayState::Disconnected),
        ],
        "8.1 实测修正：断连是 ResetTranslator（不是 SendReleaseAll），RELEASE_ALL 由其批次写出"
    );
    assert!(
        h.frames.contains(&bytes(release_all())),
        "断连清槽帧必须在关串口前写出：{:?}",
        h.frames
    );
}

/// 8.2 单测清单：退出顺序 —— Release 早于 CloseSerial，CloseSerial 早于 JoinSerialWorker；
/// 捕获态退出时 `Quit` 已经把两帧 RELEASE_ALL 写出（SendReleaseAll + reset 批次）。
#[test]
fn shutdown_plan_releases_before_closing_serial() {
    let p = shutdown_plan(true);
    assert_eq!(p[0], ShutdownStep::ReleaseCapture);
    let idx = |s: ShutdownStep| p.iter().position(|x| *x == s).unwrap();
    assert!(idx(ShutdownStep::UninstallHooks) < idx(ShutdownStep::CloseSerial));
    assert!(idx(ShutdownStep::StopHeartbeat) < idx(ShutdownStep::CloseSerial));
    assert!(idx(ShutdownStep::CloseSerial) < idx(ShutdownStep::JoinSerialWorker));

    let (mut rt, mut h) = boot_capturing();
    h.frames.clear();
    h.effects.clear();
    assert_eq!(rt.handle(AppEvent::Quit, &mut h, NOW), Outcome::Quit);
    assert_eq!(rt.state(), State::Released, "退出前必须先释放");
    let ra = bytes(release_all());
    assert_eq!(
        h.frames.iter().filter(|f| **f == ra).count(),
        2,
        "Release 产出两帧 RELEASE_ALL（SendReleaseAll + reset 批次）：{:?}",
        h.frames
    );
}

/// 8.2 单测清单：NACK(0x05) 清槽 —— 本地 6 槽被打满后，固件回 KBD_FULL，
/// 编排层逐帧写出 `translator.reset()` 并补一帧 RELEASE_ALL；主状态不变、不产 Effect。
#[test]
fn nack_kbd_full_clears_slots_and_appends_release_all() {
    let (mut rt, mut h) = boot_capturing();
    for kc in 0x04u8..0x0Au8 {
        let mut b = FrameBatch::new();
        b.push(key_down_plain(kc)).unwrap();
        assert_eq!(rt.handle(AppEvent::Frames(b), &mut h, NOW), Outcome::Continue);
    }
    assert_eq!(h.frames.len(), 6, "6 个 KEY_DOWN 都应转发");
    h.frames.clear();
    h.effects.clear();

    assert_eq!(
        rt.handle(
            AppEvent::Link(LinkEvent::Nack {
                err: ERR_KBD_FULL,
                orig_cmd: 0x01,
            }),
            &mut h,
            NOW
        ),
        Outcome::Continue
    );
    assert_eq!(rt.state(), State::Capturing, "NACK 不得改主状态");
    assert!(h.effects.is_empty(), "NACK 路径不产 Effect");
    assert_eq!(
        h.frames.last(),
        Some(&bytes(release_all())),
        "最后一帧必须是 RELEASE_ALL：{:?}",
        h.frames
    );
}

/// 其它 NACK / Unexpected 仅诊断：不写帧、不改状态、不退出（与 ComLink 吞错误同款红线）。
#[test]
fn other_nack_and_unexpected_are_diagnostic_only() {
    let (mut rt, mut h) = boot_capturing();
    h.frames.clear();
    h.effects.clear();
    for ev in [
        AppEvent::Link(LinkEvent::Nack {
            err: 0x01,
            orig_cmd: 0x01,
        }),
        AppEvent::Link(LinkEvent::Unexpected { cmd: 0x66 }),
    ] {
        assert_eq!(rt.handle(ev, &mut h, NOW), Outcome::Continue);
    }
    assert!(h.frames.is_empty());
    assert!(h.effects.is_empty());
    assert_eq!(rt.state(), State::Capturing);
}

/// `Host::on_effect` 有默认空实现：阶段 7/8.1 的旧式 `FakeHost` 无需改动即可继续编译运行。
#[test]
fn on_effect_default_impl_keeps_legacy_hosts_working() {
    let mut rt = Runtime::new();
    let mut h = SilentHost;
    assert_eq!(rt.handle(AppEvent::UsbConnected, &mut h, NOW), Outcome::Continue);
    assert_eq!(rt.state(), State::ConnectedIdle);
    assert_eq!(
        rt.handle(AppEvent::Hotkey(Event::Capture), &mut h, NOW),
        Outcome::Continue
    );
    assert!(rt.is_capturing());
}
