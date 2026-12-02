//! 热键数据模型 —— **纯逻辑，零 Windows 依赖**。
//!
//! 本模块是热键组合的**单一事实来源**：`config.toml [hotkeys]` 的解析、`input-hook::classify`
//! 的组合识别、`RegisterHotKey` 的 mods/vk 映射、托盘 tooltip 文案，四处都从这里取值
//! （见 `docs/hotkey-config.md` A1/A3）。只改一处会造成「按新键无效 / 文案说谎」。
//!
//! ## 位布局约定（与 `input-hook::classify` 对齐）
//!
//! [`ModBits`] 的 3 位是**归一化**掩码（左右修饰键折叠到同一位）：
//! `CTRL=0x01 / ALT=0x02 / SHIFT=0x04`。这恰好等于 `classify` 的 `MOD_LCTRL/MOD_LALT/
//! MOD_LSHIFT`；其右修饰键位 `MOD_RCTRL/MOD_RALT/MOD_RSHIFT = 0x08/0x10/0x20`
//! 是本布局左移 3 位。因此 [`normalize_mods`] 只需 `(m & 0x07) | ((m >> 3) & 0x07)`，
//! 可直接吃 `classify` 的 6 位掩码，且对 3 位值幂等。
//!
//! ## 默认值
//!
//! [`DEFAULT_CAPTURE`] = `Alt+Shift+Z`（接管）/ [`DEFAULT_RELEASE`] = `Alt+Shift+Q`（释放）。
//! A3 起 `win::HotkeySet::register(specs)` 与 `input-hook` 的 `ComboSpec` 均从本模块取值
//! （前者直接传 spec，后者经 pc-remote 拆成 `(mods, vk)` 数字对，守住依赖红线）。

use core::fmt;

use hid_translator::vk;

/// 归一化修饰键位掩码常量（左/右修饰键归一到同一位）。
///
/// `ModBits::CTRL | ModBits::ALT` 即 `Alt+Ctrl`。同时以顶层常量
/// [`CTRL`](crate::spec::CTRL) / [`ALT`](crate::spec::ALT) / [`SHIFT`](crate::spec::SHIFT)
/// 重导出，便于下游简写。
#[allow(non_snake_case)]
pub mod ModBits {
    /// Ctrl（`input-hook::classify::MOD_LCTRL | MOD_RCTRL` 归一后）。
    pub const CTRL: u8 = 0x01;
    /// Alt（`classify::MOD_LALT | MOD_RALT` 归一后）。
    pub const ALT: u8 = 0x02;
    /// Shift（`classify::MOD_LSHIFT | MOD_RSHIFT` 归一后）。
    pub const SHIFT: u8 = 0x04;
    /// 三者全置位（合法修饰键位的上界）。
    pub const ALL: u8 = CTRL | ALT | SHIFT;
}

pub use ModBits::{ALL, ALT, CTRL, SHIFT};

/// 把 `input-hook::classify` 的 6 位左右分离掩码折叠成 3 位归一化掩码。
///
/// - `0x08/0x10/0x20`（RCtrl/RAlt/RShift）→ `0x01/0x02/0x04`；
/// - 已是 3 位归一化值时**幂等**；
/// - 高位多余位（`0x40/0x80`）被丢弃，绝不 panic。
#[inline]
pub fn normalize_mods(mods: u8) -> u8 {
    (mods & ALL) | ((mods >> 3) & ALL)
}

/// 一个热键组合：**归一化修饰键掩码 + 主键 VK**。
///
/// `Clone, Copy, PartialEq, Eq` 让配置层 / 原子量 / 状态机可无损传递与比较；
/// 相等即表示「同一个组合」（左右修饰键差异已在构造时归一）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    /// 归一化修饰键掩码（[`ModBits`] 位或；左右已折叠）。
    pub mods: u8,
    /// 主键 Windows 虚拟键码（`u16`，取自 [`hid_translator::vk`]，非修饰键）。
    pub vk: u16,
}

/// 默认接管热键：`Alt+Shift+Z`（`vk::VK_Z = 0x5A`）。
pub const DEFAULT_CAPTURE: HotkeySpec = HotkeySpec {
    mods: ALT | SHIFT,
    vk: vk::VK_Z,
};

