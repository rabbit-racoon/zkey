//! classify —— 组合键识别 + 钩子动作决策的**纯逻辑**模块（OS 无关，可跨平台 `cargo test`）。
//!
//! 本模块**不引用任何 `windows` 直接类型**，只用 `u16` / `u8` 数字与 `hid-translator` /
//! `state-machine` 的纯枚举。真实的 `KBDLLHOOKSTRUCT` 字段读取只发生在 `hook.rs`
//! （`#[cfg(windows)]`），保证决策逻辑可在 CI（无 Windows）上自动测试
//! （docs/phase6.md 附 2 红线 1）。

use hid_translator::{vk, KeyEvent};

/// 修饰键位本地视图（与 hid-translator 的 mods 语义一致：单字节、按位 OR）。
pub const MOD_LCTRL: u8 = 0x01;
pub const MOD_LALT: u8 = 0x02;
pub const MOD_LSHIFT: u8 = 0x04;
pub const MOD_RCTRL: u8 = 0x08;
pub const MOD_RALT: u8 = 0x10;
pub const MOD_RSHIFT: u8 = 0x20;

/// 任一 Ctrl 按下（左或右）。
#[inline]
pub fn any_ctrl(m: u8) -> bool {
    m & (MOD_LCTRL | MOD_RCTRL) != 0
}

/// 任一 Alt 按下（左或右）。
#[inline]
pub fn any_alt(m: u8) -> bool {
    m & (MOD_LALT | MOD_RALT) != 0
}

/// 任一 Shift 按下（左或右）。
#[inline]
pub fn any_shift(m: u8) -> bool {
    m & (MOD_LSHIFT | MOD_RSHIFT) != 0
}

/// 组合键的**纯数字**表示（`hotkey-config` A3）。
///
/// 故意不依赖 `hotkey` crate（phase7 红线：input-hook 只依赖纯逻辑 crate + windows），
/// 由上层 `pc-remote` 把 `hotkey::spec::HotkeySpec { mods, vk }` 拆成数字对传进来。
/// `mods` 用与 [`hotkey::spec`] 相同的 3 位归一化语义（CTRL=1/ALT=2/SHIFT=4），
/// 但本模块不引用那个 crate——位布局在 [`ComboSpec::matches`] 里自洽实现。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComboSpec {
    /// 归一化修饰键位（可用 [`MOD_LCTRL`] / [`MOD_LALT`] / [`MOD_LSHIFT`] 值或）。
    pub mods: u8,
    /// 主键 Windows 虚拟键码。
    pub vk: u16,
}

impl ComboSpec {
    /// 数字对构造（`pc-remote` 侧把 `HotkeySpec` 的两个字段直接传入）。
    pub const fn new(mods: u8, vk: u16) -> Self {
        ComboSpec { mods, vk }
    }

    /// 命中判定：左右修饰键折叠成 3 位后**精确相等**。
    ///
    /// 折叠规则与 `hotkey::spec::normalize_mods` 一致：低 3 位 LEFT、右移 3 位取低 3 位 RIGHT。
    /// 精确相等意味着「多按了未配置修饰键」不算命中（例如配 Alt+Shift+Z 时按 Ctrl+Alt+Shift+Z
    /// 不会误触发），与 A1 的 `HotkeySpec::matches` 语义一致。
    #[inline]
    pub fn matches(&self, vk: u16, mods: u8) -> bool {
        const THREE: u8 = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        let normalized = (mods & THREE) | ((mods >> 3) & THREE);
        self.vk == vk && self.mods == normalized
    }
}

/// 产品新默认（docs/hotkey-config.md R4）：`Alt+Shift+Z` 接管 / `Alt+Shift+Q` 释放。
///
/// 由 `HookOptions::default()` 使用；跨 crate 单测断言它与 `hotkey::spec::DEFAULT_*` 的数字对相等。
pub const DEFAULT_CAPTURE: ComboSpec = ComboSpec::new(MOD_LALT | MOD_LSHIFT, vk::VK_Z);
pub const DEFAULT_RELEASE: ComboSpec = ComboSpec::new(MOD_LALT | MOD_LSHIFT, vk::VK_Q);

/// 6.x harness 与旧用例保留的历史硬编码默认：`Ctrl+Alt+Shift+K` / `Ctrl+Alt+Shift+Q`。
///
/// `is_capture_combo` / `is_release_combo` / `decide_keyboard_action` 仍走这两个值，
/// 保证 phase6 的 37 例测试与 examples 不改也能通过；生产路径用 `*_with` 版本注入配置。
pub const LEGACY_CAPTURE: ComboSpec =
    ComboSpec::new(MOD_LCTRL | MOD_LALT | MOD_LSHIFT, vk::VK_K);
