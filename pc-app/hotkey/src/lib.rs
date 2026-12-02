//! hotkey —— `RegisterHotKey` 全局热键 + 热键数据模型（[`spec`]）
//! 类型：Windows 绑定（热键注册）+ 纯逻辑（热键 spec），手动测试 harness（`examples/`）。
//!
//! 阶段 6（docs/phase6.md）：本 crate 依赖纯逻辑 crate `state-machine` / `hid-translator`
//! 以及 `windows`，**不依赖 `serial-com`**。作为「未捕获态下的常规入口」注册 K/Q 热键，保证 Q
//! 在屏蔽中仍可达（plan §3.4 双保险；主手段是 input-hook 钩子内识别，见 docs/phase6.md §6.4）。
//!
//! ## 热键可配置（docs/hotkey-config.md A1）
//!
//! [`spec`] 模块是热键组合的**单一事实来源**（纯逻辑、零 Windows 依赖）：默认
//! `Alt+Shift+Z` 接管 / `Alt+Shift+Q` 释放。A2 已把 spec 接进 config.toml；A3 起
//! `win::HotkeySet::register(specs)` 按传入的 spec 注册，不再写死历史 Ctrl+Alt+Shift+K/Q。
//! [`mods_to_flags`] 把纯 mods 位映射成 Win32 `MOD_*`，注册与 A6 冲突探测共用。
//!
//! ## 冲突检测（docs/hotkey-config.md A6）
//!
//! [`probe`] 是 Windows 上唯一权威的全局热键占用查询：在**专用线程**上试注册一个探测 id，
//! `GetLastError()==1409`（`ERROR_HOTKEY_ALREADY_REGISTERED`）判为 [`Conflict::Occupied`]；
//! [`conflicts_with_each_other`] 是纯逻辑的「两组合是否相同」判定（不进 OS）。

/// 热键数据模型（纯逻辑，零 Windows 依赖）：`HotkeySpec` / 默认值 / parse / Display。
pub mod spec;

/// 进入捕获的全局热键 id（Ctrl+Alt+Shift+K）。
pub const HOTKEY_ID_CAPTURE: i32 = 1;
/// 释放的全局热键 id（Ctrl+Alt+Shift+Q）。
pub const HOTKEY_ID_RELEASE: i32 = 2;

/// A6 探测专用热键 id：与 [`HOTKEY_ID_CAPTURE`] / [`HOTKEY_ID_RELEASE`] 区分，
/// 且探测后立即注销，绝不与正式热键混淆。
pub const HOTKEY_ID_PROBE: i32 = 0x7FFF;

/// A6：`probe` 判定的冲突/不可用类别。
///
/// 只描述「 Os 是否允许注册此组合」，不含捕获/释放两项之间的重复判定——后者是纯逻辑，
/// 见 [`conflicts_with_each_other`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// 该组合已被系统或其它程序占用（`GetLastError()==1409`）。
    Occupied,
    /// 注册 API 失败但并非“已占用”（其它 Win32 错误，如无消息队列/参数非法）。
    Unavailable,
    /// spec 本身非法（主键不在白名单或无修饰键），无需进 OS 探测即可判定。
    Invalid,
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Conflict::Occupied => f.write_str("该组合已被系统或其它程序占用"),
            Conflict::Unavailable => f.write_str("无法注册该组合（系统拒绝）"),
            Conflict::Invalid => f.write_str("该组合非法（需至少一个修饰键且主键有效）"),
        }
    }
}

impl std::error::Error for Conflict {}

/// 本 crate 的统一错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Windows API（`RegisterHotKey` 等）调用失败（包装 HRESULT 文本）。
    Windows(String),
}

/// 状态机事件：从 `state-machine` 透传，避免自定义信号枚举。
pub use state_machine::Event;

/// 纯函数：热键 id → 状态机事件（未知 id 返回 `None`）。
///
/// 与 `state-machine::Event` 对齐；`run` 在消息泵里把 `WM_HOTKEY` 的 `wParam` 经此映射成 `Event` 交给回调。
pub fn id_to_event(id: i32) -> Option<Event> {
    match id {
        HOTKEY_ID_CAPTURE => Some(Event::Capture),
        HOTKEY_ID_RELEASE => Some(Event::Release),
        _ => None,
    }
}

