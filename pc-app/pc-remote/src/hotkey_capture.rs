//! 弹窗采键的**纯逻辑状态机**（hotkey-config A5）。
//!
//! 跨平台、零 Windows 类型：`hotkey_dialog.rs` 的 Win32 消息循环把每个按键事件喂给
//! [`KeyCapture::on_key`]，本模块只决定「继续 / 取消 / 采到了哪个组合」。这样修饰键累积、
//! Esc 取消、repeat / injected 忽略等规则全都能在 `cargo test` 里验证，不必依赖真机弹窗。
//!
//! ## 与 A1 `hotkey::spec` 的关系
//!
//! 本模块不重复定义 `HotkeySpec` / 修饰键位 / 主键白名单 / 显示格式，全部复用
//! [`hotkey::spec`]（热键数据的单一事实来源）。`display()` 直接委托 `HotkeySpec` 的
//! `Display`，保证「弹窗显示」与「配置文件里的字符串」逐字一致（R2 验收）。

use hid_translator::vk;
use hotkey::spec::{self, HotkeySpec, ALT, CTRL, SHIFT};

/// 一次按键事件后采键器的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureState {
    /// 尚未形成合法组合（修饰键累积中 / 主键不支持 / 抬键）。
    Pending,
    /// 用户按 Esc 取消（弹窗关闭且配置不变）。
    Cancelled,
    /// 采到合法组合（含至少一个修饰键，避免抢占普通输入）。
    Ready(HotkeySpec),
}

/// 弹窗采键状态机：只累积「已按下的修饰键」与「主键」，不持有任何 OS 资源。
#[derive(Clone, Debug, Default)]
pub struct KeyCapture {
    mods: u8,
    primary: Option<u16>,
}

/// Win32 修饰键 VK → A1 的归一化位（左右名折叠到同一位）。
fn modifier_bit(vk: u16) -> Option<u8> {
    match vk {
        vk::VK_CONTROL | vk::VK_LCONTROL | vk::VK_RCONTROL => Some(CTRL),
        vk::VK_MENU | vk::VK_LMENU | vk::VK_RMENU => Some(ALT),
        vk::VK_SHIFT | vk::VK_LSHIFT | vk::VK_RSHIFT => Some(SHIFT),
        _ => None,
    }
}

impl KeyCapture {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前归一化修饰键掩码（A1 的 3 位布局）。
    pub fn mods(&self) -> u8 {
        self.mods
    }

    /// 当前已采到的主键（仅 `Ready` 后为 `Some`）。
    pub fn primary(&self) -> Option<u16> {
        self.primary
    }

    /// 处理一个按键事件。
    ///
    /// - `injected == true`（软件模拟按键）**整条忽略**：热键必须由物理按键设定，
    ///   与 LL 钩子忽略 `LLMHF_INJECTED` 的红线一致；连 Esc 也不响应注入。
    /// - Esc 按下 → [`CaptureState::Cancelled`]（A1 也禁止把 Esc 设为主键）。
    /// - 修饰键 down/up → 累积 / 清除对应位；repeat 不重复处理（位运算本就幂等，
    ///   显式忽略让语义更清楚）。
    /// - 主键 down、非 repeat、在 A1 白名单内、且**至少带一个修饰键** → `Ready`。
    ///   裸单键被拒绝：它会抢占普通输入，`hotkey::spec::HotkeySpec::has_any_modifier`
    ///   正是为这个 UI 约束准备的。
    /// - 主键 up → 空操作（弹窗在 `Ready` 那一刻就关闭，不需要二次状态）。
    pub fn on_key(
        &mut self,
        vk: u16,
        is_down: bool,
        is_repeat: bool,
        injected: bool,
    ) -> CaptureState {
        if injected {
            return CaptureState::Pending;
        }

        if vk == vk::VK_ESCAPE {
            return if is_down {
                CaptureState::Cancelled
            } else {
                CaptureState::Pending
            };
        }

        if let Some(bit) = modifier_bit(vk) {
            if !is_repeat {
                if is_down {
                    self.mods |= bit;
                } else {
                    self.mods &= !bit;
                }
            }
            return CaptureState::Pending;
        }

        if !is_down || is_repeat {
            return CaptureState::Pending;
        }

        if spec::is_valid_primary(vk) && self.mods != 0 {
            self.primary = Some(vk);
            return CaptureState::Ready(HotkeySpec { mods: self.mods, vk });
        }

        CaptureState::Pending
    }

