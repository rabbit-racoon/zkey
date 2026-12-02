//! # 4.8 两 crate 联合会话级测试（防「再接管丢键」）
//!
//! 这是 workspace 级集成测试，同时依赖 `hid-translator` + `state-machine` + `serial-protocol`，
//! 模拟真实会话序列，证明「translator 状态」与「machine 状态」**不会互相打架**——
//! 尤其是「释放 / USB 断连时本地按下集合必须清空，否则再接管时会丢键」这条跨 crate 不变量。
//!
//! 测试放在 `hid-translator/tests/` 而非 `pc-app/tests/`：workspace 根无 `[package]`，
//! 根级 `tests/` 不会被收集；而 crate 级 `tests/` 会被自动识别为集成测试，且通过
//! `[dev-dependencies]` 引入 `state-machine` 不污染正式依赖方向（4.1 边界约定）。
//!
//! 编排层（`pc-remote`，阶段 7）的真实行为在此用 `apply_effects` 最小模拟：
//! 收到 `Effect::ResetTranslator` 即调用 `translator.reset()`（其返回的 `RELEASE_ALL`
//! 帧一并收集，等价于真实编排里 `SendReleaseAll` + 清本地状态同源）。

use hid_translator::{
    Config, InputEvent, KeyEvent, MouseButton, MouseEvent, Translator, vk, MAX_FRAMES_PER_EVENT,
};
use serial_protocol::{Cmd, Decoder, Encoded};
use state_machine::{Effect, Event, Machine};

/// 阶段 7 编排层的最小模拟：把 state-machine 产出的 Effect 兑现到 translator。
///
/// 只处理与 translator 相关的意图：
/// - `Effect::ResetTranslator` → 调 `translator.reset()`（返回的 `RELEASE_ALL` 帧一并收集，
///   送设备）。真实编排里 `SendReleaseAll` 与此同源（reset 既清本地又产帧），故只认这一个触发。
/// - 其余意图（`EnableHooks`/`DisableHooks`/`StartHeartbeat`/`StopHeartbeat`/`UpdateTray`）
///   是 UI / IO 意图，本测试不执行，仅占位。
fn apply_effects(effects: &state_machine::Effects, t: &mut Translator, out: &mut Vec<Encoded>) {
    for e in effects.iter() {
        if matches!(e, Effect::ResetTranslator) {
            let batch = t.reset();
            for f in batch.iter() {
                out.push(*f);
            }
        }
    }
}

/// 把一次输入事件喂给 translator，但**仅在捕获中**才转发（真实门控在阶段 6/7，此处忠实模拟）。
/// 返回该事件产出的帧（可能为空）。
fn feed(t: &mut Translator, machine: &Machine, ev: InputEvent, out: &mut Vec<Encoded>) -> usize {
    if !machine.is_capturing() {
        return 0;
    }
    let batch = t.translate(ev);
    let n = batch.len;
    for f in batch.iter() {
        out.push(*f);
    }
    n
}

// ===================== 主场景：完整一次「捕获 → 释放 → 再接管」会话 =====================
//
// 忠实复刻 phase4 §4.8 操作 2 的会话序列：
//   UsbConnected → Capture → [Ctrl down, C down, C up, Ctrl up] → Move(300,-200)
//                → Left down → Move(20,0)×3 → Left up → Release
//                → Capture（再接管）→ A down → A up