pub const LEGACY_RELEASE: ComboSpec =
    ComboSpec::new(MOD_LCTRL | MOD_LALT | MOD_LSHIFT, vk::VK_Q);

/// 进入捕获组合：`Ctrl + Alt + Shift + K`（plan §3.4 / phase6 §6.2）的历史包装。
///
/// 修饰键判定用「任一 ctrl / alt / shift」，左右修饰键互换也认，提升误触容忍度。
/// `vk` 用 [`hid_translator::vk::VK_K`]（0x4B），单一事实来源，不在此硬编码 0x4B。
pub fn is_capture_combo(vk: u16, mods: u8) -> bool {
    LEGACY_CAPTURE.matches(vk, mods)
}

/// 释放组合：`Ctrl + Alt + Shift + Q`（plan §3.4：屏蔽中仍可达）的历史包装。
pub fn is_release_combo(vk: u16, mods: u8) -> bool {
    LEGACY_RELEASE.matches(vk, mods)
}

/// 钩子对一个**键盘事件**应做的动作（纯决策，`capturing` 由上层实时回查）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// 返回 0：不翻译，PC 正常响应（非捕获态普通键 / 释放后的键）。
    PassThrough,
    /// 翻译并 `emit_frames`，返回 1（屏蔽 PC，只控手机）；捕获态的普通键 / 修饰键。
    Block,
    /// 返回 0 + `signal(Event::Capture)`（进入捕获）。
    SignalCapture,
    /// 返回 0 + `signal(Event::Release)`（Q 透传到 PC，避免卡键，plan §3.4）。
    SignalRelease,
}

/// 钩子键盘动作决策（**可配置版**，A3）：把「捕获态 + 是否组合键」翻译成 [`KeyAction`]。
///
/// 语义（phase6 §6.2 / 附 2 红线 3）：
/// - 捕获态：`rel` 释放组合 → [`KeyAction::SignalRelease`]（返回 0，透传防卡键）；其余 → [`KeyAction::Block`]。
/// - 非捕获态：`cap` 捕获组合 → [`KeyAction::SignalCapture`]；其余 → [`KeyAction::PassThrough`]。
pub fn decide_keyboard_action_with(
    vk: u16,
    mods: u8,
    capturing: bool,
    cap: ComboSpec,
    rel: ComboSpec,
) -> KeyAction {
    if capturing {
        if rel.matches(vk, mods) {
            KeyAction::SignalRelease
        } else {
            KeyAction::Block
        }
    } else if cap.matches(vk, mods) {
        KeyAction::SignalCapture
    } else {
        KeyAction::PassThrough
    }
}

/// 历史签名包装（传 legacy 默认 spec），保留给 6.x harness / 旧用例。
pub fn decide_keyboard_action(vk: u16, mods: u8, capturing: bool) -> KeyAction {
    decide_keyboard_action_with(vk, mods, capturing, LEGACY_CAPTURE, LEGACY_RELEASE)
}

/// 钩子对一个**鼠标事件**应做的动作（鼠标无组合键概念，只有 Forward / Block）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// 返回 0：PC 正常响应。
    PassThrough,
    /// 翻译并 `emit_frames`，返回 1（屏蔽 PC）。
    Block,
}

/// 钩子鼠标动作决策：仅由「是否捕获态」决定（phase6 §6.5）。
pub fn decide_mouse_action(capturing: bool) -> MouseAction {
    if capturing {
        MouseAction::Block
    } else {
        MouseAction::PassThrough
    }
}