    /// 当前组合的显示串，**格式与 A1 `HotkeySpec::Display` 完全一致**（`Ctrl+Alt+Shift+Key`）。
    ///
    /// 未采到主键时只显示已按下的修饰键（如 `Alt+Shift`），供弹窗实时反馈；
    /// 采到主键后直接委托 `HotkeySpec`，所以 `parse(display())` 必定可逆。
    pub fn display(&self) -> String {
        match self.primary {
            Some(vk) => HotkeySpec {
                mods: self.mods,
                vk,
            }
            .to_string(),
            None => {
                let mut parts = Vec::with_capacity(3);
                for (bit, label) in [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift")] {
                    if self.mods & bit != 0 {
                        parts.push(label);
                    }
                }
                parts.join("+")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotkey::spec::DEFAULT_CAPTURE;

    fn press(c: &mut KeyCapture, vk: u16) -> CaptureState {
        c.on_key(vk, true, false, false)
    }
    fn release(c: &mut KeyCapture, vk: u16) -> CaptureState {
        c.on_key(vk, false, false, false)
    }

    /// 修饰键累积与释放：左右名归一到同一位，up 清除且不误伤其它位。
    #[test]
    fn modifiers_accumulate_and_clear() {
        let mut c = KeyCapture::new();
        assert_eq!(press(&mut c, vk::VK_LMENU), CaptureState::Pending);
        assert_eq!(c.mods(), ALT);
        assert_eq!(press(&mut c, vk::VK_RSHIFT), CaptureState::Pending);
        assert_eq!(c.mods(), ALT | SHIFT, "左右修饰键必须折叠到同一位");
        assert_eq!(release(&mut c, vk::VK_RSHIFT), CaptureState::Pending);
        assert_eq!(c.mods(), ALT);
        assert_eq!(release(&mut c, vk::VK_LMENU), CaptureState::Pending);
        assert_eq!(c.mods(), 0);
    }

    /// 主键 down → Ready；左右修饰键归一后应等于 A1 的 Alt+Shift+Z 默认值。
    #[test]
    fn primary_down_yields_ready() {
        let mut c = KeyCapture::new();
        press(&mut c, vk::VK_LMENU);
        press(&mut c, vk::VK_RSHIFT);
        assert_eq!(press(&mut c, vk::VK_Z), CaptureState::Ready(DEFAULT_CAPTURE));
        assert_eq!(c.primary(), Some(vk::VK_Z));
    }

    /// Esc → Cancelled；Esc 抬起不改变结果，且注入的 Esc 不算取消。
    #[test]
    fn escape_cancels() {
        let mut c = KeyCapture::new();
        press(&mut c, vk::VK_MENU);
        assert_eq!(press(&mut c, vk::VK_ESCAPE), CaptureState::Cancelled);
        assert_eq!(release(&mut c, vk::VK_ESCAPE), CaptureState::Pending);
        assert_eq!(c.mods(), ALT, "取消不得偷偷改动已采状态");
        assert_eq!(
            c.on_key(vk::VK_ESCAPE, true, false, true),
            CaptureState::Pending,
            "注入的 Esc 不得取消"
        );
    }

    /// repeat / injected 被忽略；三者都不提交后，正常物理按键仍能成功。
    #[test]
    fn repeat_and_injected_are_ignored() {
        let mut c = KeyCapture::new();
        press(&mut c, vk::VK_MENU);
        assert_eq!(
            c.on_key(vk::VK_Z, true, true, false),
            CaptureState::Pending,
            "repeat 主键不得提交"
        );
        assert_eq!(c.primary(), None);
        assert_eq!(
            c.on_key(vk::VK_Z, true, false, true),
            CaptureState::Pending,
            "注入主键不得提交"
        );
        assert_eq!(c.primary(), None);
        assert_eq!(
            c.on_key(vk::VK_CONTROL, true, true, false),
            CaptureState::Pending
        );
        assert_eq!(c.mods(), ALT, "repeat 修饰键不得改变掩码");
        // 上述三次尝试都没生效，故最终组合仍是 Alt+Z（不是 Alt+Shift+Z）。
        assert_eq!(
            press(&mut c, vk::VK_Z),
            CaptureState::Ready(HotkeySpec {
                mods: ALT,
                vk: vk::VK_Z
            })
        );
    }

    /// 显示串与 A1 逐字一致，且 `parse(display())` 可逆。
    #[test]
    fn display_matches_a1_and_roundtrips() {
        let mut c = KeyCapture::new();
        assert_eq!(c.display(), "");
        press(&mut c, vk::VK_MENU);
        press(&mut c, vk::VK_SHIFT);
        assert_eq!(c.display(), "Alt+Shift");
        assert_ne!(c.display(), DEFAULT_CAPTURE.to_string(), "未采主键前不应显示完整组合");
        press(&mut c, vk::VK_Z);
        assert_eq!(c.display(), "Alt+Shift+Z");
        assert_eq!(c.display(), DEFAULT_CAPTURE.to_string());
        assert_eq!(spec::parse(&c.display()), Ok(DEFAULT_CAPTURE));
    }

    /// 裸单键永不 Ready（会抢占普通输入）；Enter / Win 等非白名单主键同样拒绝。
    #[test]
    fn bare_and_unsupported_primaries_never_ready() {
        let mut c = KeyCapture::new();
        assert_eq!(press(&mut c, vk::VK_Z), CaptureState::Pending);
        assert_eq!(c.primary(), None);
        press(&mut c, vk::VK_MENU);
        assert_eq!(press(&mut c, vk::VK_RETURN), CaptureState::Pending);
        assert_eq!(press(&mut c, vk::VK_LWIN), CaptureState::Pending);
        assert_eq!(c.primary(), None);
        // 此时只有 Alt 被按下，白名单主键 Z 应形成 Alt+Z。
        assert_eq!(
            press(&mut c, vk::VK_Z),
            CaptureState::Ready(HotkeySpec {
                mods: ALT,
                vk: vk::VK_Z
            })
        );
    }

}