#[test]
fn session_full_capture_release_recapture() {
    let mut m = Machine::new();
    let mut t = Translator::new(Config::default());
    let mut frames: Vec<Encoded> = Vec::new();

    // --- 链路建立 + 进入捕获 ---
    let _ = m.handle(Event::UsbConnected); // → ConnectedIdle
    let fx = m.handle(Event::Capture); // → Capturing
    assert!(m.is_capturing(), "Capture 后应处于 Capturing");
    assert_eq!(fx.iter().count(), 2); // EnableHooks + UpdateTray(Capturing)

    // --- Ctrl+C 组合键（golden 四帧）---
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_LCONTROL, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_C, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Up { vk: vk::VK_C, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Up { vk: vk::VK_LCONTROL, extended: false }), &mut frames);

    // 四帧 golden 必须逐字节命中 serial-protocol 的编码（phase3 附 1）
    let hexes: Vec<String> = frames[..4].iter().map(|e| e.as_hex()).collect();
    assert_eq!(
        hexes,
        vec![
            "AA 01 02 01 00 A8", // Ctrl down (mod)
            "AA 01 02 00 06 AF", // C down (plain)
            "AA 02 02 00 06 AC", // C up (plain)
            "AA 02 02 01 00 AB", // Ctrl up (mod)
        ],
        "Ctrl+C 四帧必须命中 golden"
    );

    // --- 大位移 Move(300,-200) → 拆成 3 段（PC 端拆帧，非固件钳位）---
    let mv = feed(
        &mut t,
        &m,
        InputEvent::Mouse(MouseEvent::Move { dx: 300, dy: -200 }),
        &mut frames,
    );
    assert_eq!(mv, 3, "Move(300,-200) 应拆成 3 段");

    // --- 拖拽：Left down → Move(20,0)×3 → Left up ---
    let bdn = feed(
        &mut t,
        &m,
        InputEvent::Mouse(MouseEvent::Button { button: MouseButton::Left, down: true }),
        &mut frames,
    );
    assert_eq!(bdn, 1);
    for _ in 0..3 {
        let m3 = feed(
            &mut t,
            &m,
            InputEvent::Mouse(MouseEvent::Move { dx: 20, dy: 0 }),
            &mut frames,
        );
        assert_eq!(m3, 1);
    }
    let bup = feed(
        &mut t,
        &m,
        InputEvent::Mouse(MouseEvent::Button { button: MouseButton::Left, down: false }),
        &mut frames,
    );
    assert_eq!(bup, 1);

    // --- Release（Q）：退出捕获，编排层兑现 → translator.reset() ---
    let rfx = m.handle(Event::Release); // → Released
    assert_eq!(m.state(), state_machine::State::Released);
    // 该 effect 集合含 SendReleaseAll + ResetTranslator（4 个）
    let rv: Vec<Effect> = rfx.iter().copied().collect();
    assert!(rv.contains(&Effect::SendReleaseAll));
    assert!(rv.contains(&Effect::ResetTranslator));
    apply_effects(&rfx, &mut t, &mut frames); // 编排层执行 reset → 清本地 + 收 RELEASE_ALL
    assert_eq!(t.pressed_count(), 0, "Release 后本地按下集合必须清空");
    assert_eq!(t.mods_view(), 0, "Release 后修饰键视图必须清零");

    // --- 再接管（再按 K）---
    let cfx = m.handle(Event::Capture); // → Capturing
    assert!(m.is_capturing());
    assert_eq!(cfx.iter().count(), 2); // EnableHooks + UpdateTray(Capturing)，无 SendReleaseAll / 无重配对意图

    // 再按 A 必须正常产帧（golden），证明「再接管不丢键」
    let a_idx = frames.len();
    let a = feed(
        &mut t,
        &m,
        InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }),
        &mut frames,
    );
    assert_eq!(a, 1, "再接管后按 A 必须产帧");
    assert_eq!(frames[a_idx].as_hex(), "AA 01 02 00 04 AD", "A down golden");
    // A up 也正常
    let au = feed(
        &mut t,
        &m,
        InputEvent::Key(KeyEvent::Up { vk: vk::VK_A, extended: false }),
        &mut frames,
    );
    assert_eq!(au, 1);
    assert_eq!(frames[a_idx + 1].as_hex(), "AA 02 02 00 04 AE", "A up golden");
}

// ===================== ⭐ 回归锁：释放时清掉「仍按住未松开」的键，再接管不丢 =====================
//
// 这是「再接管丢键」的真正回归锁：第一次捕获中按下 A 但**未松开**就 Release(Q)，
// 若编排层没调用 reset()，A 会残留在 translator 的 6KRO 槽里；再接管时再按 A 会被去重吞掉。
// 本用例断言：规范路径（Release 触发 ResetTranslator → translator.reset()）下，再按 A 仍产帧。

#[test]
fn released_then_recapture_clears_held_key() {
    let mut m = Machine::new();
    let mut t = Translator::new(Config::default());
    let mut frames: Vec<Encoded> = Vec::new();

    m.handle(Event::UsbConnected);
    m.handle(Event::Capture); // 捕获中

    // 按下 A 但不松开
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    assert_eq!(t.pressed_count(), 1, "A 应处于按下状态");

    // Release（Q）：退出捕获 + 编排层 reset
    let rfx = m.handle(Event::Release);
    apply_effects(&rfx, &mut t, &mut frames);
    assert_eq!(t.pressed_count(), 0, "Release 后 A 必须被清掉（否则再接管丢键）");

    // 再接管
    m.handle(Event::Capture);
    // 再按 A 必须产帧（若没 reset，add_key 会去重 → 0 帧 → 此断言失败）
    let a = feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    assert_eq!(a, 1, "再接管后按 A 应正常产帧（regression lock）");
}

