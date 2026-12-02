//! VK → HID Usage 映射（纯函数，无 Windows 依赖）
//!
//! 把 Windows 虚拟键码（`vk: u16`）映射到 HID Keyboard/Keypad Page（`0x07`）Usage ID，
//! 并识别 8 个修饰键。所有 VK 常量自带（见 `mod vk`），**不引用 `windows` crate**——
//! 因此本 crate 在 Linux/macOS 也能 `cargo test`（plan §5.1 / §5.3）。
//!
//! ## 设计要点（phase4 §4.2）
//!
//! - `map_vk` 是**纯函数**：给定 `(vk, extended)` 必返回 `KeyAction` 四变体之一、**绝不 panic**，
//!   便于穷举 golden 与「遍历 `0x01..=0xFF` 完整性」测试（防 `match` 漏分支）。
//! - **锁键（Caps / Num / Scroll）按其真实 HID 码映射**（0x39 / 0x53 / 0x47），是否实际转发
//!   由 `forwardable` 的 `forward_lock` 把关，**默认 `true`**：捕获态下 PC 自身被屏蔽、只有手机
//!   在打字，大小写完全由手机自身 caps 状态决定，转发锁键 HID 码让手机逐次对齐，不存在
//!   PC/手机 desync（阶段 7 长测 fix：此前恒拦截 → 手机无法锁定大写）。`forward_lock=false`
//!   可回退到「恒不转发」旧行为。
//! - **Win 键（LGUI / RGUI）** 在 `map_vk` 里映射为其真实 HID 码；实际转发与否由
//!   `forwardable(_, forward_gui)` 把关，默认不转发（plan §3.5）。
//! - `VK_SNAPSHOT`(PrintScreen) / `VK_PAUSE` 无 Keyboard Page 码 → `Unsupported`。
//!
//! ⚠️ HID keycode 与 ASCII 码**不是一回事**：`A` 的 ASCII 是 `0x41`，HID 是 `0x04`。
//! 本表是完整 VK 表，不要照抄阶段 1.7 固件侧 `ascii_to_keycode()` 那张可打印字符简表。
//! `VK_OEM_*` 按**美式布局**固化（与 HID Usage 对齐），非美式布局留阶段 8 配置化。

use serial_protocol::modifier;

/// Windows 虚拟键码常量（自带，不依赖 `windows` crate）。
///
/// 数值取自 WinUser.h 的 `VK_*`。仅列出本工程需要的键；未列出的 VK 经 `map_vk`
/// 的兜底分支一律判 `Unsupported`。
pub mod vk {
    // ---- 字母 A..Z ----
    pub const VK_A: u16 = 0x41;
    pub const VK_B: u16 = 0x42;
    pub const VK_C: u16 = 0x43;
    pub const VK_D: u16 = 0x44;
    pub const VK_E: u16 = 0x45;
    pub const VK_F: u16 = 0x46;
    pub const VK_G: u16 = 0x47;
    pub const VK_H: u16 = 0x48;
    pub const VK_I: u16 = 0x49;
    pub const VK_J: u16 = 0x4A;
    pub const VK_K: u16 = 0x4B;
    pub const VK_L: u16 = 0x4C;
    pub const VK_M: u16 = 0x4D;
    pub const VK_N: u16 = 0x4E;
    pub const VK_O: u16 = 0x4F;
    pub const VK_P: u16 = 0x50;
    pub const VK_Q: u16 = 0x51;
    pub const VK_R: u16 = 0x52;
    pub const VK_S: u16 = 0x53;
    pub const VK_T: u16 = 0x54;
    pub const VK_U: u16 = 0x55;
    pub const VK_V: u16 = 0x56;
    pub const VK_W: u16 = 0x57;
    pub const VK_X: u16 = 0x58;
    pub const VK_Y: u16 = 0x59;
    pub const VK_Z: u16 = 0x5A;