/// 默认释放热键：`Alt+Shift+Q`（`vk::VK_Q = 0x51`）。
pub const DEFAULT_RELEASE: HotkeySpec = HotkeySpec {
    mods: ALT | SHIFT,
    vk: vk::VK_Q,
};

impl HotkeySpec {
    /// 该组合是否命中给定的 `(vk, mods)`。
    ///
    /// `mods` 既接受 3 位归一化值，也接受 `classify` 的 6 位左右分离值——
    /// 内部统一走 [`normalize_mods`]，因此「按左 Alt 还是右 Alt」不影响匹配。
    #[inline]
    pub fn matches(&self, vk: u16, mods: u8) -> bool {
        self.vk == vk && self.mods == normalize_mods(mods)
    }

    /// 是否至少带一个修饰键（UI 层可用它拒绝裸单键热键，避免抢占普通输入）。
    #[inline]
    pub fn has_any_modifier(&self) -> bool {
        self.mods != 0
    }

    /// 与另一个组合是否冲突（归一化后 mods 与 vk 全等）。
    ///
    /// 语义上等价于 `PartialEq`，独立命名便于冲突检测步骤直接调用并写清意图。
    #[inline]
    pub fn conflicts_with(&self, other: &HotkeySpec) -> bool {
        normalize_mods(self.mods) == normalize_mods(other.mods) && self.vk == other.vk
    }
}

/// 热键字符串解析错误（配置手改 / 弹窗回填时给出明确原因）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// 空串或全空白。
    Empty,
    /// 段内为空（如 `Alt++Z`）或无法识别的 token。
    UnknownToken(String),
    /// Esc / Escape 被用作主键（弹窗用它做取消键，禁止设为热键）。
    EscNotAllowed,
    /// 只有修饰键、没有主键（如 `Ctrl+Shift`）。
    NoPrimary,
    /// 出现两个及以上主键（如 `Alt+Z+Q`）。
    MultiplePrimary,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => write!(f, "热键不能为空"),
            ParseError::UnknownToken(t) => write!(f, "无法识别的热键片段：{t:?}"),
            ParseError::EscNotAllowed => write!(f, "Esc 是取消键，不能设为热键主键"),
            ParseError::NoPrimary => write!(f, "热键缺少主键（只有修饰键）"),
            ParseError::MultiplePrimary => write!(f, "热键只能有一个主键"),
        }
    }
}

impl std::error::Error for ParseError {}

/// 解析 `Alt+Shift+Z` / `Ctrl+Alt+Shift+K` 这类字符串。
///
/// - 大小写不敏感；`+` 两侧空白忽略；
/// - 修饰键顺序无关、左右名归一（`LAlt`/`RightShift`/`Menu` 等均折叠）；
/// - 重复修饰键自动去重；
/// - 必须有且仅有一个主键，且主键必须属于 [`is_valid_primary`] 白名单；
/// - `Esc`/`Escape` 明确拒绝（弹窗的取消键）。
pub fn parse(input: &str) -> Result<HotkeySpec, ParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ParseError::Empty);
    }

    let mut mods = 0u8;
    let mut primary: Option<u16> = None;
    for raw in trimmed.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            return Err(ParseError::UnknownToken(String::new()));
        }
        if let Some(bit) = modifier_bit(token) {
            mods |= bit;
            continue;
        }
        if is_esc_token(token) {
            return Err(ParseError::EscNotAllowed);
        }
        if let Some(vk) = primary_from_name(token) {
            if primary.is_some() {
                return Err(ParseError::MultiplePrimary);
            }
            primary = Some(vk);
            continue;
        }
        return Err(ParseError::UnknownToken(token.to_string()));
    }

    let vk = primary.ok_or(ParseError::NoPrimary)?;
    Ok(HotkeySpec { mods, vk })
}

/// 修饰键别名 → 归一化位。左右名一并接受，统一折到同一位。
fn modifier_bit(token: &str) -> Option<u8> {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "lctrl" | "leftctrl" | "rctrl" | "rightctrl" => Some(CTRL),
        "alt" | "menu" | "lalt" | "leftalt" | "ralt" | "rightalt" => Some(ALT),
        "shift" | "lshift" | "leftshift" | "rshift" | "rightshift" => Some(SHIFT),
        _ => None,
    }
}

