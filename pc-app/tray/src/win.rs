//! Windows 绑定层（阶段 7.3）：托盘图标 + 右键菜单 + 非阻塞事件泵。
//!
//! 本文件是 `tray` crate **唯一**允许出现 `tray-icon` / `windows` 类型的地方（红线见
//! `docs/phase7.md` 附 2）。行为规格全部来自 `lib.rs` 的纯逻辑函数（7.2），本文件只做
//! 「把纯逻辑映射到真实 Win32 对象」。
//!
//! ## 两条平台硬约束（踩了就是「菜单点不动 / 图标不响应」）
//!
//! 1. **事件循环必须同线程**：`tray-icon` 要求创建 `TrayIcon` 的线程有 Win32 事件循环。
//!    因此 [`Tray`] 必须在 `pc-remote` **主线程**创建，且主循环每轮调 [`Tray::pump_once`]。
//! 2. **`pump_once` 必须非阻塞**：用 `PeekMessageW(PM_REMOVE)`，无消息立即返回。一旦阻塞，
//!    串口读与 channel 轮询全部停摆（plan §7 风险）。
//!
//! 另：muda 的菜单对象是**线程绑定**的（内部含 `Rc` 与平台句柄），`Tray` 必须在**同一个线程**
//! 创建并 Drop——这与「主线程持有」的约定天然一致。
//!
//! 8.5 起图标来自 `lib.rs` 的编译期内嵌 RGBA（[`crate::TRAY_ICON_RGBA`]），无任何运行时文件
//! IO；`load_icon()` 是 `tray-icon` / `windows` 在本文件里唯一与图标资源相关的入口。

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};

use crate::{
    capture_hotkey_menu_label, double_click_action, menu_enabled, menu_id_to_action,
    release_hotkey_menu_label, speed_menu_id, status_label, state_tooltip_with, validate_icon_rgba,
    Error, TrayAction, TrayState, DEFAULT_CAPTURE_LABEL, DEFAULT_RELEASE_LABEL,
    DEFAULT_SPEED_PERMILLE, MENU_ID_AUTOSTART, MENU_ID_CAPTURE, MENU_ID_QUIT, MENU_ID_RELEASE,
    MENU_ID_SET_CAPTURE_HOTKEY, MENU_ID_SET_RELEASE_HOTKEY, MENU_ID_STATUS, SPEED_PRESETS,
    TRAY_ICON_H, TRAY_ICON_RGBA, TRAY_ICON_W,
};

/// 加载托盘图标（8.5：**编译期内嵌 RGBA**，`tray-icon 0.26.1` 的 `Icon::from_rgba`）。
///
/// 不再用 `Icon::from_path`——那需要运行时磁盘文件，且旧实现的 `ICON_PATH` 是
/// `CARGO_MANIFEST_DIR` 开发态绝对路径，用户机器上不存在，托盘创建直接失败。
/// 先跑一次纯逻辑校验（长度 / 尺寸 / 内容），再把字节交给 `tray-icon`；
/// 后者在 Windows 侧内部转 BGRA + 反相 alpha 生成 AND mask。
pub fn load_icon() -> Result<Icon, Error> {
    validate_icon_rgba(TRAY_ICON_RGBA, TRAY_ICON_W, TRAY_ICON_H)?;
    Icon::from_rgba(TRAY_ICON_RGBA.to_vec(), TRAY_ICON_W, TRAY_ICON_H)
        .map_err(|e| Error::IconLoad(e.to_string()))
}

/// 系统托盘：图标 + 右键菜单 + 非阻塞泵。
///
/// ⚠️ 必须在**有事件循环的线程**创建（`pc-remote` 主线程），且每轮主循环调用
/// [`pump_once`](Tray::pump_once) + [`poll_actions`](Tray::poll_actions)。
pub struct Tray {
    icon: TrayIcon,
    /// 菜单必须长命：`Menu` 被 Drop 后 `TrayIcon` 里的菜单会失效。
    _menu: Menu,
    capture: MenuItem,
    release: MenuItem,
    status: MenuItem,
    /// 阶段 8：鼠标速度子菜单（需长命，否则子菜单项失效）。
    _speed_sub: Submenu,
    /// 阶段 8：速度档位项（千分之一 → 可勾选项），切换时刷新勾选。
    speeds: Vec<(u32, CheckMenuItem)>,
    /// 8.3：开机自启勾选项（由编排层按 HKCU Run 实际值刷新）。
    autostart: CheckMenuItem,
    /// hotkey-config A4：「热键设置」子菜单（需长命，否则子菜单项失效）。
    _settings_sub: Submenu,
    /// hotkey-config A4：子菜单里两项（改键后要即时刷新文案）。
    set_capture: MenuItem,
    set_release: MenuItem,
    state: TrayState,
    /// hotkey-config A3：当前热键显示串（由编排层在配置加载/改键后写入）。
    cap_label: String,
    rel_label: String,
}