/// Win32 `MOD_*` 标志的**原始位值**（`windows` crate 常量值，跨平台可单测，不引 windows 类型）。
///
/// 这些值来自 Win32 `winuser.h`：MOD_ALT=0x0001 / MOD_CONTROL=0x0002 / MOD_SHIFT=0x0004 /
/// MOD_WIN=0x0008 / MOD_NOREPEAT=0x4000。`RegisterHotKey` 与 A6 的冲突探测共用本映射，
/// 保证「按 spec 注册」与「按 spec 探测」用完全相同的 flags。
pub mod winmods {
    /// `MOD_ALT` 原值。
    pub const ALT: u32 = 0x0001;
    /// `MOD_CONTROL` 原值。
    pub const CONTROL: u32 = 0x0002;
    /// `MOD_SHIFT` 原值。
    pub const SHIFT: u32 = 0x0004;
    /// `MOD_NOREPEAT` 原值（防连发）。
    pub const NOREPEAT: u32 = 0x4000;
}

/// 把 [`spec::HotkeySpec`] 的归一化 mods 位映射成 Win32 `MOD_*` 原始 u32（含 `MOD_NOREPEAT`）。
///
/// 跨平台纯函数（A3 单测逐位验证）；Windows 侧包成 `HOT_KEY_MODIFIERS` 后传给 `RegisterHotKey`。
#[inline]
pub fn mods_to_flags(mods: u8) -> u32 {
    let mut flags = winmods::NOREPEAT;
    if mods & spec::CTRL != 0 {
        flags |= winmods::CONTROL;
    }
    if mods & spec::ALT != 0 {
        flags |= winmods::ALT;
    }
    if mods & spec::SHIFT != 0 {
        flags |= winmods::SHIFT;
    }
    flags
}

/// A6 纯逻辑：两组合是否互相冲突（归一化后 mods 与 vk 全等）。
///
/// 直接委托 [`spec::HotkeySpec::conflicts_with`]，独立命名便于主线程事务在进 OS 探测前
/// 先排除「接管 == 释放」的重复情形（D8）。跨平台、零 Windows 依赖，可单测真值表。
#[inline]
pub fn conflicts_with_each_other(a: &spec::HotkeySpec, b: &spec::HotkeySpec) -> bool {
    a.conflicts_with(b)
}

/// A6 Windows 绑定：探测某个组合当前是否已被占用（权威判定，仅 Windows 提供）。
///
/// # 线程亲和（红线 2）
/// `RegisterHotKey(hWnd=NULL)` 把热键绑定到**调用线程的消息队列**。因此探测在**本次调用
/// 新建的专用线程**上完成：先 `PeekMessageW` 强制创建消息队列，再用独立 id [`HOTKEY_ID_PROBE`]
/// 试注册，成功立即 `UnregisterHotKey`，线程退出时队列随之销毁。这样既不污染主线程/热键线程
/// 的队列，也不会与正式注册的两个 id 冲突。
///
/// # 判定
/// - 非法 spec（无修饰键 / 主键非白名单）→ [`Conflict::Invalid`]（纯逻辑，不进 OS）；
/// - `RegisterHotKey` 成功 → 立即注销 → `Ok(())`；
/// - `GetLastError()==1409`（`ERROR_HOTKEY_ALREADY_REGISTERED`）→ [`Conflict::Occupied`]；
/// - 其它失败 → [`Conflict::Unavailable`]。
///
/// # 盲区（红线 3）
/// 只能发现同样走 `RegisterHotKey` 的全局热键与系统保留组合；其他软件的 LL 钩子 / Raw Input /
/// 输入法热键无法探测。主线程通过 `mpsc::sync_channel` 等回执并设超时，避免探测线程卡死。
#[cfg(windows)]
pub fn probe(spec: &spec::HotkeySpec) -> Result<(), Conflict> {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::Win32::Foundation::{GetLastError, HWND};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE};

    // 纯逻辑前置校验：非法 spec 不进 OS（无修饰键会抢占普通输入；非白名单主键 Display 不可逆）。
    if !spec.has_any_modifier() || !spec::is_valid_primary(spec.vk) {
        return Err(Conflict::Invalid);
    }

    let spec = *spec;
    let (tx, rx) = mpsc::sync_channel::<Result<(), Conflict>>(1);
    std::thread::spawn(move || {
        unsafe {
            // 强制为本线程创建消息队列：RegisterHotKey(NULL) 需要一个队列来关联热键。
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);

            let flags = HOT_KEY_MODIFIERS(mods_to_flags(spec.mods));
            let result = match RegisterHotKey(
                HWND::default(),
                HOTKEY_ID_PROBE,
                flags,
                spec.vk as u32,
            ) {
                Ok(()) => {
                    // 注册成功即释放：探测只借一下组合，绝不实际占用。
                    let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_PROBE);
                    Ok(())
                }
                Err(_) => {
                    // 1409 = ERROR_HOTKEY_ALREADY_REGISTERED（windows crate 把 GetLastError
                    // 包进 Error；这里直接读 raw last-error，与 windows 版本无关）。
                    if GetLastError().0 == 1409 {
                        Err(Conflict::Occupied)
                    } else {
                        Err(Conflict::Unavailable)
                    }
                }
            };
            let _ = tx.send(result);
            // msg 队列随线程退出销毁；探测 id 已注销，无残留。
        }
    });

    // 主线程等回执：探测线程只做两次 Win32 调用，正常微秒级；3s 超时兜底防止异常卡死。
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(r) => r,
        Err(_) => Err(Conflict::Unavailable),
    }
}