/// `Esc`/`Escape` 的若干写法（弹窗取消键，禁止作主键）。
fn is_esc_token(token: &str) -> bool {
    matches!(token.to_ascii_lowercase().as_str(), "esc" | "escape" | "esckey")
}

/// 主键名 → VK。与 [`primary_name`] 互逆，构成 parse/display 往返的单一事实来源。
///
/// 白名单：A-Z、0-9、F1-F12、方向键、Space，以及美式符号行的常见可打印键。
/// 不含 Esc / Enter / Win / PrintScreen / 媒体键 / 小键盘（避免误触与系统保留键）。
pub fn primary_from_name(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() == 1 {
        if bytes[0].is_ascii_uppercase() {
            return Some(vk::VK_A + (bytes[0] - b'A') as u16);
        }
        if bytes[0].is_ascii_digit() {
            return Some(vk::VK_0 + (bytes[0] - b'0') as u16);
        }
    }
    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u8>() {
            if (1..=12).contains(&n) {
                return Some(vk::VK_F1 + n as u16 - 1);
            }
        }
    }
    match upper.as_str() {
        "SPACE" | "SPACEBAR" => Some(vk::VK_SPACE),
        "UP" => Some(vk::VK_UP),
        "DOWN" => Some(vk::VK_DOWN),
        "LEFT" => Some(vk::VK_LEFT),
        "RIGHT" => Some(vk::VK_RIGHT),
        "COMMA" | "," => Some(vk::VK_OEM_COMMA),
        "PERIOD" | "." => Some(vk::VK_OEM_PERIOD),
        "SEMICOLON" | ";" => Some(vk::VK_OEM_1),
        "QUOTE" | "'" => Some(vk::VK_OEM_7),
        "MINUS" | "-" => Some(vk::VK_OEM_MINUS),
        "EQUAL" | "PLUS" | "=" => Some(vk::VK_OEM_PLUS),
        "SLASH" | "/" => Some(vk::VK_OEM_2),
        "BACKSLASH" | "\\" => Some(vk::VK_OEM_5),
        "LBRACKET" | "[" => Some(vk::VK_OEM_4),
        "RBRACKET" | "]" => Some(vk::VK_OEM_6),
        "BACKQUOTE" | "TILDE" | "`" => Some(vk::VK_OEM_3),
        _ => None,
    }
}

/// 主键 VK → 规范显示名。不在白名单返回 `None`（[`is_valid_primary`] 由此派生）。
pub fn primary_name(vk: u16) -> Option<&'static str> {
    // 静态表项都是 `'static` 字符串字面量；match 的区间已保证索引在表长内，
    // 仍用 `.get().copied()` 兜底，让本函数对任意 u16 都绝不 panic。
    const LETTERS: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
        "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const FKEYS: [&str; 12] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
    ];
    match vk {
        vk::VK_A..=vk::VK_Z => LETTERS.get((vk - vk::VK_A) as usize).copied(),
        vk::VK_0..=vk::VK_9 => DIGITS.get((vk - vk::VK_0) as usize).copied(),
        vk::VK_F1..=vk::VK_F12 => FKEYS.get((vk - vk::VK_F1) as usize).copied(),
        vk::VK_SPACE => Some("Space"),
        vk::VK_UP => Some("Up"),
        vk::VK_DOWN => Some("Down"),
        vk::VK_LEFT => Some("Left"),
        vk::VK_RIGHT => Some("Right"),
        vk::VK_OEM_COMMA => Some("Comma"),
        vk::VK_OEM_PERIOD => Some("Period"),
        vk::VK_OEM_1 => Some("Semicolon"),
        vk::VK_OEM_7 => Some("Quote"),
        vk::VK_OEM_MINUS => Some("Minus"),
        vk::VK_OEM_PLUS => Some("Equal"),
        vk::VK_OEM_2 => Some("Slash"),
        vk::VK_OEM_5 => Some("Backslash"),
        vk::VK_OEM_4 => Some("LBracket"),
        vk::VK_OEM_6 => Some("RBracket"),
        vk::VK_OEM_3 => Some("Backquote"),
        _ => None,
    }
}