impl Tray {
    /// 建托盘：加载图标 + 建右键菜单（id 一律取 `MENU_ID_*` 常量）+ 初始为 `Disconnected`。
    pub fn new() -> Result<Self, Error> {
        let icon = load_icon()?;
        let menu = Menu::new();
        let (capture_ok, release_ok) = menu_enabled(TrayState::Disconnected);

        let capture = MenuItem::with_id(MENU_ID_CAPTURE, "接管手机", capture_ok, None);
        let release = MenuItem::with_id(MENU_ID_RELEASE, "释放控制", release_ok, None);
        let status = MenuItem::with_id(
            MENU_ID_STATUS,
            status_label(TrayState::Disconnected),
            false,
            None,
        );
        let quit = MenuItem::with_id(MENU_ID_QUIT, "退出", true, None);

        // 阶段 8：鼠标速度子菜单（5 档单选；勾选态 = 当前速度）。
        let speed_sub = Submenu::new("鼠标速度", true);
        let mut speeds: Vec<(u32, CheckMenuItem)> = Vec::with_capacity(SPEED_PRESETS.len());
        for (permille, label) in SPEED_PRESETS {
            let item = CheckMenuItem::with_id(
                speed_menu_id(permille),
                label,
                true,
                permille == DEFAULT_SPEED_PERMILLE,
                None,
            );
            speed_sub
                .append(&item)
                .map_err(|e| Error::Tray(format!("Submenu::append(speed {permille}): {e}")))?;
            speeds.push((permille, item));
        }

        // 8.3：开机自启（默认不勾；编排层启动时会按注册表实际值 set_autostart）。
        let autostart = CheckMenuItem::with_id(
            MENU_ID_AUTOSTART,
            "开机自启",
            true,
            false,
            None,
        );

        // hotkey-config A4：「热键设置」子菜单，两项文案带当前热键串。
        // 文案格式取自 lib.rs 纯函数，与改键后的 set_hotkey_labels 刷新共用同一处定义。
        let settings_sub = Submenu::new("热键设置", true);
        let set_capture = MenuItem::with_id(
            MENU_ID_SET_CAPTURE_HOTKEY,
            capture_hotkey_menu_label(DEFAULT_CAPTURE_LABEL),
            true,
            None,
        );
        let set_release = MenuItem::with_id(
            MENU_ID_SET_RELEASE_HOTKEY,
            release_hotkey_menu_label(DEFAULT_RELEASE_LABEL),
            true,
            None,
        );
        settings_sub
            .append(&set_capture)
            .and_then(|()| settings_sub.append(&set_release))
            .map_err(|e| Error::Tray(format!("Submenu::append(settings): {e}")))?;

        menu.append(&capture)
            .and_then(|()| menu.append(&release))
            .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
            .and_then(|()| menu.append(&status))
            .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
            .and_then(|()| menu.append(&speed_sub))
            .and_then(|()| menu.append(&autostart))
            .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
            .and_then(|()| menu.append(&settings_sub))
            .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
            .and_then(|()| menu.append(&quit))
            .map_err(|e| Error::Tray(format!("Menu::append: {e}")))?;

        // Menu 是 Clone（共享底层句柄）：一份交给 TrayIcon，一份由本结构持有到 Drop。
        let tray_icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_menu(Box::new(menu.clone()))
            .with_tooltip(state_tooltip_with(
                TrayState::Disconnected,
                DEFAULT_CAPTURE_LABEL,
                DEFAULT_RELEASE_LABEL,
            ))
            .build()
            .map_err(|e| Error::Tray(format!("TrayIconBuilder::build: {e}")))?;

        Ok(Tray {
            icon: tray_icon,
            _menu: menu,
            capture,
            release,
            status,
            _speed_sub: speed_sub,
            speeds,
            autostart,
            _settings_sub: settings_sub,
            set_capture,
            set_release,
            state: TrayState::Disconnected,
            cap_label: DEFAULT_CAPTURE_LABEL.to_string(),
            rel_label: DEFAULT_RELEASE_LABEL.to_string(),
        })
    }

