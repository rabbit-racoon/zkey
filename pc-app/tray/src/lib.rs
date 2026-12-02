//! # tray —— 系统托盘常驻 + 右键菜单 / 双击切换
//!
//! **类型**：Windows 绑定 crate（阶段 7，`docs/phase7.md`）。
//! **职责**：把 `state-machine` 的四态（`TrayState`）呈现为系统托盘图标的 tooltip / 菜单可用项，
//! 并把用户的托盘交互（右键菜单项、双击图标）翻译成 [`TrayAction`] 交给 `pc-remote` 编排层
//! （由编排层翻译成 `state_machine::Event` 喂状态机）。
//!
//! ## 依赖方向（务必遵守，见 `docs/phase7.md` 附 2 红线 1）
//!
//! ```text
//! serial-protocol        （零依赖，协议单一事实来源）
//!       ▲
//!       │
//! state-machine          ← 纯逻辑（TrayState / Event，阶段 4 已绿）
//!       ▲
//!       │
//!     tray               ← 本 crate（+ tray-icon）
//!       ▲
//!       │
//!   pc-remote（阶段 7）
//! ```
//!
//! 本 crate **只依赖 `state-machine` + `tray-icon` + `windows`**（`windows` 仅用于非阻塞消息泵），
//! 绝不依赖 `serial-com` / `input-hook` / `hid-translator`（plan §5.1）。反过来，它也**不认识串口与
//! 输入钩子**——只吐 [`TrayAction`] 纯数据。
//!
//! ## 模块边界（阶段 7 红线）
//!
//! - `lib.rs` —— **纯逻辑**：`TrayAction` / 菜单 id 常量 / 错误类型 / 状态→文案与菜单可用项
//!   的纯函数（7.2）。**不得出现 `tray-icon` 与 `windows` 的类型**（只认字符串 id 与 `TrayState`）。
//! - `win.rs` —— **Windows 绑定**：真实托盘图标、右键菜单、非阻塞事件泵（7.3）。仅在 Windows 编译。
//!
//! ## 图标资源（阶段 8.5：编译期内嵌，单文件可分发）
//!
//! [`TRAY_ICON_RGBA`] 由 `include_bytes!` 在**编译期**嵌入 `tray/assets/tray.rgba`
//! （32×32 straight RGBA = 4096 B），运行时不读任何文件、不依赖 `CARGO_MANIFEST_DIR`
//! 开发态绝对路径。`win.rs::load_icon()` 用 `Icon::from_rgba` 构造图标。
//!
//! 源图仍是 `tray/assets/tray.ico`（含 16/24/32/…/256 多尺寸），其中 32×32 帧是 PNG；
//! 换图后须重跑 `tray/tools/make_tray_rgba.py` 重新生成 `tray.rgba` **并入库**，
//! 再跑 `cargo test -p tray`（内嵌字节不变量会挡住漏更新/坏字节）。
//! ⚠️ `tray-icon 0.26.1` 的 `from_rgba` 期望 RGBA（不是 BGRA），其内部会转 BGRA + 反相 alpha
//! 生成 AND mask；通道顺序搞反会显示成色偏图标，**不要升 tray-icon 版本**（升版需回归 7.3）。

/// 从 `state-machine` 透传的托盘状态（单一事实来源；本 crate 不再自定义一套状态枚举，
/// 避免两处映射漂移）。
pub use state_machine::TrayState;

/// 内嵌托盘图标像素：32×32 straight RGBA，逐像素 4 字节、行优先、左上起点。
///
/// 编译期进 exe；**不得**改成运行时 `from_path`（那会让单文件分发失效）。
pub const TRAY_ICON_RGBA: &[u8] = include_bytes!("../assets/tray.rgba");

/// 内嵌图标宽度（像素）。必须与 `tray.rgba` 的生成尺寸一致。
pub const TRAY_ICON_W: u32 = 32;

/// 内嵌图标高度（像素）。必须与 `tray.rgba` 的生成尺寸一致。
pub const TRAY_ICON_H: u32 = 32;