    // ---- 数字 0..9 ----
    pub const VK_0: u16 = 0x30;
    pub const VK_1: u16 = 0x31;
    pub const VK_2: u16 = 0x32;
    pub const VK_3: u16 = 0x33;
    pub const VK_4: u16 = 0x34;
    pub const VK_5: u16 = 0x35;
    pub const VK_6: u16 = 0x36;
    pub const VK_7: u16 = 0x37;
    pub const VK_8: u16 = 0x38;
    pub const VK_9: u16 = 0x39;

    // ---- 功能键 F1..F24 ----
    pub const VK_F1: u16 = 0x70;
    pub const VK_F2: u16 = 0x71;
    pub const VK_F3: u16 = 0x72;
    pub const VK_F4: u16 = 0x73;
    pub const VK_F5: u16 = 0x74;
    pub const VK_F6: u16 = 0x75;
    pub const VK_F7: u16 = 0x76;
    pub const VK_F8: u16 = 0x77;
    pub const VK_F9: u16 = 0x78;
    pub const VK_F10: u16 = 0x79;
    pub const VK_F11: u16 = 0x7A;
    pub const VK_F12: u16 = 0x7B;
    pub const VK_F13: u16 = 0x7C;
    pub const VK_F14: u16 = 0x7D;
    pub const VK_F15: u16 = 0x7E;
    pub const VK_F16: u16 = 0x7F;
    pub const VK_F17: u16 = 0x80;
    pub const VK_F18: u16 = 0x81;
    pub const VK_F19: u16 = 0x82;
    pub const VK_F20: u16 = 0x83;
    pub const VK_F21: u16 = 0x84;
    pub const VK_F22: u16 = 0x85;
    pub const VK_F23: u16 = 0x86;
    pub const VK_F24: u16 = 0x87;

    // ---- 控制键 ----
    pub const VK_RETURN: u16 = 0x0D;
    pub const VK_ESCAPE: u16 = 0x1B;
    pub const VK_BACK: u16 = 0x08;
    pub const VK_TAB: u16 = 0x09;
    pub const VK_SPACE: u16 = 0x20;
    pub const VK_PAUSE: u16 = 0x13;

    // ---- 修饰键（generic / 左右）----
    pub const VK_SHIFT: u16 = 0x10;
    pub const VK_CONTROL: u16 = 0x11;
    pub const VK_MENU: u16 = 0x12; // Alt
    pub const VK_LSHIFT: u16 = 0xA0;
    pub const VK_RSHIFT: u16 = 0xA1;
    pub const VK_LCONTROL: u16 = 0xA2;
    pub const VK_RCONTROL: u16 = 0xA3;
    pub const VK_LMENU: u16 = 0xA4;
    pub const VK_RMENU: u16 = 0xA5;
    pub const VK_LWIN: u16 = 0x5B;
    pub const VK_RWIN: u16 = 0x5C;

    // ---- 方向键 ----
    pub const VK_LEFT: u16 = 0x25;
    pub const VK_UP: u16 = 0x26;
    pub const VK_RIGHT: u16 = 0x27;
    pub const VK_DOWN: u16 = 0x28;

    // ---- 编辑区 ----
    pub const VK_INSERT: u16 = 0x2D;
    pub const VK_DELETE: u16 = 0x2E;
    pub const VK_HOME: u16 = 0x24;
    pub const VK_END: u16 = 0x23;
    pub const VK_PRIOR: u16 = 0x21; // PageUp
    pub const VK_NEXT: u16 = 0x22; // PageDown

    // ---- 小键盘 ----
    pub const VK_NUMLOCK: u16 = 0x90;
    pub const VK_NUMPAD0: u16 = 0x60;
    pub const VK_NUMPAD1: u16 = 0x61;
    pub const VK_NUMPAD2: u16 = 0x62;
    pub const VK_NUMPAD3: u16 = 0x63;
    pub const VK_NUMPAD4: u16 = 0x64;
    pub const VK_NUMPAD5: u16 = 0x65;
    pub const VK_NUMPAD6: u16 = 0x66;
    pub const VK_NUMPAD7: u16 = 0x67;
    pub const VK_NUMPAD8: u16 = 0x68;
    pub const VK_NUMPAD9: u16 = 0x69;
    pub const VK_MULTIPLY: u16 = 0x6A;
    pub const VK_ADD: u16 = 0x6B;
    pub const VK_SUBTRACT: u16 = 0x6D;
    pub const VK_DECIMAL: u16 = 0x6E;
    pub const VK_DIVIDE: u16 = 0x6F;