/// Windows 绑定：全局热键注册 + 消息泵（仅 Windows 编译；非 Windows 不提供该类型）。
#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, DispatchMessageW, MSG, TranslateMessage,
    };

    /// `WM_HOTKEY` 消息码（windows.h 定义）。
    const WM_HOTKEY: u32 = 0x0312;

    /// 已注册的全局热键集合。Drop 时自动 `UnregisterHotKey`，避免残留占用。
    pub struct HotkeySet {
        ids: Vec<i32>,
    }

    impl HotkeySet {
        /// 按配置注册接管 / 释放两个全局热键（含 `MOD_NOREPEAT` 防连发）。
        ///
        /// `specs.0` = 接管、`specs.1` = 释放；flags 走纯函数 [`mods_to_flags`](crate::mods_to_flags)，
        /// 与 A6 冲突探测共用同一映射。注册失败返回 [`Error::Windows`]（第二个键失败时第一个已被
        /// `Drop` 前的局部状态——这里直接返回 Err 后 `self` 未建立，需显式注销已注册的第一个键）。
        pub fn register(specs: (spec::HotkeySpec, spec::HotkeySpec)) -> Result<Self, Error> {
            let (cap, rel) = specs;
            let cap_mods = HOT_KEY_MODIFIERS(mods_to_flags(cap.mods));
            let rel_mods = HOT_KEY_MODIFIERS(mods_to_flags(rel.mods));
            unsafe {
                RegisterHotKey(HWND::default(), HOTKEY_ID_CAPTURE, cap_mods, cap.vk as u32)
                    .map_err(|e| Error::Windows(format!("RegisterHotKey(capture): {e}")))?;
                if let Err(e) =
                    RegisterHotKey(HWND::default(), HOTKEY_ID_RELEASE, rel_mods, rel.vk as u32)
                {
                    // 回滚第一个键，避免只注册一半留下残留占用。
                    let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_CAPTURE);
                    return Err(Error::Windows(format!("RegisterHotKey(release): {e}")));
                }
            }
            Ok(HotkeySet {
                ids: vec![HOTKEY_ID_CAPTURE, HOTKEY_ID_RELEASE],
            })
        }

        /// 进入消息泵，收到 `WM_HOTKEY` 经 [`id_to_event`] 回调 `on_event`。
        ///
        /// 阻塞运行（消息泵）；返回 `!`（除非收到 `WM_QUIT`）。
        pub fn run<F: FnMut(Event)>(self, mut on_event: F) -> ! {
            unsafe {
                let mut msg = MSG::default();
                // GetMessageW 返回 BOOL；`.0 != 0` 表示取到消息（0 表示 WM_QUIT）。
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 != 0 {
                    if msg.message == WM_HOTKEY {
                        if let Some(ev) = id_to_event(msg.wParam.0 as i32) {
                            on_event(ev);
                        }
                    }
                    let _ = TranslateMessage(&msg as *const MSG);
                    let _ = DispatchMessageW(&msg as *const MSG);
                }
            }
            unreachable!("GetMessageW received WM_QUIT; message pump exited")
        }
    }

    impl Drop for HotkeySet {
        fn drop(&mut self) {
            unsafe {
                for id in &self.ids {
                    let _ = UnregisterHotKey(HWND::default(), *id);
                }
            }
        }
    }
}