/// 从 LL 钩子事件的 vk + 扩展位构造与 [`hid_translator`] 对齐的 [`KeyEvent`]。
///
/// ⚠️ 本纯函数只给 **Down** 形态（便于单测扩展位判断）；真实 down / up 由 6.4 回调按
/// `wparam`（`WM_KEYDOWN`=0x100 / `WM_KEYUP`=0x101）决定，`Up` 形态由调用方直接构造
/// `KeyEvent::Up { vk, extended }`。`extended` 影响 RCtrl / RAlt / NumpadEnter 等扩展键映射。
pub fn to_key_event(vk: u32, extended: bool) -> KeyEvent {
    KeyEvent::Down {
        vk: vk as u16,
        extended,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 6.1 残留：mods 助手不变量（保持跨平台可测） ----
    #[test]
    fn any_ctrl_detects_both_sides() {
        assert!(any_ctrl(MOD_LCTRL));
        assert!(any_ctrl(MOD_RCTRL));
        assert!(!any_ctrl(MOD_LALT));
        assert!(!any_ctrl(0));
    }

    #[test]
    fn any_alt_detects_both_sides() {
        assert!(any_alt(MOD_LALT));
        assert!(any_alt(MOD_RALT));
        assert!(!any_alt(MOD_LSHIFT));
    }

    #[test]
    fn any_shift_detects_both_sides() {
        assert!(any_shift(MOD_LSHIFT));
        assert!(any_shift(MOD_RSHIFT));
        assert!(!any_shift(MOD_LCTRL));
    }

    #[test]
    fn combined_mods_evaluated_independently() {
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(any_ctrl(m) && any_alt(m) && any_shift(m));
        // 去掉 shift 后 any_shift 变 false，但不影响 ctrl / alt
        let m2 = m & !MOD_LSHIFT;
        assert!(any_ctrl(m2) && any_alt(m2) && !any_shift(m2));
    }

    // ---- 6.2：组合键识别 ----
    #[test]
    fn capture_combo_all_left_mods_true() {
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(is_capture_combo(vk::VK_K, m));
    }

    #[test]
    fn capture_combo_missing_shift_false() {
        // 缺 Shift → 不认
        let m = MOD_LCTRL | MOD_LALT;
        assert!(!is_capture_combo(vk::VK_K, m));
    }

    #[test]
    fn capture_combo_right_mods_true() {
        // 全用右侧修饰键也认（误触容忍）
        let m = MOD_RCTRL | MOD_RALT | MOD_RSHIFT;
        assert!(is_capture_combo(vk::VK_K, m));
    }

    #[test]
    fn capture_combo_mixed_sides_true() {
        // 左右混用也认
        let m = MOD_LCTRL | MOD_RALT | MOD_RSHIFT;
        assert!(is_capture_combo(vk::VK_K, m));
    }

    #[test]
    fn capture_combo_wrong_vk_false() {
        // Ctrl+Alt+Shift + A 不是捕获组合
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(!is_capture_combo(vk::VK_A, m));
    }

    #[test]
    fn release_combo_all_left_mods_true() {
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(is_release_combo(vk::VK_Q, m));
    }

    #[test]
    fn release_combo_vk_k_false() {
        // 释放组合必须 Q，K 不是
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(!is_release_combo(vk::VK_K, m));
    }

    #[test]
    fn non_combo_single_key_both_false() {
        // 单独的 A 键（即使带着全修饰）既不是捕获也不是释放组合
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert!(!is_capture_combo(vk::VK_A, m));
        assert!(!is_release_combo(vk::VK_A, m));
    }

    // ---- 6.2：键盘动作决策 ----
    #[test]
    fn decide_capturing_normal_key_blocks() {
        // 捕获态普通键 → Block（屏蔽并转发手机）
        assert_eq!(
            decide_keyboard_action(vk::VK_A, 0, true),
            KeyAction::Block
        );
    }

    #[test]
    fn decide_capturing_release_signal_release() {
        // 捕获态 Q 释放组合 → SignalRelease（返回 0，Q 透传，plan §3.4）
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert_eq!(
            decide_keyboard_action(vk::VK_Q, m, true),
            KeyAction::SignalRelease
        );
    }

    #[test]
    fn decide_capturing_capture_key_blocks() {
        // 捕获态再按 K → 仍是 Block（幂等，不重复 Capture）
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert_eq!(
            decide_keyboard_action(vk::VK_K, m, true),
            KeyAction::Block
        );
    }

    #[test]
    fn decide_not_capturing_normal_key_passthrough() {
        // 非捕获态普通键 → PassThrough
        assert_eq!(
            decide_keyboard_action(vk::VK_A, 0, false),
            KeyAction::PassThrough
        );
    }

    #[test]
    fn decide_not_capturing_capture_key_signal_capture() {
        // 非捕获态 K 捕获组合 → SignalCapture
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert_eq!(
            decide_keyboard_action(vk::VK_K, m, false),
            KeyAction::SignalCapture
        );
    }

    #[test]
    fn decide_not_capturing_release_key_passthrough() {
        // 非捕获态 Q 只是普通键 → PassThrough
        let m = MOD_LCTRL | MOD_LALT | MOD_LSHIFT;
        assert_eq!(
            decide_keyboard_action(vk::VK_Q, m, false),
            KeyAction::PassThrough
        );
    }

    // ---- 6.2：鼠标动作决策 ----
    #[test]
    fn mouse_action_capturing_blocks() {
        assert_eq!(decide_mouse_action(true), MouseAction::Block);
    }

    #[test]
    fn mouse_action_not_capturing_passthrough() {
        assert_eq!(decide_mouse_action(false), MouseAction::PassThrough);
    }

    // ---- 6.2：扩展位提取 ----
    #[test]
    fn to_key_event_rmenu_extended() {
        // RAlt = VK_RMENU(0xA5)，扩展键：extended 位应被保留
        assert_eq!(
            to_key_event(vk::VK_RMENU as u32, true),
            KeyEvent::Down {
                vk: vk::VK_RMENU,
                extended: true
            }
        );
    }

    #[test]
    fn to_key_event_truncates_u32_to_u16() {
        // u32 高位在 vk>u16 范围外时按 u16 截断（正常虚拟键码不会超）
        assert_eq!(
            to_key_event(0x0000_004B, false),
            KeyEvent::Down {
                vk: 0x004B,
                extended: false
            }
        );
    }

    // ---- hotkey-config A3：可配置组合键（ComboSpec） ----

    /// 新默认值 = Alt+Shift+Z / Alt+Shift+Q，数字对与 A1 常量一致。
    #[test]
    fn combo_defaults_are_alt_shift_z_q() {
        assert_eq!(DEFAULT_CAPTURE.mods, MOD_LALT | MOD_LSHIFT);
        assert_eq!(DEFAULT_CAPTURE.vk, vk::VK_Z);
        assert_eq!(DEFAULT_RELEASE.mods, MOD_LALT | MOD_LSHIFT);
        assert_eq!(DEFAULT_RELEASE.vk, vk::VK_Q);
        // 与 A1 常量的跨 crate 对齐断言放在 pc-remote bin 测试里（本 crate 不依赖 hotkey）。
    }

    /// 自定义 spec 命中：左右修饰键归一 + 精确 mods。
    #[test]
    fn combo_spec_matches_folds_left_right_and_is_exact() {
        let cap = ComboSpec::new(MOD_LCTRL | MOD_LALT, vk::VK_K); // Ctrl+Alt+K
        assert!(cap.matches(vk::VK_K, MOD_LCTRL | MOD_LALT));
        assert!(cap.matches(vk::VK_K, MOD_RCTRL | MOD_RALT)); // 右侧也认
        assert!(cap.matches(vk::VK_K, MOD_LCTRL | MOD_RALT)); // 混用也认
        assert!(!cap.matches(vk::VK_K, MOD_LCTRL | MOD_LALT | MOD_LSHIFT)); // 多 Shift 不认
        assert!(!cap.matches(vk::VK_K, MOD_LCTRL)); // 少 Alt 不认
        assert!(!cap.matches(vk::VK_A, MOD_LCTRL | MOD_LALT)); // 换 vk 不认
    }

    /// 历史包装仍走 Ctrl+Alt+Shift+K/Q，产品新默认组合不再被旧 API 误识别。
    #[test]
    fn legacy_wrappers_do_not_recognize_new_defaults() {
        let m = MOD_LALT | MOD_LSHIFT;
        assert!(!is_capture_combo(vk::VK_Z, m), "旧 API 不该认 Alt+Shift+Z");
        assert!(!is_release_combo(vk::VK_Q, m), "旧 API 不该认 Alt+Shift+Q");
        assert!(is_capture_combo(
            vk::VK_K,
            MOD_LCTRL | MOD_LALT | MOD_LSHIFT
        ));
        assert!(is_release_combo(
            vk::VK_Q,
            MOD_LCTRL | MOD_LALT | MOD_LSHIFT
        ));
    }

    /// 可配置决策：新默认组合在两条路径都命中，旧ctrl+shift+K 不再触发。
    #[test]
    fn decide_with_custom_specs_uses_new_defaults() {
        let m = MOD_LALT | MOD_LSHIFT;
        assert_eq!(
            decide_keyboard_action_with(vk::VK_Z, m, false, DEFAULT_CAPTURE, DEFAULT_RELEASE),
            KeyAction::SignalCapture
        );
        assert_eq!(
            decide_keyboard_action_with(vk::VK_Q, m, true, DEFAULT_CAPTURE, DEFAULT_RELEASE),
            KeyAction::SignalRelease
        );
        assert_eq!(
            decide_keyboard_action_with(
                vk::VK_K,
                MOD_LCTRL | MOD_LALT | MOD_LSHIFT,
                false,
                DEFAULT_CAPTURE,
                DEFAULT_RELEASE
            ),
            KeyAction::PassThrough,
            "旧 Ctrl+Alt+Shift+K 不应再触发 Capture"
        );
    }

    /// 自定义 spec（非默认）也正确驱动决策。
    #[test]
    fn decide_with_nondefault_specs() {
        let cap = ComboSpec::new(MOD_LCTRL | MOD_LSHIFT, vk::VK_R); // Ctrl+Shift+R
        let rel = ComboSpec::new(MOD_LALT, vk::VK_X); // Alt+X
        assert_eq!(
            decide_keyboard_action_with(vk::VK_R, MOD_LCTRL | MOD_LSHIFT, false, cap, rel),
            KeyAction::SignalCapture
        );
        assert_eq!(
            decide_keyboard_action_with(vk::VK_X, MOD_LALT, true, cap, rel),
            KeyAction::SignalRelease
        );
        assert_eq!(
            decide_keyboard_action_with(vk::VK_Z, MOD_LALT | MOD_LSHIFT, false, cap, rel),
            KeyAction::PassThrough
        );
    }
}