    // ---- 锁键 / 系统键 ----
    pub const VK_CAPITAL: u16 = 0x14; // CapsLock
    pub const VK_SCROLL: u16 = 0x91;
    pub const VK_SNAPSHOT: u16 = 0x2C; // PrintScreen
    pub const VK_APPS: u16 = 0x5D;

    // ---- 符号行（美式布局）----
    pub const VK_OEM_3: u16 = 0xC0; // ` ~
    pub const VK_OEM_1: u16 = 0xBA; // ; :
    pub const VK_OEM_2: u16 = 0xBF; // / ?
    pub const VK_OEM_4: u16 = 0xDB; // [ {
    pub const VK_OEM_5: u16 = 0xDC; // \ |
    pub const VK_OEM_6: u16 = 0xDD; // ] }
    pub const VK_OEM_7: u16 = 0xDE; // ' "
    pub const VK_OEM_COMMA: u16 = 0xBC; // , <
    pub const VK_OEM_PERIOD: u16 = 0xBE; // . >
    pub const VK_OEM_MINUS: u16 = 0xBD; // - _
    pub const VK_OEM_PLUS: u16 = 0xBB; // = +

    // ---- 媒体键（Consumer Page 0x0C，4.5）----
    // 这些 VK 没有 Keyboard Page 码，映射到 Consumer usage（16 位），
    // 由 `Translator` 在 `enable_consumer=true` 时编码为 CMD_CONSUMER 帧。
    pub const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3; // → 0x00CD
    pub const VK_MEDIA_STOP: u16 = 0xB2; // → 0x00B7
    pub const VK_MEDIA_PREV_TRACK: u16 = 0xB1; // → 0x00B6
    pub const VK_MEDIA_NEXT_TRACK: u16 = 0xB0; // → 0x00B5
    pub const VK_VOLUME_MUTE: u16 = 0xAD; // → 0x00E2
    pub const VK_VOLUME_DOWN: u16 = 0xAE; // → 0x00EA
    pub const VK_VOLUME_UP: u16 = 0xAF; // → 0x00E9
}

/// 一次 VK 翻译的产出。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyAction {
    /// 修饰键位掩码（对应 `serial_protocol::modifier::*`）
    Modifier(u8),
    /// 普通键的 HID keycode
    Key(u8),
    /// 消费键 usage（4.5 填充）
    Consumer(u16),
    /// 不转发（Win 键默认 / PrintScreen / 未知 VK）
    Unsupported,
}