#[cfg(windows)]
pub use win::HotkeySet;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_to_event_maps_known_ids() {
        assert_eq!(id_to_event(HOTKEY_ID_CAPTURE), Some(Event::Capture));
        assert_eq!(id_to_event(HOTKEY_ID_RELEASE), Some(Event::Release));
    }

    #[test]
    fn id_to_event_rejects_unknown() {
        assert_eq!(id_to_event(0), None);
        assert_eq!(id_to_event(99), None);
    }

    #[test]
    fn error_is_debug_and_partial_eq() {
        assert_eq!(Error::Windows("x".into()), Error::Windows("x".into()));
    }

    // ---- hotkey-config A3：mods → Win32 flags 纯映射 ----
    #[test]
    fn mods_to_flags_always_includes_norepeat() {
        assert_eq!(mods_to_flags(0), winmods::NOREPEAT);
    }

    #[test]
    fn mods_to_flags_maps_each_bit() {
        assert_eq!(
            mods_to_flags(spec::CTRL),
            winmods::CONTROL | winmods::NOREPEAT
        );
        assert_eq!(mods_to_flags(spec::ALT), winmods::ALT | winmods::NOREPEAT);
        assert_eq!(
            mods_to_flags(spec::SHIFT),
            winmods::SHIFT | winmods::NOREPEAT
        );
        assert_eq!(
            mods_to_flags(spec::CTRL | spec::ALT | spec::SHIFT),
            winmods::CONTROL | winmods::ALT | winmods::SHIFT | winmods::NOREPEAT
        );
    }

    #[test]
    fn mods_to_flags_matches_win32_header_values() {
        // 锁死常量值，防止拼错导致注册到错误的组合。
        assert_eq!((winmods::ALT, winmods::CONTROL, winmods::SHIFT), (1, 2, 4));
        assert_eq!(winmods::NOREPEAT, 0x4000);
        // 默认值 Alt+Shift+Z / Alt+Shift+Q 的映射。
        let expected = winmods::ALT | winmods::SHIFT | winmods::NOREPEAT;
        assert_eq!(mods_to_flags(spec::DEFAULT_CAPTURE.mods), expected);
        assert_eq!(mods_to_flags(spec::DEFAULT_RELEASE.mods), expected);
    }

    // ---- hotkey-config A6：冲突检测纯逻辑 ----
    #[test]
    fn conflicts_with_each_other_truth_table() {
        let z = spec::DEFAULT_CAPTURE; // Alt+Shift+Z
        let z_alt = spec::parse("shift+alt+z").unwrap(); // 乱序/大小写归一
        let q = spec::DEFAULT_RELEASE;
        let ctrl_z = spec::parse("Ctrl+Z").unwrap();

        // 相同（含归一化差异）→ 冲突。
        assert!(conflicts_with_each_other(&z, &z));
        assert!(conflicts_with_each_other(&z, &z_alt));
        assert!(conflicts_with_each_other(&z_alt, &z));
        // 换主键 / 修饰键不同 → 不冲突。
        assert!(!conflicts_with_each_other(&z, &q));
        assert!(!conflicts_with_each_other(&z, &ctrl_z));
        // 对称性。
        assert_eq!(
            conflicts_with_each_other(&z, &ctrl_z),
            conflicts_with_each_other(&ctrl_z, &z)
        );
    }

    #[test]
    fn conflict_display_is_readable_chinese() {
        assert!(Conflict::Occupied.to_string().contains("占用"));
        assert!(Conflict::Unavailable.to_string().contains("注册"));
        assert!(Conflict::Invalid.to_string().contains("修饰键"));
    }

    #[test]
    fn probe_id_distinct_from_real_hotkey_ids() {
        // 探测 id 必须与正式注册的两个 id 区分，否则注销探测键会误伤正式热键。
        assert_ne!(HOTKEY_ID_PROBE, HOTKEY_ID_CAPTURE);
        assert_ne!(HOTKEY_ID_PROBE, HOTKEY_ID_RELEASE);
    }
}