/// 该 VK 是否可作热键主键（白名单 = 有规范显示名者）。
#[inline]
pub fn is_valid_primary(vk: u16) -> bool {
    primary_name(vk).is_some()
}

impl fmt::Display for HotkeySpec {
    /// 固定输出顺序 `Ctrl+Alt+Shift+Key`，只显示实际置位的修饰键。
    ///
    /// 未收录的 VK 用 `Vk(0x..)` 兜底，保证 Display 永不 panic、便于诊断坏配置。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut wrote = false;
        for (bit, label) in [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift")] {
            if self.mods & bit != 0 {
                if wrote {
                    f.write_str("+")?;
                }
                f.write_str(label)?;
                wrote = true;
            }
        }
        if wrote {
            f.write_str("+")?;
        }
        match primary_name(self.vk) {
            Some(name) => f.write_str(name),
            None => write!(f, "Vk({:#04X})", self.vk),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1) 默认值精确：Alt+Shift+Z 接管 / Alt+Shift+Q 释放。
    #[test]
    fn defaults_are_exact() {
        assert_eq!(DEFAULT_CAPTURE.mods, ALT | SHIFT);
        assert_eq!(DEFAULT_CAPTURE.vk, vk::VK_Z);
        assert_eq!(DEFAULT_RELEASE.mods, ALT | SHIFT);
        assert_eq!(DEFAULT_RELEASE.vk, vk::VK_Q);
        assert_eq!(DEFAULT_CAPTURE.to_string(), "Alt+Shift+Z");
        assert_eq!(DEFAULT_RELEASE.to_string(), "Alt+Shift+Q");
    }

    /// 2) parse → Display → parse 往返无损（含无修饰键、F 键、符号键）。
    #[test]
    fn parse_display_roundtrip() {
        for text in [
            "Alt+Shift+Z",
            "Ctrl+Alt+Shift+K",
            "F5",
            "Alt+Space",
            "Shift+Comma",
            "Ctrl+Left",
        ] {
            let spec = parse(text).unwrap_or_else(|e| panic!("parse({text}) 失败：{e}"));
            let back = parse(&spec.to_string()).unwrap_or_else(|e| panic!("回读 {spec} 失败：{e}"));
            assert_eq!(spec, back, "text={text}, display={spec}");
        }
    }

    /// 3) 修饰键顺序 / 大小写 / 左右名 / 重复项全部归一。
    #[test]
    fn parse_ignores_modifier_order_case_and_sides() {
        let want = parse("Alt+Shift+Z").unwrap();
        assert_eq!(want, parse("shift+alt+z").unwrap());
        assert_eq!(want, parse("RShift+LeftAlt+Z").unwrap());
        assert_eq!(want, parse("Alt+ALT+Shift+shift+Z").unwrap());
        assert_eq!(want, parse(" Menu + RightShift + z ").unwrap());
    }

    /// 4) 纯修饰键 / Esc 被拒（Esc 是弹窗取消键）。
    #[test]
    fn parse_rejects_modifier_only_and_esc() {
        assert_eq!(parse("Ctrl+Shift"), Err(ParseError::NoPrimary));
        assert_eq!(parse("Alt+Esc"), Err(ParseError::EscNotAllowed));
        assert_eq!(parse("Escape"), Err(ParseError::EscNotAllowed));
    }

    /// 5) 空串 / 未知 token / 多主键被拒。
    #[test]
    fn parse_rejects_empty_unknown_and_multiple_primary() {
        assert_eq!(parse(""), Err(ParseError::Empty));
        assert_eq!(parse("   "), Err(ParseError::Empty));
        assert_eq!(parse("Alt++Z"), Err(ParseError::UnknownToken(String::new())));
        assert!(matches!(parse("Alt+Foge"), Err(ParseError::UnknownToken(_))));
        assert_eq!(parse("Alt+Z+Q"), Err(ParseError::MultiplePrimary));
    }