/// 纯函数：校验内嵌 RGBA 能否交给 `Icon::from_rgba`（跨平台可测，不碰 Win32）。
///
/// 挡住三类「测试假绿 / 真机没图标」：长度与 W×H×4 不符、尺寸为 0、全零或全透明字节。
pub fn validate_icon_rgba(bytes: &[u8], width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::IconLoad("图标尺寸为 0".to_string()));
    }
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if bytes.len() != expected {
        return Err(Error::IconLoad(format!(
            "RGBA 长度 {} B，期望 {width}x{height}x4 = {expected} B",
            bytes.len()
        )));
    }
    if bytes.iter().all(|b| *b == 0) {
        return Err(Error::IconLoad("RGBA 全零（图标资源被清空）".to_string()));
    }
    // `len == W*H*4` 已保证是 4 的倍数，step_by(4) 精确落在每个像素的 alpha 上。
    if !bytes.iter().skip(3).step_by(4).any(|a| *a != 0) {
        return Err(Error::IconLoad("RGBA 全透明（图标不可见）".to_string()));
    }
    Ok(())
}

/// 菜单项 id：接管手机。
///
/// **跨文件契约单一事实来源**：`win.rs` 建菜单必须用这些常量，禁止散写字面量
/// （否则 7.2 单测与 7.3 行为会悄悄分叉）。
pub const MENU_ID_CAPTURE: &str = "capture";
/// 菜单项 id：释放控制。
pub const MENU_ID_RELEASE: &str = "release";
/// 菜单项 id：状态展示（只读，禁用项）。
pub const MENU_ID_STATUS: &str = "status";
/// 菜单项 id：退出。
pub const MENU_ID_QUIT: &str = "quit";
/// 8.3：菜单项 id：开机自启（可勾选项，点击 = 切换）。
pub const MENU_ID_AUTOSTART: &str = "autostart";
/// hotkey-config A4：「热键设置 → 接管设备热键」菜单项 id。
pub const MENU_ID_SET_CAPTURE_HOTKEY: &str = "set_capture_hotkey";
/// hotkey-config A4：「热键设置 → 释放设备热键」菜单项 id。
pub const MENU_ID_SET_RELEASE_HOTKEY: &str = "set_release_hotkey";

// ---- 阶段 8：鼠标速度（托盘「鼠标速度」子菜单，5 档单选）----

/// 鼠标速度单位：**千分之一**（`1000` = 1.0x）。
///
/// ⚠️ 与 `input_hook::DEFAULT_MOVE_SCALE_PERMILLE` **取值必须一致**，但 `tray` 红线禁止依赖
/// `input-hook`，故在此各自定义（有单测锁死两者相等，见 `tests::default_speed_is_one_x`）。
pub const DEFAULT_SPEED_PERMILLE: u32 = 1000;

/// 速度菜单项 id 前缀（完整 id = 前缀 + 千分之一数值）。
pub const MENU_ID_SPEED_PREFIX: &str = "speed_";

/// 速度档位：**单一事实来源**（千分之一 → 菜单文案）。改档位只动这一处。
pub const SPEED_PRESETS: [(u32, &str); 5] = [
    (500, "0.5x（慢）"),
    (750, "0.75x"),
    (1000, "1.0x（标准）"),
    (1500, "1.5x"),
    (2000, "2.0x（快）"),
];

/// 档位千分数 → 菜单 id。
pub fn speed_menu_id(permille: u32) -> String {
    format!("{MENU_ID_SPEED_PREFIX}{permille}")
}

/// 菜单 id → 档位千分数；非速度项（含 `null` 数值）返回 `None`。
pub fn speed_id_to_permille(id: &str) -> Option<u32> {
    id.strip_prefix(MENU_ID_SPEED_PREFIX)?.parse::<u32>().ok()
}