/// 把 Windows 虚拟键码翻译成 `KeyAction`（纯函数，绝不 panic）。
///
/// `extended` 对应 LL 钩子的 `KF_EXTENDED`：目前仅用于区分主 Enter（`0x28`）与
/// 小键盘 Enter（`0x58`）。其余键的左右区分走独立 VK（`VK_LCONTROL` 等），不依赖此位。
pub fn map_vk(vk: u16, extended: bool) -> KeyAction {
    use vk::*;
    match vk {
        // ---- 修饰键 8 位（与 serial_protocol::modifier 逐项对齐）----
        VK_CONTROL | VK_LCONTROL => KeyAction::Modifier(modifier::LCTRL),
        VK_RCONTROL => KeyAction::Modifier(modifier::RCTRL),
        VK_SHIFT | VK_LSHIFT => KeyAction::Modifier(modifier::LSHIFT),
        VK_RSHIFT => KeyAction::Modifier(modifier::RSHIFT),
        VK_MENU => KeyAction::Modifier(modifier::LALT), // 无 extended 默认 LALT
        VK_RMENU => KeyAction::Modifier(modifier::RALT),
        VK_LWIN => KeyAction::Modifier(modifier::LGUI),
        VK_RWIN => KeyAction::Modifier(modifier::RGUI),

        // ---- 字母 A..Z：HID 0x04..0x1D ----
        v @ VK_A..=VK_Z => KeyAction::Key((0x04 + (v - VK_A)) as u8),

        // ---- 数字 1..9 → 0x1E..0x26，0 → 0x27 ----
        v @ VK_1..=VK_9 => KeyAction::Key((0x1E + (v - VK_1)) as u8),
        VK_0 => KeyAction::Key(0x27),

        // ---- 功能键 ----
        VK_RETURN => {
            if extended {
                KeyAction::Key(0x58) // 小键盘 Enter
            } else {
                KeyAction::Key(0x28) // 主 Enter
            }
        }
        VK_ESCAPE => KeyAction::Key(0x29),
        VK_BACK => KeyAction::Key(0x2A),
        VK_TAB => KeyAction::Key(0x2B),
        VK_SPACE => KeyAction::Key(0x2C),

        // ---- 符号行（美式布局）----
        VK_OEM_MINUS => KeyAction::Key(0x2D),
        VK_OEM_PLUS => KeyAction::Key(0x2E),
        VK_OEM_4 => KeyAction::Key(0x2F),
        VK_OEM_6 => KeyAction::Key(0x30),
        VK_OEM_5 => KeyAction::Key(0x31),
        VK_OEM_1 => KeyAction::Key(0x33),
        VK_OEM_7 => KeyAction::Key(0x34),
        VK_OEM_3 => KeyAction::Key(0x35),
        VK_OEM_COMMA => KeyAction::Key(0x36),
        VK_OEM_PERIOD => KeyAction::Key(0x37),
        VK_OEM_2 => KeyAction::Key(0x38),

        // ---- F 键：F1..F12 → 0x3A..0x45；F13..F24 → 0x68..0x73 ----
        v @ VK_F1..=VK_F12 => KeyAction::Key((0x3A + (v - VK_F1)) as u8),
        v @ VK_F13..=VK_F24 => KeyAction::Key((0x68 + (v - VK_F13)) as u8),

        // ---- 编辑区 ----
        VK_INSERT => KeyAction::Key(0x49),
        VK_HOME => KeyAction::Key(0x4A),
        VK_PRIOR => KeyAction::Key(0x4B),
        VK_DELETE => KeyAction::Key(0x4C),
        VK_END => KeyAction::Key(0x4D),
        VK_NEXT => KeyAction::Key(0x4E),

        // ---- 方向键 ----
        VK_RIGHT => KeyAction::Key(0x4F),
        VK_LEFT => KeyAction::Key(0x50),
        VK_DOWN => KeyAction::Key(0x51),
        VK_UP => KeyAction::Key(0x52),

        // ---- 小键盘 ----
        VK_NUMLOCK => KeyAction::Key(0x53),
        VK_DIVIDE => KeyAction::Key(0x54),
        VK_MULTIPLY => KeyAction::Key(0x55),
        VK_SUBTRACT => KeyAction::Key(0x56),
        VK_ADD => KeyAction::Key(0x57),
        v @ VK_NUMPAD1..=VK_NUMPAD9 => KeyAction::Key((0x59 + (v - VK_NUMPAD1)) as u8),
        VK_NUMPAD0 => KeyAction::Key(0x62),
        VK_DECIMAL => KeyAction::Key(0x63),

        // ---- 应用键 ----
        VK_APPS => KeyAction::Key(0x65),

        // ---- 锁键：映射为真实 HID 码；是否转发由 forwardable() 的 forward_lock 决定（默认 true）----
        VK_CAPITAL => KeyAction::Key(0x39), // CapsLock
        VK_SCROLL => KeyAction::Key(0x47),  // ScrollLock

        // ---- 无 Keyboard Page 码 → 不转发 ----
        VK_SNAPSHOT | VK_PAUSE => KeyAction::Unsupported,

        // ---- 媒体键（Consumer Page 0x0C，4.5）：按下即触发，无 UP 语义 ----
        // usage 为 16 位 Consumer usage ID（小端编码进 CMD_CONSUMER 帧）
        VK_MEDIA_PLAY_PAUSE => KeyAction::Consumer(0x00CD),
        VK_MEDIA_STOP => KeyAction::Consumer(0x00B7),
        VK_MEDIA_PREV_TRACK => KeyAction::Consumer(0x00B6),
        VK_MEDIA_NEXT_TRACK => KeyAction::Consumer(0x00B5),
        VK_VOLUME_MUTE => KeyAction::Consumer(0x00E2),
        VK_VOLUME_DOWN => KeyAction::Consumer(0x00EA),
        VK_VOLUME_UP => KeyAction::Consumer(0x00E9),

        // ---- 未知 VK（含 0x00 / 0xFF / 保留值）----
        _ => KeyAction::Unsupported,
    }
}