// ===================== ⭐ 额外场景：USB 断连时按住 Ctrl 未松开 → 再接管不丢 =====================

#[test]
fn usb_disconnect_while_key_held_then_recapture() {
    let mut m = Machine::new();
    let mut t = Translator::new(Config::default());
    let mut frames: Vec<Encoded> = Vec::new();

    m.handle(Event::UsbConnected);
    m.handle(Event::Capture); // 捕获中

    // 按住 Ctrl 不松开
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_LCONTROL, extended: false }), &mut frames);
    assert_eq!(t.mods_view(), serial_protocol::modifier::LCTRL);

    // USB 断连（拔线）：从 Capturing → Disconnected，effect 含 ResetTranslator
    let dfx = m.handle(Event::UsbDisconnected);
    let dv: Vec<Effect> = dfx.iter().copied().collect();
    assert!(dv.contains(&Effect::ResetTranslator), "拔线应触发 ResetTranslator");
    apply_effects(&dfx, &mut t, &mut frames);
    assert_eq!(t.mods_view(), 0, "断连后修饰键视图必须清零");
    assert_eq!(t.pressed_count(), 0);

    // 重新连上 + 再接管
    m.handle(Event::UsbConnected); // → ConnectedIdle
    m.handle(Event::Capture); // → Capturing
    assert!(m.is_capturing());

    // 按 A 必须正常产帧
    let a = feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    assert_eq!(a, 1, "断连重连后再按 A 应正常产帧");
}

// ===================== 帧流 Decoder 回放：整个会话每一帧都协议合法 =====================
//
// 把上面主场景产出的全部帧（含 RELEASE_ALL 与拆帧段）逐字节喂给 serial_protocol::Decoder，
// 断言 0 错误——顺带证明 translator 产出的每一帧都能被设备侧状态机正确解出。

#[test]
fn full_session_frames_decode_without_error() {
    // 复刻主场景，收集所有帧
    let mut m = Machine::new();
    let mut t = Translator::new(Config::default());
    let mut frames: Vec<Encoded> = Vec::new();

    m.handle(Event::UsbConnected);
    m.handle(Event::Capture);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_LCONTROL, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_C, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Up { vk: vk::VK_C, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Up { vk: vk::VK_LCONTROL, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Mouse(MouseEvent::Move { dx: 300, dy: -200 }), &mut frames);
    feed(&mut t, &m, InputEvent::Mouse(MouseEvent::Button { button: MouseButton::Left, down: true }), &mut frames);
    for _ in 0..3 {
        feed(&mut t, &m, InputEvent::Mouse(MouseEvent::Move { dx: 20, dy: 0 }), &mut frames);
    }
    feed(&mut t, &m, InputEvent::Mouse(MouseEvent::Button { button: MouseButton::Left, down: false }), &mut frames);
    let rfx = m.handle(Event::Release);
    apply_effects(&rfx, &mut t, &mut frames); // RELEASE_ALL 帧也被收集
    m.handle(Event::Capture);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Up { vk: vk::VK_A, extended: false }), &mut frames);

    // 拼接成连续字节流（模拟串口粘包），逐字节喂 Decoder
    let mut bytes: Vec<u8> = Vec::new();
    for f in &frames {
        bytes.extend_from_slice(f.as_slice());
    }
    let mut d = Decoder::new();
    let mut decoded = 0usize;
    for b in bytes {
        match d.push(b) {
            Ok(Some(_frame)) => decoded += 1,
            Ok(None) => {}
            Err(e) => panic!("会话帧流解码出错：{:?}，总数 {}，已解 {}", e, frames.len(), decoded),
        }
    }
    assert_eq!(decoded, frames.len(), "每一帧都应被 Decoder 成功解出");
    // 关键帧语义抽查：会话帧流中必须包含 RELEASE_ALL 帧（由 reset() 产出）
    let has_release_all = frames.iter().any(|f| {
        let mut d2 = Decoder::new();
        let mut got = None;
        for x in f.as_slice() {
            if let Ok(Some(fr)) = d2.push(*x) {
                got = Some(fr);
            }
        }
        got.map(|fr| fr.cmd == Cmd::ReleaseAll).unwrap_or(false)
    });
    assert!(has_release_all, "会话帧流中必须包含 RELEASE_ALL 帧（由 reset 产出）");
}