/// 托盘交互动作（**纯数据**）。由 `pc-remote` 翻译成 `state_machine::Event` 喂状态机，
/// 本 crate 不直接持有 `Machine`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayAction {
    /// 菜单「接管手机」/ 双击（空闲态）。
    Capture,
    /// 菜单「释放控制」/ 双击（捕获态）。
    Release,
    /// 双击图标：由编排层按当前状态折叠成 Capture 或 Release。
    Toggle,
    /// 菜单「退出」。
    Quit,
    /// 阶段 8：菜单「鼠标速度」选档 → 设置位移缩放（**千分之一**，`1000` = 1.0x）。
    ///
    /// 与捕获状态无关（任何时候都能调），由编排层直接写共享原子量，**不进状态机**。
    SetMoveScale(u32),
    /// 8.3：菜单「开机自启」勾选切换 → 由编排层写 HKCU Run 并回写配置。
    /// 托盘只报「用户点了一下」，**不携带目标布尔值**：注册表才是当前状态的事实来源
    /// （用户可能用其它工具删了 Run 值），编排层读完再取反，避免菜单与系统状态漂移。
    ToggleAutostart,
    /// hotkey-config A4：菜单「热键设置 → 接管设备热键」被点选。
    /// 纯报「用户要改这个键」，采键弹窗 / 冲突检测 / 落盘全由 `pc-remote` 负责（A5–A7）。
    /// **不进状态机**：主循环用 `continue` 消费，见 `runtime.rs` 的同名兜底分支。
    ConfigureCaptureHotkey,
    /// hotkey-config A4：菜单「热键设置 → 释放设备热键」被点选（语义同上）。
    ConfigureReleaseHotkey,
}

/// 本 crate 的统一错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 7.1 骨架期：功能尚未实装（7.3 落地后仅保留给未实现分支）。
    NotImplemented,
    /// 图标数据无效或加载失败（内嵌 RGBA 校验不通过 / `tray-icon` 报错）。
    IconLoad(String),
    /// Windows / tray-icon 调用失败。
    Tray(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NotImplemented => write!(f, "tray: not implemented"),
            Error::IconLoad(s) => write!(f, "tray icon load failed: {s}"),
            Error::Tray(s) => write!(f, "tray error: {s}"),
        }
    }
}

// 阶段 7.6 补：`pc-remote` 的 `main() -> Result<(), Box<dyn Error>>` 需要 `?` 直接冒泡。
impl std::error::Error for Error {}

// ---- 纯逻辑（7.2）：与 OS 无关，只认字符串 id 与 TrayState ----
// ⚠️ 红线：本段不得出现 tray-icon / windows 的任何类型，真实菜单对象只在 win.rs。

/// 纯函数：菜单项 id → 托盘动作；未知 id（含只读的 `status` 项）返回 `None`。
pub fn menu_id_to_action(id: &str) -> Option<TrayAction> {
    match id {
        MENU_ID_CAPTURE => Some(TrayAction::Capture),
        MENU_ID_RELEASE => Some(TrayAction::Release),
        MENU_ID_QUIT => Some(TrayAction::Quit),
        // 8.3：开机自启勾选切换。
        MENU_ID_AUTOSTART => Some(TrayAction::ToggleAutostart),
        // hotkey-config A4：设置子菜单两项。
        MENU_ID_SET_CAPTURE_HOTKEY => Some(TrayAction::ConfigureCaptureHotkey),
        MENU_ID_SET_RELEASE_HOTKEY => Some(TrayAction::ConfigureReleaseHotkey),
        // 阶段 8：速度档位（id 形如 `speed_1000`）。
        _ => speed_id_to_permille(id).map(TrayAction::SetMoveScale),
    }
}

/// 默认热键**显示串**（hotkey-config A3/D2）。
///
/// tray 不依赖 `hotkey` crate（phase7 红线），只存格式化后的 `&str`；
/// `pc-remote` 的 bin 测试断言这两个常量与 `hotkey::spec::DEFAULT_*` 的 Display 相等，
/// 防止两处文案漂移。真机通过 `Tray::set_hotkey_labels` 覆盖为用户配置值。
pub const DEFAULT_CAPTURE_LABEL: &str = "Alt+Shift+Z";
pub const DEFAULT_RELEASE_LABEL: &str = "Alt+Shift+Q";

/// hotkey-config A4：「热键设置」子菜单两项的文案（纯逻辑，跨平台可测）。
///
/// `label` 是格式化好的热键串（如 `Alt+Shift+Z`），由编排层传入；tray 只做拼接，
/// 不认识 `HotkeySpec`（红线：不依赖 `hotkey` crate）。建菜单与改键刷新共用本函数，
/// 保证两处格式一致。
pub fn capture_hotkey_menu_label(label: &str) -> String {
    format!("接管设备热键 ({label})")
}

/// hotkey-config A4：释放项文案（格式同上）。
pub fn release_hotkey_menu_label(label: &str) -> String {
    format!("释放设备热键 ({label})")
}