    /// 6) matches 吃 classify 的 6 位左右分离掩码，结果与左右无关。
    #[test]
    fn matches_ignores_left_right_modifiers() {
        const MOD_LALT: u8 = 0x02;
        const MOD_LSHIFT: u8 = 0x04;
        const MOD_RALT: u8 = 0x10;
        const MOD_RSHIFT: u8 = 0x20;
        let cap = DEFAULT_CAPTURE;
        assert!(cap.matches(vk::VK_Z, MOD_LALT | MOD_LSHIFT));
        assert!(cap.matches(vk::VK_Z, MOD_RALT | MOD_RSHIFT));
        assert!(cap.matches(vk::VK_Z, MOD_LALT | MOD_RSHIFT));
        assert!(cap.matches(vk::VK_Z, ALT | SHIFT)); // 3 位归一化值也认
        assert!(!cap.matches(vk::VK_Z, ALT)); // 缺 Shift
        assert!(!cap.matches(vk::VK_Z, ALT | SHIFT | CTRL)); // 多 Ctrl
        assert!(!cap.matches(vk::VK_Q, ALT | SHIFT)); // 换主键
    }

    /// 7) normalize_mods 左右折叠 + 幂等。
    #[test]
    fn normalize_mods_folds_both_sides_and_is_idempotent() {
        assert_eq!(normalize_mods(0x08), CTRL);
        assert_eq!(normalize_mods(0x10), ALT);
        assert_eq!(normalize_mods(0x20), SHIFT);
        assert_eq!(normalize_mods(0x38), ALL);
        assert_eq!(normalize_mods(ALL), ALL);
        assert_eq!(normalize_mods(normalize_mods(0x3F)), ALL);
        assert_eq!(normalize_mods(0xC0), 0, "多余高位应丢弃");
    }

    /// 8) 主键白名单：允许字母/数字/F/方向/Space/符号；拒绝 Esc/修饰键/Win/系统键。
    #[test]
    fn is_valid_primary_whitelist() {
        for v in [
            vk::VK_A,
            vk::VK_Z,
            vk::VK_0,
            vk::VK_9,
            vk::VK_F1,
            vk::VK_F12,
            vk::VK_SPACE,
            vk::VK_UP,
            vk::VK_DOWN,
            vk::VK_LEFT,
            vk::VK_RIGHT,
            vk::VK_OEM_COMMA,
            vk::VK_OEM_PERIOD,
            vk::VK_OEM_1,
            vk::VK_OEM_7,
        ] {
            assert!(is_valid_primary(v), "VK {v:#04X} 应在白名单");
        }
        for v in [
            vk::VK_ESCAPE,
            vk::VK_CONTROL,
            vk::VK_MENU,
            vk::VK_SHIFT,
            vk::VK_LWIN,
            vk::VK_RETURN,
            vk::VK_SNAPSHOT,
            vk::VK_F13,
            0xFF,
            0x00,
        ] {
            assert!(!is_valid_primary(v), "VK {v:#04X} 不该在白名单");
        }
    }

    /// 9) 两默认热键互不冲突；左右写法归一后判为同一组合。
    #[test]
    fn defaults_do_not_conflict() {
        assert!(!DEFAULT_CAPTURE.conflicts_with(&DEFAULT_RELEASE));
        assert!(DEFAULT_CAPTURE.conflicts_with(&parse("shift+alt+z").unwrap()));
        assert!(DEFAULT_RELEASE.conflicts_with(&HotkeySpec {
            mods: ALT | SHIFT,
            vk: vk::VK_Q,
        }));
    }

    /// 10) 错误类型可 Debug + 相等；Display 给出可读中文。
    #[test]
    fn error_is_debug_partial_eq_and_displayable() {
        assert_eq!(ParseError::Empty, ParseError::Empty);
        assert_ne!(ParseError::Empty, ParseError::NoPrimary);
        let e = ParseError::UnknownToken("x".to_string());
        assert_eq!(e, ParseError::UnknownToken("x".to_string()));
        assert!(e.to_string().contains("x"));
        assert!(ParseError::EscNotAllowed.to_string().contains("Esc"));
    }

    /// 11) Display 修饰键顺序固定为 Ctrl→Alt→Shift，与输入顺序无关。
    #[test]
    fn display_modifier_order_is_canonical() {
        let spec = parse("Shift+Alt+Ctrl+K").unwrap();
        assert_eq!(spec.to_string(), "Ctrl+Alt+Shift+K");
        assert!(DEFAULT_CAPTURE.has_any_modifier());
        assert!(!parse("F5").unwrap().has_any_modifier());
    }
}