// ===================== 反向对照：未 reset 时确实会丢键（证明回归锁有效） =====================
//
// ⚠️ 这是**刻意**的负向验证：模拟一个「忘记调用 translator.reset()」的缺陷编排层，
// 证明 A 在再接管时确实会被去重吞掉（0 帧）。它存在的意义是确认上面的
// `released_then_recapture_clears_held_key` 不是空断言——如果连「不 reset 也照常产帧」，
// 那条回归锁就形同虚设。

#[test]
fn no_reset_drops_held_key_on_recapture() {
    let mut m = Machine::new();
    let mut t = Translator::new(Config::default());
    let mut frames: Vec<Encoded> = Vec::new();

    m.handle(Event::UsbConnected);
    m.handle(Event::Capture);
    feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    assert_eq!(t.pressed_count(), 1);

    // Release（Q）：拿到 effect，但**刻意不调用 apply_effects（不 reset）**——模拟缺陷编排层
    let rfx = m.handle(Event::Release);
    let _ = rfx; // 故意丢弃，不兑现 ResetTranslator
    assert_eq!(t.pressed_count(), 1, "缺陷编排层不 reset → A 仍残留在按下集合");

    // 再接管
    m.handle(Event::Capture);
    // 再按 A → 被 add_key 去重 → 0 帧（丢键）
    let a = feed(&mut t, &m, InputEvent::Key(KeyEvent::Down { vk: vk::VK_A, extended: false }), &mut frames);
    assert_eq!(a, 0, "未 reset 时再按 A 会被去重吞掉（反向对照）");
}

// ===================== Ctrl+C 四帧经 Decoder 还原为精确 key 字段 =====================
//
// 验证 translator 产出的 golden 帧能被 Decoder 逐帧还原为 (modifier, keycode)，
// 与 phase3 附 1 的语义一致（不只是字节相同，而是协议层语义相同）。

#[test]
fn ctrl_c_frames_decode_to_exact_key_fields() {
    let mut t = Translator::new(Config::default());
    let frames: Vec<Encoded> = vec![
        t.translate(InputEvent::Key(KeyEvent::Down { vk: vk::VK_LCONTROL, extended: false })).frames[0],
        t.translate(InputEvent::Key(KeyEvent::Down { vk: vk::VK_C, extended: false })).frames[0],
        t.translate(InputEvent::Key(KeyEvent::Up { vk: vk::VK_C, extended: false })).frames[0],
        t.translate(InputEvent::Key(KeyEvent::Up { vk: vk::VK_LCONTROL, extended: false })).frames[0],
    ];

    let expected: Vec<Option<(u8, u8)>> = vec![
        Some((0x01, 0x00)), // Ctrl down：modifier=0x01, keycode=0x00
        Some((0x00, 0x06)), // C down：纯键，modifier=0x00（契约决策 5！）
        Some((0x00, 0x06)), // C up
        Some((0x01, 0x00)), // Ctrl up
    ];
    for (f, exp) in frames.iter().zip(expected.iter()) {
        let mut d = Decoder::new();
        let mut got = None;
        for x in f.as_slice() {
            if let Ok(Some(fr)) = d.push(*x) {
                got = fr.key();
            }
        }
        assert_eq!(got, *exp, "Ctrl+C 帧经 Decoder 还原的 key 字段必须精确");
    }
}

// ===================== 健壮性：会话批容量不溢出 =====================
//
// 顺带确认单个事件产出的帧数恒 ≤ MAX_FRAMES_PER_EVENT（4.4 不变量在会话中也成立）。

#[test]
fn session_event_batch_never_exceeds_capacity() {
    let mut t = Translator::new(Config::default());
    // 极端：一次性巨大位移（应被拆帧上限钳成 MAX_FRAMES_PER_EVENT 段）
    let b = t.translate(InputEvent::Mouse(MouseEvent::Move { dx: 100_000, dy: 0 }));
    assert!(b.len <= MAX_FRAMES_PER_EVENT);
}