/// 纯函数：状态 → 托盘 tooltip 文案（用户第一眼看到的状态）的**历史包装**。
///
/// 保留 `&'static str` 旧 API 给 7.x harness / 旧用例；生产路径用 [`state_tooltip_with`]
/// 注入真实热键标签，避免文案与配置漂移。
pub fn state_tooltip(s: TrayState) -> &'static str {
    match s {
        TrayState::Disconnected => "ZKey：未连接设备",
        TrayState::ConnectedIdle => "ZKey：已连接 · 空闲（Ctrl+Alt+Shift+K 接管）",
        TrayState::Capturing => "ZKey：已接管手机（Ctrl+Alt+Shift+Q 释放）",
        TrayState::Released => "ZKey：已释放 · BLE 保持（再按 K 重新接管）",
    }
}

/// 可配置 tooltip（hotkey-config A3）：`cap` / `rel` 是格式化好的热键串（如 `Alt+Shift+Z`）。
///
/// 纯函数、返回 `String`（标签来自调用方，无 `hotkey` 依赖），托盘每次 `set_state` 用它刷新。
#[inline]
pub fn state_tooltip_with(s: TrayState, cap: &str, rel: &str) -> String {
    match s {
        TrayState::Disconnected => "ZKey：未连接设备".to_string(),
        TrayState::ConnectedIdle => {
            format!("ZKey：已连接 · 空闲（{cap} 接管）")
        }
        TrayState::Capturing => format!("ZKey：已接管手机（{rel} 释放）"),
        TrayState::Released => {
            format!("ZKey：已释放 · BLE 保持（再按 {cap} 重新接管）")
        }
    }
}

/// 纯函数：状态 → 菜单里「状态」只读项的文案（比 tooltip 短，用于禁用项展示）。
pub fn status_label(s: TrayState) -> &'static str {
    match s {
        TrayState::Disconnected => "状态：未连接设备",
        TrayState::ConnectedIdle => "状态：已连接 · 空闲",
        TrayState::Capturing => "状态：已接管手机",
        TrayState::Released => "状态：已释放 · BLE 保持",
    }
}

/// 纯函数：状态 → `(「接管手机」是否可点, 「释放控制」是否可点)`。
///
/// 规则：仅 `ConnectedIdle` / `Released` 可接管；仅 `Capturing` 可释放；`Disconnected` 两者皆灰。
pub fn menu_enabled(s: TrayState) -> (bool, bool) {
    match s {
        TrayState::Disconnected => (false, false),
        TrayState::ConnectedIdle => (true, false),
        TrayState::Capturing => (false, true),
        TrayState::Released => (true, false),
    }
}

/// 纯函数：双击图标 → 应发的动作（按当前状态折叠）。
///
/// `Disconnected` 返回 `None`（未连接时双击无意义，避免误触发）。
pub fn double_click_action(s: TrayState) -> Option<TrayAction> {
    match s {
        TrayState::ConnectedIdle | TrayState::Released => Some(TrayAction::Capture),
        TrayState::Capturing => Some(TrayAction::Release),
        TrayState::Disconnected => None,
    }
}

/// Windows 绑定层：真实托盘图标 + 菜单 + 非阻塞事件泵（7.1 骨架，7.3 实装）。
///
/// 仅 Windows 编译——非 Windows 下 `cargo test` 仍可跑 `lib.rs` 的纯逻辑（跨平台 CI 友好）。
#[cfg(windows)]
pub mod win;