/// HID keycode 中的三个锁键（Caps / Num / Scroll），手机无对应 LED 语义，永不转发。
fn is_lock_key(code: u8) -> bool {
    code == 0x39 || code == 0x53 || code == 0x47
}

/// 该动作是否应当实际转发（纯策略，无 Windows 依赖）。
///
/// 规则：
/// - `Unsupported` 直接否；
/// - Win 键（LGUI / RGUI）除非 `forward_gui = true` 否则否（plan §3.5）；
/// - 锁键（Caps / Num / Scroll）由 `forward_lock` 决定：默认 `true`（转发，让手机逐次对齐
///   大小写 / 数字锁 / 滚动锁状态）；`false` 时恒否（回退旧行为）。
/// - 其余（普通键、修饰键、小键盘、F、编辑、方向、Apps）是。
///
/// 阶段 7 编排层在发送前对每个 `KeyAction` 调用本函数把关。
pub fn forwardable(action: KeyAction, forward_gui: bool, forward_lock: bool) -> bool {
    match action {
        KeyAction::Unsupported => false,
        KeyAction::Modifier(m) if (m == modifier::LGUI || m == modifier::RGUI) && !forward_gui => false,
        KeyAction::Key(code) if is_lock_key(code) => forward_lock,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_protocol::modifier;
    use vk::*;

    // ---------- 字母 / 数字 golden（逐项断言）----------
    #[test]
    fn letter_a_and_z() {
        assert_eq!(map_vk(VK_A, false), KeyAction::Key(0x04));
        assert_eq!(map_vk(VK_Z, false), KeyAction::Key(0x1D));
    }

    #[test]
    fn all_letters_map_contiguous() {
        for v in VK_A..=VK_Z {
            let expected = (0x04 + (v - VK_A)) as u8;
            assert_eq!(map_vk(v, false), KeyAction::Key(expected), "VK {:#04X}", v);
        }
    }

    #[test]
    fn digit_1_9_and_0() {
        assert_eq!(map_vk(VK_1, false), KeyAction::Key(0x1E));
        assert_eq!(map_vk(VK_9, false), KeyAction::Key(0x26));
        assert_eq!(map_vk(VK_0, false), KeyAction::Key(0x27));
    }

    // ---------- 符号行（美式布局）----------
    #[test]
    fn oem_symbols() {
        assert_eq!(map_vk(VK_OEM_MINUS, false), KeyAction::Key(0x2D));
        assert_eq!(map_vk(VK_OEM_PLUS, false), KeyAction::Key(0x2E));
        assert_eq!(map_vk(VK_OEM_4, false), KeyAction::Key(0x2F));
        assert_eq!(map_vk(VK_OEM_6, false), KeyAction::Key(0x30));
        assert_eq!(map_vk(VK_OEM_5, false), KeyAction::Key(0x31));
        assert_eq!(map_vk(VK_OEM_1, false), KeyAction::Key(0x33));
        assert_eq!(map_vk(VK_OEM_7, false), KeyAction::Key(0x34));
        assert_eq!(map_vk(VK_OEM_3, false), KeyAction::Key(0x35));
        assert_eq!(map_vk(VK_OEM_COMMA, false), KeyAction::Key(0x36));
        assert_eq!(map_vk(VK_OEM_PERIOD, false), KeyAction::Key(0x37));
        assert_eq!(map_vk(VK_OEM_2, false), KeyAction::Key(0x38));
    }

    // ---------- 功能 / 编辑 / 方向 ----------
    #[test]
    fn control_keys() {
        assert_eq!(map_vk(VK_RETURN, false), KeyAction::Key(0x28));
        assert_eq!(map_vk(VK_ESCAPE, false), KeyAction::Key(0x29));
        assert_eq!(map_vk(VK_BACK, false), KeyAction::Key(0x2A));
        assert_eq!(map_vk(VK_TAB, false), KeyAction::Key(0x2B));
        assert_eq!(map_vk(VK_SPACE, false), KeyAction::Key(0x2C));
    }

    #[test]
    fn numpad_enter_distinguished_by_extended() {
        assert_eq!(map_vk(VK_RETURN, false), KeyAction::Key(0x28));
        assert_eq!(map_vk(VK_RETURN, true), KeyAction::Key(0x58));
    }

    #[test]
    fn editing_keys() {
        assert_eq!(map_vk(VK_INSERT, false), KeyAction::Key(0x49));
        assert_eq!(map_vk(VK_HOME, false), KeyAction::Key(0x4A));
        assert_eq!(map_vk(VK_PRIOR, false), KeyAction::Key(0x4B));
        assert_eq!(map_vk(VK_DELETE, false), KeyAction::Key(0x4C));
        assert_eq!(map_vk(VK_END, false), KeyAction::Key(0x4D));
        assert_eq!(map_vk(VK_NEXT, false), KeyAction::Key(0x4E));
    }

    #[test]
    fn arrow_keys() {
        assert_eq!(map_vk(VK_RIGHT, false), KeyAction::Key(0x4F));
        assert_eq!(map_vk(VK_LEFT, false), KeyAction::Key(0x50));
        assert_eq!(map_vk(VK_DOWN, false), KeyAction::Key(0x51));
        assert_eq!(map_vk(VK_UP, false), KeyAction::Key(0x52));
    }

    // ---------- F 键 ----------
    #[test]
    fn function_keys() {
        assert_eq!(map_vk(VK_F1, false), KeyAction::Key(0x3A));
        assert_eq!(map_vk(VK_F12, false), KeyAction::Key(0x45));
        assert_eq!(map_vk(VK_F13, false), KeyAction::Key(0x68));
        assert_eq!(map_vk(VK_F24, false), KeyAction::Key(0x73));
    }

    // ---------- 小键盘 ----------
    #[test]
    fn numpad_keys() {
        assert_eq!(map_vk(VK_NUMPAD0, false), KeyAction::Key(0x62));
        assert_eq!(map_vk(VK_NUMPAD9, false), KeyAction::Key(0x61));
        assert_eq!(map_vk(VK_DECIMAL, false), KeyAction::Key(0x63));
        assert_eq!(map_vk(VK_ADD, false), KeyAction::Key(0x57));
        assert_eq!(map_vk(VK_MULTIPLY, false), KeyAction::Key(0x55));
        assert_eq!(map_vk(VK_SUBTRACT, false), KeyAction::Key(0x56));
        assert_eq!(map_vk(VK_DIVIDE, false), KeyAction::Key(0x54));
        assert_eq!(map_vk(VK_NUMLOCK, false), KeyAction::Key(0x53));
    }

    #[test]
    fn numpad_digits_contiguous() {
        for v in VK_NUMPAD1..=VK_NUMPAD9 {
            let expected = (0x59 + (v - VK_NUMPAD1)) as u8;
            assert_eq!(map_vk(v, false), KeyAction::Key(expected), "VK {:#04X}", v);
        }
    }

    // ---------- 修饰键 8 项（掩码）----------
    #[test]
    fn modifier_masks() {
        assert_eq!(map_vk(VK_CONTROL, false), KeyAction::Modifier(modifier::LCTRL));
        assert_eq!(map_vk(VK_LCONTROL, false), KeyAction::Modifier(modifier::LCTRL));
        assert_eq!(map_vk(VK_RCONTROL, false), KeyAction::Modifier(modifier::RCTRL));
        assert_eq!(map_vk(VK_SHIFT, false), KeyAction::Modifier(modifier::LSHIFT));
        assert_eq!(map_vk(VK_LSHIFT, false), KeyAction::Modifier(modifier::LSHIFT));
        assert_eq!(map_vk(VK_RSHIFT, false), KeyAction::Modifier(modifier::RSHIFT));
        assert_eq!(map_vk(VK_MENU, false), KeyAction::Modifier(modifier::LALT));
        assert_eq!(map_vk(VK_RMENU, false), KeyAction::Modifier(modifier::RALT));
        assert_eq!(map_vk(VK_LWIN, false), KeyAction::Modifier(modifier::LGUI));
        assert_eq!(map_vk(VK_RWIN, false), KeyAction::Modifier(modifier::RGUI));
    }

    // ---------- 不转发 ----------
    #[test]
    fn win_key_default_blocked_but_gated_by_forward_gui() {
        let a = map_vk(VK_LWIN, false);
        assert_eq!(a, KeyAction::Modifier(modifier::LGUI));
        assert!(!forwardable(a, false, false)); // 默认不转发
        assert!(forwardable(a, true, false)); // forward_gui 时转发
        // 右 Win 同理
        assert!(!forwardable(map_vk(VK_RWIN, false), false, false));
        assert!(forwardable(map_vk(VK_RWIN, false), true, false));
    }

    #[test]
    fn printscreen_and_pause_always_unsupported() {
        assert_eq!(map_vk(VK_SNAPSHOT, false), KeyAction::Unsupported);
        assert_eq!(map_vk(VK_PAUSE, false), KeyAction::Unsupported);
        assert!(!forwardable(map_vk(VK_SNAPSHOT, false), false, false));
        assert!(!forwardable(map_vk(VK_SNAPSHOT, false), true, false));
    }

    #[test]
    fn lock_keys_gated_by_forward_lock() {
        // CapsLock / NumLock / ScrollLock 映射为真实 HID 码……
        assert_eq!(map_vk(VK_CAPITAL, false), KeyAction::Key(0x39));
        assert_eq!(map_vk(VK_NUMLOCK, false), KeyAction::Key(0x53));
        assert_eq!(map_vk(VK_SCROLL, false), KeyAction::Key(0x47));
        // ……forward_lock=false → 恒不转发（与 forward_gui 无关，回退旧行为）
        assert!(!forwardable(map_vk(VK_CAPITAL, false), false, false));
        assert!(!forwardable(map_vk(VK_CAPITAL, false), true, false));
        assert!(!forwardable(map_vk(VK_NUMLOCK, false), false, false));
        assert!(!forwardable(map_vk(VK_SCROLL, false), true, false));
        // forward_lock=true → 可转发（手机据此翻转 caps/num/scroll 状态）
        assert!(forwardable(map_vk(VK_CAPITAL, false), false, true));
        assert!(forwardable(map_vk(VK_NUMLOCK, false), false, true));
        assert!(forwardable(map_vk(VK_SCROLL, false), false, true));
    }

    // ---------- 未知 VK：不 panic ----------
    #[test]
    fn unknown_vk_unsupported() {
        assert_eq!(map_vk(0x00, false), KeyAction::Unsupported);
        assert_eq!(map_vk(0xFF, false), KeyAction::Unsupported);
        assert_eq!(map_vk(0x07, false), KeyAction::Unsupported); // 保留值
        assert_eq!(map_vk(0xE1, false), KeyAction::Unsupported); // IME 相关，未定义
    }

    // ---------- 完整性：遍历 0x01..=0xFF 不 panic，且必属四变体之一 ----------
    #[test]
    fn completeness_all_vk_without_panic() {
        for vk in 0x01u16..=0xFF {
            let a = map_vk(vk, false);
            match a {
                KeyAction::Modifier(_) | KeyAction::Key(_) | KeyAction::Consumer(_) | KeyAction::Unsupported => {}
            }
        }
        for vk in 0x01u16..=0xFF {
            let _ = map_vk(vk, true); // extended 路径（覆盖 Numpad Enter）
        }
    }

    // ---------- Apps 键 ----------
    #[test]
    fn apps_key() {
        assert_eq!(map_vk(VK_APPS, false), KeyAction::Key(0x65));
    }
}