    /// 当前展示的状态（双击折叠动作依赖它）。
    pub fn state(&self) -> TrayState {
        self.state
    }

    /// 非阻塞消息泵：`PeekMessageW(PM_REMOVE)` 排空当前线程所有消息后立即返回。
    ///
    /// 每轮主循环调一次即可满足 `tray-icon` 对事件循环的要求，且不会阻塞串口/channel 轮询。
    pub fn pump_once(&mut self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// 排空托盘 / 菜单事件，经纯逻辑翻译成 [`TrayAction`]（未知 id 与禁用的 status 项被丢弃）。
    pub fn poll_actions(&mut self) -> Vec<TrayAction> {
        let mut out = Vec::new();

        // 菜单项点击：id → TrayAction（menu_id_to_action 已保证未知 id 返回 None）
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if let Some(a) = menu_id_to_action(&e.id.0) {
                out.push(a);
            }
        }

        // 双击图标：按当前状态折叠（Windows 专有事件）
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if matches!(ev, TrayIconEvent::DoubleClick { .. }) {
                if let Some(a) = double_click_action(self.state) {
                    out.push(a);
                }
            }
        }

        out
    }

    /// 刷新状态：菜单可用项 + 只读状态项文案 + tooltip（含当前热键标签）。
    pub fn set_state(&mut self, s: TrayState) {
        self.state = s;
        let (capture_ok, release_ok) = menu_enabled(s);
        self.capture.set_enabled(capture_ok);
        self.release.set_enabled(release_ok);
        self.status.set_text(status_label(s));
        // tooltip 失败（如系统拒绝）不影响主流程：吞掉，与 serial-com「一次失败不打断链路」同款红线。
        let tip = state_tooltip_with(s, &self.cap_label, &self.rel_label);
        let _ = self.icon.set_tooltip(Some(tip));
    }

    /// hotkey-config A3/A4：更新当前热键显示串并**同时**刷新 tooltip 与设置菜单项文案
    /// （改键不重启，R4「四处一致」）。
    ///
    /// 三处必须一起变，否则会出现「菜单说旧键、tooltip 说新键」的自相矛盾。
    pub fn set_hotkey_labels(&mut self, cap: &str, rel: &str) {
        self.cap_label = cap.to_string();
        self.rel_label = rel.to_string();
        self.set_capture
            .set_text(capture_hotkey_menu_label(&self.cap_label));
        self.set_release
            .set_text(release_hotkey_menu_label(&self.rel_label));
        let tip = state_tooltip_with(self.state, &self.cap_label, &self.rel_label);
        let _ = self.icon.set_tooltip(Some(tip));
    }

    /// 阶段 8：刷新「鼠标速度」子菜单的勾选（**单选**语义：只有目标档位打勾）。
    pub fn set_move_scale(&mut self, permille: u32) {
        for (p, item) in &self.speeds {
            item.set_checked(*p == permille);
        }
    }

    /// 8.3：刷新「开机自启」勾选（注册表写入成功后再调，避免菜单说谎）。
    pub fn set_autostart(&mut self, on: bool) {
        self.autostart.set_checked(on);
    }

    /// 8.3：当前菜单勾选状态（诊断用；**真正的事实来源是 HKCU Run**）。
    pub fn autostart(&self) -> bool {
        self.autostart.is_checked()
    }

    /// 当前勾选的速度档位（千分之一）；菜单未建档位时回落到默认值。
    pub fn move_scale(&self) -> u32 {
        self.speeds
            .iter()
            .find(|(_, item)| item.is_checked())
            .map(|(p, _)| *p)
            .unwrap_or(DEFAULT_SPEED_PERMILLE)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // 先隐藏图标再释放菜单/图标（字段按声明顺序在之后 drop），避免异常退出留下幽灵图标。
        let _ = self.icon.set_visible(false);
    }
}

// 8.5：Windows CI 上断言「内嵌字节真能被 tray-icon 变成 HICON」。
// 纯逻辑的长度/像素不变量在 lib.rs（跨平台），这里补 OS 绑定层的最后一步。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_icon_from_embedded_rgba_returns_ok() {
        match load_icon() {
            Ok(_icon) => {}
            Err(e) => panic!("内嵌 RGBA 构造托盘图标失败：{e}"),
        }
    }
}