/// 真实托盘（仅 Windows）：必须在**有事件循环的线程**创建并每轮 `pump_once()`。
#[cfg(windows)]
pub use win::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    /// 契约测试：核心类型必须可 Debug + PartialEq（编排层与 FakeHost 断言依赖）。
    #[test]
    fn core_types_are_debug_and_partial_eq() {
        assert_eq!(TrayAction::Capture, TrayAction::Capture);
        assert_ne!(TrayAction::Capture, TrayAction::Release);
        assert_ne!(TrayAction::Toggle, TrayAction::Quit);
        // Debug 可用（日志/断言输出）
        assert_eq!(format!("{:?}", TrayAction::Toggle), "Toggle");

        let e = Error::Tray("boom".to_string());
        assert_eq!(e, Error::Tray("boom".to_string()));
        assert_ne!(e, Error::NotImplemented);
        let _ = format!("{:?}", Error::IconLoad("x".to_string()));
    }

    // ---- 8.5：内嵌图标不变量（替代旧的「开发态 ICON_PATH 存在」测试）----
    //
    // 旧测试只证明源码树里有 tray.ico，与「分发后的 exe 有没有图标」毫无关系：
    // 用户机器上没有 CARGO_MANIFEST_DIR，测试照样绿。现在改为锁死编译进 exe 的字节。

    /// 内嵌 RGBA 的尺寸与长度必须自洽（`Icon::from_rgba` 的硬约束）。
    #[test]
    fn embedded_icon_dimensions_and_length() {
        assert_eq!(TRAY_ICON_W, 32);
        assert_eq!(TRAY_ICON_H, 32);
        assert_eq!(
            TRAY_ICON_RGBA.len(),
            (TRAY_ICON_W as usize) * (TRAY_ICON_H as usize) * 4,
            "tray.rgba 长度与 W/H 不符，重跑 tray/tools/make_tray_rgba.py"
        );
        assert_eq!(TRAY_ICON_RGBA.len(), 4096);
    }

    /// 内嵌图标是真实像素，不是空文件/全零/全透明：
    /// 边角透明属正常（圆形图标），故判据作用于**全文件**而非首字节。
    #[test]
    fn embedded_icon_contains_real_pixels() {
        assert!(TRAY_ICON_RGBA.iter().any(|b| *b != 0), "图标字节全零");
        let pixels: Vec<[u8; 4]> = (0..TRAY_ICON_RGBA.len())
            .step_by(4)
            .map(|i| {
                [
                    TRAY_ICON_RGBA[i],
                    TRAY_ICON_RGBA[i + 1],
                    TRAY_ICON_RGBA[i + 2],
                    TRAY_ICON_RGBA[i + 3],
                ]
            })
            .collect();
        assert_eq!(pixels.len(), 1024);
        let visible = pixels
            .iter()
            .filter(|px| px[3] > 0 && (px[0] != 0 || px[1] != 0 || px[2] != 0))
            .count();
        assert!(visible > 200, "可见像素太少（{visible}），图标疑似损坏");
        assert!(
            pixels.iter().any(|px| px[3] == 255),
            "应至少有一个完全不透明像素"
        );
        assert!(
            pixels.iter().any(|px| px[3] == 0),
            "应存在透明边缘（PNG straight alpha 未被压平）"
        );
    }

    /// 校验函数放行真实内嵌数据。
    #[test]
    fn validate_icon_rgba_accepts_embedded() {
        assert_eq!(
            validate_icon_rgba(TRAY_ICON_RGBA, TRAY_ICON_W, TRAY_ICON_H),
            Ok(())
        );
    }

    /// 校验函数必须挡住四类坏输入，避免「测试假绿、真机没图标」。
    #[test]
    fn validate_icon_rgba_rejects_broken_data() {
        let ok = TRAY_ICON_RGBA.to_vec();
        assert!(validate_icon_rgba(&ok[..ok.len() - 4], TRAY_ICON_W, TRAY_ICON_H).is_err());
        assert!(validate_icon_rgba(&ok, 0, TRAY_ICON_H).is_err());
        assert!(validate_icon_rgba(&ok, 16, 16).is_err());
        assert!(validate_icon_rgba(&vec![0u8; ok.len()], TRAY_ICON_W, TRAY_ICON_H).is_err());

        let mut transparent = ok.clone();
        for a in transparent.iter_mut().skip(3).step_by(4) {
            *a = 0;
        }
        assert!(validate_icon_rgba(&transparent, TRAY_ICON_W, TRAY_ICON_H).is_err());
    }

    /// 不变量测试：`TrayState` 从 `state-machine` 透传可达（本 crate 不自定义状态枚举）。
    #[test]
    fn tray_state_is_reexported() {
        assert_ne!(TrayState::Capturing, TrayState::Released);
        let _ = format!("{:?}", TrayState::Disconnected);
    }

    // ---- 7.2 纯逻辑 ----

    /// 菜单 id → 动作：三个可点项各自映射正确。
    #[test]
    fn menu_id_to_action_maps_known_ids() {
        assert_eq!(menu_id_to_action(MENU_ID_CAPTURE), Some(TrayAction::Capture));
        assert_eq!(menu_id_to_action(MENU_ID_RELEASE), Some(TrayAction::Release));
        assert_eq!(menu_id_to_action(MENU_ID_QUIT), Some(TrayAction::Quit));
        assert_eq!(
            menu_id_to_action(MENU_ID_AUTOSTART),
            Some(TrayAction::ToggleAutostart)
        );
        // A4：设置子菜单两项。
        assert_eq!(
            menu_id_to_action(MENU_ID_SET_CAPTURE_HOTKEY),
            Some(TrayAction::ConfigureCaptureHotkey)
        );
        assert_eq!(
            menu_id_to_action(MENU_ID_SET_RELEASE_HOTKEY),
            Some(TrayAction::ConfigureReleaseHotkey)
        );
    }

    /// 菜单 id → 动作：只读的 status 项与任何未知 id 都必须返回 `None`（不可点、不误触发）。
    #[test]
    fn menu_id_to_action_rejects_status_and_unknown() {
        assert_eq!(menu_id_to_action(MENU_ID_STATUS), None);
        assert_eq!(menu_id_to_action(""), None);
        assert_eq!(menu_id_to_action("bogus"), None);
        assert_eq!(menu_id_to_action("CAPTURE"), None, "id 匹配大小写敏感");
    }

    /// 常量一致性：`MENU_ID_*` 与映射函数互为单一事实来源（防手改字面量导致 7.2/7.3 分叉）。
    #[test]
    fn menu_id_constants_match_mapping() {
        for (id, expect) in [
            (MENU_ID_CAPTURE, TrayAction::Capture),
            (MENU_ID_RELEASE, TrayAction::Release),
            (MENU_ID_QUIT, TrayAction::Quit),
            (MENU_ID_AUTOSTART, TrayAction::ToggleAutostart),
            (MENU_ID_SET_CAPTURE_HOTKEY, TrayAction::ConfigureCaptureHotkey),
            (MENU_ID_SET_RELEASE_HOTKEY, TrayAction::ConfigureReleaseHotkey),
        ] {
            assert_eq!(menu_id_to_action(id), Some(expect), "id = {id}");
        }
        // 七个 id 互不重复（含 A4 新增两项，防复制粘贴漏改 id）
        let ids = [
            MENU_ID_CAPTURE,
            MENU_ID_RELEASE,
            MENU_ID_STATUS,
            MENU_ID_QUIT,
            MENU_ID_AUTOSTART,
            MENU_ID_SET_CAPTURE_HOTKEY,
            MENU_ID_SET_RELEASE_HOTKEY,
        ];
        for (i, a) in ids.iter().enumerate() {
            for b in ids.iter().skip(i + 1) {
                assert_ne!(a, b, "菜单 id 重复：{a}");
            }
        }
    }

    /// A4：两个配置动作是独立身份，不与既有动作撞车（主循环靠身份分流）。
    #[test]
    fn configure_hotkey_actions_are_distinct() {
        let cap = TrayAction::ConfigureCaptureHotkey;
        let rel = TrayAction::ConfigureReleaseHotkey;
        assert_ne!(cap, rel);
        assert_ne!(cap, TrayAction::Capture, "配置动作不得等同执行动作");
        assert_ne!(rel, TrayAction::Release, "配置动作不得等同执行动作");
        assert_ne!(cap, TrayAction::ToggleAutostart);
        assert_eq!(format!("{cap:?}"), "ConfigureCaptureHotkey");
        assert_eq!(format!("{rel:?}"), "ConfigureReleaseHotkey");
    }

    /// A4：设置项文案必须带上当前热键串，且两项互不串台。
    #[test]
    fn settings_menu_labels_show_current_hotkeys() {
        assert_eq!(
            capture_hotkey_menu_label("Alt+Shift+Z"),
            "接管设备热键 (Alt+Shift+Z)"
        );
        assert_eq!(
            release_hotkey_menu_label("Alt+Shift+Q"),
            "释放设备热键 (Alt+Shift+Q)"
        );
        // 改键后文案随标签变化（A7 会调 set_hotkey_labels 刷新菜单）。
        let custom = capture_hotkey_menu_label("Ctrl+Alt+Shift+K");
        assert!(custom.contains("Ctrl+Alt+Shift+K"), "{custom}");
        assert!(!custom.contains("Alt+Shift+Z"), "旧键串残留：{custom}");
        assert_ne!(
            capture_hotkey_menu_label("X"),
            release_hotkey_menu_label("X"),
            "两项前缀不得相同"
        );
    }

    /// tooltip：四态均有非空文案且含各自关键字（用户第一眼能分辨）。
    #[test]
    fn state_tooltip_covers_all_states() {
        let cases = [
            (TrayState::Disconnected, "未连接"),
            (TrayState::ConnectedIdle, "空闲"),
            (TrayState::Capturing, "接管"),
            (TrayState::Released, "释放"),
        ];
        for (s, kw) in cases {
            let tip = state_tooltip(s);
            assert!(!tip.is_empty(), "tooltip 为空：{s:?}");
            assert!(tip.contains(kw), "tooltip 缺关键字 {kw}：{tip}");
            assert!(tip.starts_with("ZKey"), "tooltip 缺设备名：{tip}");
        }
    }

    /// 释放态 tooltip 必须表达「BLE 保持 / 再按 K」——对应 plan §2 两条验收的 UI 承诺。
    #[test]
    fn released_tooltip_advertises_re_capture() {
        let tip = state_tooltip(TrayState::Released);
        assert!(tip.contains("BLE"), "应声明 BLE 保持：{tip}");
        assert!(tip.contains("再按 K"), "应声明再按 K 可重新接管：{tip}");
    }

    /// A3：可配置 tooltip 随标签变化，默认标签与新热键一致。
    #[test]
    fn state_tooltip_with_uses_custom_labels() {
        let idle = state_tooltip_with(TrayState::ConnectedIdle, "Alt+Shift+Z", "Alt+Shift+Q");
        assert!(idle.contains("Alt+Shift+Z"), "{idle}");
        assert!(idle.contains("接管"), "{idle}");
        let cap = state_tooltip_with(TrayState::Capturing, "Alt+Shift+Z", "Alt+Shift+Q");
        assert!(cap.contains("Alt+Shift+Q"), "{cap}");
        assert!(cap.contains("释放"), "{cap}");
        let rel = state_tooltip_with(TrayState::Released, "Ctrl+K", "Ctrl+Q");
        assert!(rel.contains("Ctrl+K"), "释放态提示用接管键：{rel}");
        // 默认值必须是新热键（跨 crate 对齐由 pc-remote bin 测试断言）。
        assert_eq!(DEFAULT_CAPTURE_LABEL, "Alt+Shift+Z");
        assert_eq!(DEFAULT_RELEASE_LABEL, "Alt+Shift+Q");
        assert_eq!(
            state_tooltip_with(TrayState::Disconnected, "x", "y"),
            state_tooltip(TrayState::Disconnected)
        );
    }

    /// 菜单「状态」只读项：四态文案互不相同且非空（7.3 用它刷新禁用项文字）。
    #[test]
    fn status_label_is_distinct_per_state() {
        let all = [
            TrayState::Disconnected,
            TrayState::ConnectedIdle,
            TrayState::Capturing,
            TrayState::Released,
        ];
        let mut seen: Vec<&str> = Vec::new();
        for s in all {
            let label = status_label(s);
            assert!(!label.is_empty());
            assert!(label.starts_with("状态："), "缺前缀：{label}");
            assert!(!seen.contains(&label), "文案重复：{label}");
            seen.push(label);
        }
    }

    /// 菜单可用项矩阵：四态逐格覆盖（Disconnected 全灰 / Idle 与 Released 可接管 / Capturing 可释放）。
    #[test]
    fn menu_enabled_matrix() {
        assert_eq!(menu_enabled(TrayState::Disconnected), (false, false));
        assert_eq!(menu_enabled(TrayState::ConnectedIdle), (true, false));
        assert_eq!(menu_enabled(TrayState::Capturing), (false, true));
        assert_eq!(menu_enabled(TrayState::Released), (true, false));
    }

    /// 捕获态：只能「释放」，不能重复「接管」（防重复 Capture 造成状态机冗余迁移）。
    #[test]
    fn capturing_state_offers_only_release() {
        let (capture_ok, release_ok) = menu_enabled(TrayState::Capturing);
        assert!(!capture_ok, "捕获态不应再提供「接管手机」");
        assert!(release_ok, "捕获态必须提供「释放控制」");
    }

    /// 释放态：仍可再次「接管」——这是「再 K 免重配对」在 UI 上的体现。
    #[test]
    fn released_state_allows_recapture() {
        let (capture_ok, release_ok) = menu_enabled(TrayState::Released);
        assert!(capture_ok, "释放态必须能再次接管");
        assert!(!release_ok, "释放态不应再提供「释放控制」");
    }

    /// 双击：按状态折叠成 Capture / Release；未连接时无动作。
    #[test]
    fn double_click_action_folds_by_state() {
        assert_eq!(
            double_click_action(TrayState::ConnectedIdle),
            Some(TrayAction::Capture)
        );
        assert_eq!(
            double_click_action(TrayState::Released),
            Some(TrayAction::Capture)
        );
        assert_eq!(
            double_click_action(TrayState::Capturing),
            Some(TrayAction::Release)
        );
        assert_eq!(double_click_action(TrayState::Disconnected), None);
    }

    /// 一致性：双击给出的动作，必须在该状态下是「可用」的那个菜单项（两者不得打架）。
    #[test]
    fn double_click_agrees_with_menu_enabled() {
        for s in [
            TrayState::Disconnected,
            TrayState::ConnectedIdle,
            TrayState::Capturing,
            TrayState::Released,
        ] {
            let (capture_ok, release_ok) = menu_enabled(s);
            match double_click_action(s) {
                Some(TrayAction::Capture) => assert!(capture_ok, "{s:?} 双击 Capture 但菜单不可用"),
                Some(TrayAction::Release) => assert!(release_ok, "{s:?} 双击 Release 但菜单不可用"),
                Some(a) => panic!("{s:?} 双击给出了非切换动作 {a:?}"),
                None => assert!(!capture_ok && !release_ok, "{s:?} 双击 None 但菜单有可用项"),
            }
        }
    }

    // ---- 阶段 8：鼠标速度档位 ----

    /// id ⇄ 档位往返一致（菜单项 id 由 `SPEED_PRESETS` 生成，点击后能解析回同一数值）。
    #[test]
    fn speed_id_roundtrip() {
        for (p, _label) in SPEED_PRESETS {
            let id = speed_menu_id(p);
            assert_eq!(speed_id_to_permille(&id), Some(p), "id = {id}");
        }
    }

    /// 非速度 id（状态/退出/空串/纯前缀/非数值）必须返回 `None`，不得误判成速度。
    #[test]
    fn speed_id_rejects_non_speed_ids() {
        assert_eq!(speed_id_to_permille(MENU_ID_CAPTURE), None);
        assert_eq!(speed_id_to_permille(MENU_ID_QUIT), None);
        assert_eq!(speed_id_to_permille(""), None);
        assert_eq!(speed_id_to_permille("speed_"), None);
        assert_eq!(speed_id_to_permille("speed_abc"), None);
        assert_eq!(menu_id_to_action("speed_abc"), None, "非数值不得产出动作");
    }

    /// 速度 id → 动作：`SetMoveScale(档位)`。
    #[test]
    fn menu_id_to_action_maps_speed_ids() {
        for (p, _label) in SPEED_PRESETS {
            assert_eq!(
                menu_id_to_action(&speed_menu_id(p)),
                Some(TrayAction::SetMoveScale(p))
            );
        }
    }

    /// 默认 1.0x，且必须真实存在于档位表（否则菜单里没有对应的可勾选项）。
    #[test]
    fn default_speed_is_one_x_and_present() {
        assert_eq!(DEFAULT_SPEED_PERMILLE, 1000);
        assert!(
            SPEED_PRESETS
                .iter()
                .any(|(p, _)| *p == DEFAULT_SPEED_PERMILLE),
            "默认档位 {DEFAULT_SPEED_PERMILLE} 不在 SPEED_PRESETS 中"
        );
    }

    /// 档位表不变量：数值互异、文案非空、按速度升序（菜单从上到下由慢到快）。
    #[test]
    fn speed_presets_are_unique_and_ascending() {
        let mut prev: Option<u32> = None;
        for (p, label) in SPEED_PRESETS {
            assert!(!label.is_empty());
            assert!(p > 0, "速度必须为正：{p}");
            if let Some(q) = prev {
                assert!(p > q, "档位未按升序：{q} 之后是 {p}");
            }
            prev = Some(p);
        }
    }
}
