//! hook —— Windows 绑定的 LL 键鼠钩子（`SetWindowsHookEx` + 回调 + 消息泵线程）。
//!
//! 本文件在 `#[cfg(windows)]` 层落地 6.4（LL 键盘钩子 + 钩子内识别 Q 释放）、
//! 6.5（LL 鼠标钩子 + 经 `hid-translator` 产帧）、6.6（suppress 屏蔽模式）三者的真实钩子逻辑。
//!
//! 设计要点（见 docs/phase6.md §6.4 / §6.5 / §6.6 与附 2 红线）：
//! - 键盘 + 鼠标钩子装在同一「带 `GetMessage` 消息泵的独立线程」（plan §7 红线）。
//! - 钩子回调**只捕获 + 分类 + 翻译 + 发信号**：当前是否 `Capturing` 经 [`crate::HookSink::is_capturing`]
//!   实时回查；识别到 K/Q 组合只发 [`Event::Capture`] / [`Event::Release`] 信号，状态迁移归 `state-machine`。
//! - 屏蔽语义：仅 `Capturing` 且非释放组合 → 翻译并 `emit_frames` 后返回 `1`；`Q` 释放组合 →
//!   返回 `0` 透传（plan §3.4，防卡键）。`HookOptions::suppress=false` 时即使捕获态也返回 `0`（先验转发）。
//! - 修饰键（ctrl/alt/shift，含通用码与左右专用码）在 `SharedState.mods` 本地跟踪，决定组合识别。
//! - 相对位移用 `MSLLHOOKSTRUCT.pt` 屏幕裁剪坐标差；当物理光标接近 PC 屏边时**边界回绕**（瞬移回屏幕中心并同步基线），避免相对位移被屏边夹断导致手机光标到不了远端（阶段 8 修复）。首次事件以当前点为基准（dx=dy=0）。
//! - X1/X2 侧键不转发（固件 Report Map buttons 仅 3 位），直接透传 PC。
//! - 忽略 `LLKHF_INJECTED` / `LLMHF_INJECTED` 事件，防止将来模拟输入回环。
//!
//! 非 Windows 平台下本模块为空（`classify` 纯逻辑不受影响，仍可跨平台编译与测试）。

#[cfg(windows)]
pub mod win {
    use crate::safety::{
        aligned_word_count, is_relative_mouse, raw_input_copy_ok, raw_input_query_ok,
    };
    use crate::{Error, HookOptions, HookSink};
    use hid_translator::{FrameBatch, InputEvent, KeyEvent, MouseButton, MouseEvent, Translator};
    use state_machine::Event;
    use std::cell::RefCell;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use windows::core::PCWSTR;
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HID_USAGE_GENERIC_MOUSE, HID_USAGE_PAGE_GENERIC,
    };
    use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
        VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
        KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
        RegisterClassW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK,
        HWND_MESSAGE, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT,
        WNDCLASSW,
    };

    // WM_* 消息 ID（钩子回调 `wparam` 高位为事件类型）
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MBUTTONDOWN: u32 = 0x0207;
    const WM_MBUTTONUP: u32 = 0x0208;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    /// 横向滚轮（触控板两指左右滑动 / 某些鼠标侧键）。`mouseData` 高位同样是带符号 delta，
    /// 与 `WM_MOUSEWHEEL` 同构；阶段 8 新增：映射到 `MouseEvent::WheelH` → 固件 `WHEEL_H`。
    const WM_MOUSEHWHEEL: u32 = 0x020E;
    const WM_XBUTTONDOWN: u32 = 0x020B;
    const WM_XBUTTONUP: u32 = 0x020C;
    const WM_QUIT: u32 = 0x0012;

    /// 钩子线程的共享状态：本地修饰键 + 翻译器 + 选项 + 上层 sink。
    ///
    /// 阶段 8 修复：鼠标位移改由 Raw Input（`WM_INPUT`）**直读设备相对量**，不再依赖
    /// 光标屏幕坐标，因此不再需要 `last_pt` / 边界回绕等基于绝对坐标的中间状态。
    struct SharedState {
        /// 本地修饰键位掩码（ctrl/alt/shift），由键盘回调维护。
        mods: u8,
        /// 调试日志节流：上次打印 `[MOUSE]` 的时间戳（`None` 表示尚未打印过）。
        last_dbg: Option<std::time::Instant>,
        /// 输入事件 → 帧序列的翻译器（持有按下键集合 + 修饰状态，保证松开即释放）。
        translator: Translator,
        /// 钩子行为开关（suppress 决定返回 1 屏蔽还是返回 0 透传）。
        opts: HookOptions,
        /// 上层回交（harness / 阶段 7）：is_capturing / emit_frames / signal。
        sink: Box<dyn HookSink + Send>,
    }

    // 线程局部：钩子线程独享，钩子回调直接读取。
    thread_local! {
        static STATE: RefCell<Option<SharedState>> = const { RefCell::new(None) };
        static KBD_HOOK: RefCell<HHOOK> = const { RefCell::new(HHOOK(std::ptr::null_mut())) };
        static MOUSE_HOOK: RefCell<HHOOK> = const { RefCell::new(HHOOK(std::ptr::null_mut())) };
    }

    /// 更新本地修饰键位掩码（仅 ctrl/alt/shift；含通用码与左右专用码，提升识别鲁棒性）。
    fn update_mods(mods: &mut u8, vk: u16, is_down: bool) {
        use crate::classify::{MOD_LALT, MOD_LCTRL, MOD_LSHIFT, MOD_RALT, MOD_RCTRL, MOD_RSHIFT};
        let bit = match vk {
            v if v == VK_CONTROL.0 || v == VK_LCONTROL.0 => Some(MOD_LCTRL),
            v if v == VK_RCONTROL.0 => Some(MOD_RCTRL),
            v if v == VK_MENU.0 || v == VK_LMENU.0 => Some(MOD_LALT),
            v if v == VK_RMENU.0 => Some(MOD_RALT),
            v if v == VK_SHIFT.0 || v == VK_LSHIFT.0 => Some(MOD_LSHIFT),
            v if v == VK_RSHIFT.0 => Some(MOD_RSHIFT),
            _ => None,
        };
        if let Some(b) = bit {
            if is_down {
                *mods |= b;
            } else {
                *mods &= !b;
            }
        }
    }

    /// 键盘钩子回调（`WH_KEYBOARD_LL`）的 **FFI 边界壳**（8.2）。
    ///
    /// Rust panic 跨 `extern "system"` 会 abort 整个进程（表现为「托盘突然消失」）。
    /// 用 `catch_unwind` 兜住一切内部异常并降级为「透传 PC」：宁可这一次输入没被接管，
    /// 也不能让进程崩掉。正常路径仍严格零锁零 IO，仅异常路径打一条 ERROR。
    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match catch_unwind(AssertUnwindSafe(|| unsafe {
            keyboard_proc_inner(code, wparam, lparam)
        })) {
            Ok(r) => r,
            Err(_) => {
                // 8.4：交给上层 logger（同一输出锁），不再与主线程 stdout 行交错。
                crate::diag_emit(0, "[HOOK] keyboard hook callback panicked; input passed through");
                call_next_kbd(code, wparam, lparam)
            }
        }
    }

    /// 键盘钩子的实际决策（返回 `1` 屏蔽 PC；`CallNextHookEx` 结果透传 PC）。
    unsafe fn keyboard_proc_inner(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // LL 钩子通常保证 lparam 有效，但空指针解引用是 UB：宁可透传也不冒险。
        if lparam.0 == 0 {
            return call_next_kbd(code, wparam, lparam);
        }
        if code >= 0 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // 忽略本程序注入的事件，防回环（kb.flags & 0x10 == LLKHF_INJECTED）。
            if (kb.flags.0 & LLKHF_INJECTED.0) != 0 {
                return call_next_kbd(code, wparam, lparam);
            }
            let vk = kb.vkCode as u16;
            let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
            // down/up 以 `wparam` 为准（含 Alt 组合下的 SYSKEYDOWN/UP）。
            let is_down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);

            let result = STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let st = match guard.as_mut() {
                    Some(s) => s,
                    None => return call_next_kbd(code, wparam, lparam),
                };
                // hotkey-config A5/A7：配置弹窗打开期间**完全透传**且不 signal，
                // 防止采键被转发到手机 / 触发 Capture-Release。原子读、零锁。
                if st.opts.paused.load(Ordering::Relaxed) {
                    return call_next_kbd(code, wparam, lparam);
                }
                // 跟踪修饰键（先于决策，保证组合识别准确）。
                update_mods(&mut st.mods, vk, is_down);
                let capturing = st.sink.is_capturing();
                // hotkey-config A3：从共享句柄快照读配置 spec（主线程改键立即生效）。
                let cap = st.opts.hotkeys.capture();
                let rel = st.opts.hotkeys.release();
                let action =
                    crate::classify::decide_keyboard_action_with(vk, st.mods, capturing, cap, rel);
                match action {
                    crate::classify::KeyAction::PassThrough => call_next_kbd(code, wparam, lparam),
                    crate::classify::KeyAction::SignalCapture => {
                        // 进入捕获：K 透传 PC（非捕获态 K 是普通键），仅发信号。
                        st.sink.signal(Event::Capture);
                        call_next_kbd(code, wparam, lparam)
                    }
                    crate::classify::KeyAction::SignalRelease => {
                        // 释放：清本地翻译器（产 RELEASE_ALL 帧发给手机）并透传 Q 到 PC（plan §3.4 防卡键）。
                        let batch = st.translator.reset();
                        if !batch.is_empty() {
                            st.sink.emit_frames(&batch);
                        }
                        st.sink.signal(Event::Release);
                        call_next_kbd(code, wparam, lparam)
                    }
                    crate::classify::KeyAction::Block => {
                        // 捕获态普通键/修饰键：翻译并 emit；suppress 时返回 1 屏蔽 PC。
                        let kev = if is_down {
                            KeyEvent::Down { vk, extended }
                        } else {
                            KeyEvent::Up { vk, extended }
                        };
                        let batch = st.translator.translate(InputEvent::Key(kev));
                        if !batch.is_empty() {
                            st.sink.emit_frames(&batch);
                        }
                        if capturing && st.opts.suppress {
                            LRESULT(1)
                        } else {
                            call_next_kbd(code, wparam, lparam)
                        }
                    }
                }
            });
            return result;
        }
        call_next_kbd(code, wparam, lparam)
    }

    /// 鼠标钩子回调（`WH_MOUSE_LL`）的 **FFI 边界壳**（8.2）：panic 一律降级为透传。
    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match catch_unwind(AssertUnwindSafe(|| unsafe {
            mouse_proc_inner(code, wparam, lparam)
        })) {
            Ok(r) => r,
            Err(_) => {
                crate::diag_emit(0, "[HOOK] mouse hook callback panicked; input passed through");
                call_next_mouse(code, wparam, lparam)
            }
        }
    }

    /// 鼠标钩子的实际决策：只有 Forward / Block；捕获态 Block 翻译并 emit，suppress 时返回 1。
    unsafe fn mouse_proc_inner(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if lparam.0 == 0 {
            return call_next_mouse(code, wparam, lparam);
        }
        if code >= 0 {
            let msg = wparam.0 as u32;
            // X1/X2 侧键不转发也不屏蔽：直接透传 PC（固件 Report Map buttons 仅 3 位）。
            if msg == WM_XBUTTONDOWN || msg == WM_XBUTTONUP {
                return call_next_mouse(code, wparam, lparam);
            }
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            // 忽略注入事件（ms.flags bit0 == LLMHF_INJECTED）。
            if (ms.flags & 0x01) != 0 {
                return call_next_mouse(code, wparam, lparam);
            }

            let result = STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let st = match guard.as_mut() {
                    Some(s) => s,
                    None => return call_next_mouse(code, wparam, lparam),
                };
                // hotkey-config A5/A7：弹窗采键期间鼠标也完全透传，不产帧不屏蔽。
                if st.opts.paused.load(Ordering::Relaxed) {
                    return call_next_mouse(code, wparam, lparam);
                }
                let capturing = st.sink.is_capturing();
                let action = crate::classify::decide_mouse_action(capturing);
                match action {
                    crate::classify::MouseAction::PassThrough => {
                        call_next_mouse(code, wparam, lparam)
                    }
                    crate::classify::MouseAction::Block => {
                        let batch = match msg {
                            // ⚠️ 阶段 8 关键修复：鼠标**移动**位移不再从这里取。
                            // 原因：捕获态我们把 WM_MOUSEMOVE 拦掉（return 1），Windows 会丢弃该次
                            // 移动，PC 光标被钉死；钩子看到的 `ms.pt` 只剩 ±1~3px 抖动噪声，据此
                            // 算出的 dx/dy 符号随机翻转 —— 正是"只能小范围移动 + 反向弹回"的根因。
                            // 位移改由 Raw Input（WM_INPUT → lLastX/lLastY）**直读设备相对量**，
                            // 不受拦截与屏幕边界影响，见 `handle_raw_input`。
                            // 此处仅按 suppress 决定屏蔽与否（屏蔽使 PC 光标保持不动），不产位移帧。
                            WM_MOUSEMOVE => FrameBatch::new(),
                            WM_LBUTTONDOWN => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Left,
                                    down: true,
                                },
                            )),
                            WM_LBUTTONUP => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Left,
                                    down: false,
                                },
                            )),
                            WM_RBUTTONDOWN => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Right,
                                    down: true,
                                },
                            )),
                            WM_RBUTTONUP => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Right,
                                    down: false,
                                },
                            )),
                            WM_MBUTTONDOWN => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Middle,
                                    down: true,
                                },
                            )),
                            WM_MBUTTONUP => st.translator.translate(InputEvent::Mouse(
                                MouseEvent::Button {
                                    button: MouseButton::Middle,
                                    down: false,
                                },
                            )),
                            WM_MOUSEWHEEL => {
                                // 高位为带符号 delta（±120 / notch），hid-translator 内除以 wheel_divisor。
                                let delta = ((ms.mouseData >> 16) as i16) as i32;
                                st.translator
                                    .translate(InputEvent::Mouse(MouseEvent::Wheel { delta }))
                            }
                            WM_MOUSEHWHEEL => {
                                // 横向滚轮（触控板两指左右滑动）：与纵向同构，映射到 WheelH（AC Pan）。
                                let delta = ((ms.mouseData >> 16) as i16) as i32;
                                st.translator
                                    .translate(InputEvent::Mouse(MouseEvent::WheelH { delta }))
                            }
                            _ => FrameBatch::new(),
                        };
                        if !batch.is_empty() {
                            st.sink.emit_frames(&batch);
                        }
                        if capturing && st.opts.suppress {
                            LRESULT(1)
                        } else {
                            call_next_mouse(code, wparam, lparam)
                        }
                    }
                }
            });
            return result;
        }
        call_next_mouse(code, wparam, lparam)
    }

    /// Raw Input 宿主窗口的窗口过程：不做任何处理，全部交给 `DefWindowProcW`。
    ///
    /// 单独包一层是因为 windows 0.58 的 `DefWindowProcW` 是**泛型函数**，不能直接作为
    /// `WNDCLASSW::lpfnWndProc` 所需的 `unsafe extern "system" fn` 函数指针。
    unsafe extern "system" fn raw_input_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // 8.2：窗口过程同样是 FFI 边界；异常时返回 0（等价于「未处理」），不 abort。
        match catch_unwind(AssertUnwindSafe(|| unsafe {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        })) {
            Ok(r) => r,
            Err(_) => {
                crate::diag_emit(0, "[HOOK] raw input window proc panicked");
                LRESULT(0)
            }
        }
    }

    /// 创建接收 Raw Input 的宿主窗口（不可见的 message-only 窗口）。
    ///
    /// `WM_INPUT` 必须有窗口作为投递目标；配合 `RIDEV_INPUTSINK` 可在本程序非前台时
    /// 依然收到鼠标原始输入。
    unsafe fn create_raw_input_window() -> Option<HWND> {
        let hmodule = GetModuleHandleW(None).ok()?;
        let hinstance = HINSTANCE(hmodule.0);
        let class_name: Vec<u16> = "zkey-rawinput-host\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(raw_input_wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // 类已注册过时 RegisterClassW 返回 0，忽略即可。
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        )
        .ok()
    }

    /// 处理 Raw Input（`WM_INPUT`）：**直读鼠标设备的相对位移** `lLastX / lLastY`。
    ///
    /// 这是阶段 8 修复的核心。相比 `MSLLHOOKSTRUCT.pt` 的屏幕坐标差，它：
    /// - 不受「捕获态拦截 `WM_MOUSEMOVE` 导致 PC 光标被钉死」影响；
    /// - 不受屏幕边界夹断影响，位移可持续累积到任意位置；
    /// - 符号由设备直接给出，不会随机翻转（不会"反向弹回"）。
    unsafe fn handle_raw_input(lparam: LPARAM) {
        let hraw = HRAWINPUT(lparam.0 as *mut core::ffi::c_void);
        let hdr_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        let struct_size = std::mem::size_of::<RAWINPUT>() as u32;
        let mut size: u32 = 0;
        // 首次调用仅查询长度。8.2：检查返回值哨兵 + 长度上下界（短数据 / 异常 size / OOM）。
        let query_ret = GetRawInputData(hraw, RID_INPUT, None, &mut size, hdr_size);
        if !raw_input_query_ok(query_ret, size, hdr_size, struct_size) {
            return;
        }
        let expected = size;
        // ⚠️ 8.2：用 `Vec<u64>` 保证 8 字节对齐 —— 原来 `Vec<u8>` 强转 `&RAWINPUT`
        // 是未对齐 UB（x86 侥幸能跑，x64/ARM 可能崩或被优化器误判）。
        let mut buf = vec![0u64; aligned_word_count(expected)];
        let mut written = expected;
        let copied = GetRawInputData(
            hraw,
            RID_INPUT,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut written,
            hdr_size,
        );
        if !raw_input_copy_ok(copied, expected) || written > expected {
            return;
        }
        let ri = &*(buf.as_ptr() as *const RAWINPUT);
        let m = ri.data.mouse;
        // 只处理鼠标设备、且只接受**相对**位移（边界由 safety.rs 单测锁死）。
        if !is_relative_mouse(ri.header.dwType, m.usFlags.0 as u32, RIM_TYPEMOUSE.0) {
            return;
        }
        let (dx, dy) = (m.lLastX, m.lLastY);
        if dx == 0 && dy == 0 {
            return;
        }
        STATE.with(|cell| {
            let mut guard = cell.borrow_mut();
            let st = match guard.as_mut() {
                Some(s) => s,
                None => return,
            };
            // hotkey-config A5/A7：弹窗采键期间不产位移帧。
            if st.opts.paused.load(Ordering::Relaxed) {
                return;
            }
            // 仅捕获态转发（与 LL 钩子语义一致）。
            if !st.sink.is_capturing() {
                return;
            }
            // 阶段 8：鼠标速度由**托盘菜单**运行时调整（共享原子量，千分之一）。
            // 每次处理位移前刷新 Translator —— 缩放仍由 `scale_clamp` 施加，语义不变。
            let permille = st.opts.move_scale.load(Ordering::Relaxed);
            st.translator.set_move_scale(permille as f32 / 1000.0);
            let batch = st.translator.translate(InputEvent::Mouse(MouseEvent::Move { dx, dy }));
            if !batch.is_empty() {
                st.sink.emit_frames(&batch);
            }
            // 8.4：TRACE 高频点 —— 先在 LL 回调里用原子位早退（不格式化、不取锁、不 IO），
            // 只有显式 --log-level trace（或配了 log_file 全量记录）才交给上层 logger。
            if st.last_dbg.is_none_or(|t| t.elapsed().as_millis() >= 20) {
                st.last_dbg = Some(std::time::Instant::now());
                if crate::diag_enabled(4) {
                    crate::diag_emit(4, &format!("[MOUSE] RAW dx={dx} dy={dy}"));
                }
            }
        });
    }

    /// 转交下一钩子（键盘）。
    unsafe fn call_next_kbd(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let hhk = KBD_HOOK.with(|h| *h.borrow());
        CallNextHookEx(hhk, code, wparam, lparam)
    }

    /// 转交下一钩子（鼠标）。
    unsafe fn call_next_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let hhk = MOUSE_HOOK.with(|h| *h.borrow());
        CallNextHookEx(hhk, code, wparam, lparam)
    }

    /// 钩子守护：持有钩子线程句柄；Drop 时向钩子线程发 `WM_QUIT` 并 join，确保钩子干净卸载。
    pub struct HookGuard {
        thread: Option<JoinHandle<()>>,
        tid: Arc<Mutex<Option<u32>>>,
        /// 8.2：Raw Input 注册结果（**0 = 尚未决定 / 1 = 成功 / 2 = 失败**）。
        ///
        /// 必须用三态而非 `bool`：钩子线程写完 tid 后才注册 Raw Input，主线程若直接读
        /// `false` 会把「还没来得及注册」误报成「注册失败」（8.2 冒烟实测踩到）。
        /// 值 2 = 鼠标位移完全不可用（键盘仍可转发），上层必须显式告警。
        raw_input: Arc<AtomicU8>,
    }

    impl HookGuard {
        /// 8.2：供上层诊断并打印明确错误 / 提示。
        pub fn raw_input_ready(&self) -> bool {
            self.raw_input.load(Ordering::Acquire) == 1
        }
    }

    impl Drop for HookGuard {
        fn drop(&mut self) {
            // 8.2：Mutex poison 不能在 Drop 里 unwrap（double-panic → abort）。
            let tid: Option<u32> = match self.tid.lock() {
                Ok(g) => *g,
                Err(poisoned) => *poisoned.into_inner(),
            };
            // 向钩子线程投递 WM_QUIT，使其消息泵退出循环。
            if let Some(tid) = tid {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(h) = self.thread.take() {
                let _ = h.join();
            }
        }
    }

    /// 安装键盘 + 鼠标 LL 钩子，在后台「带消息泵的独立线程」运行；返回 [`HookGuard`]（Drop 即卸载）。
    ///
    /// - `opts.suppress = false`：捕获态也返回 `0`，用于「先不屏蔽验转发正确性」。
    /// - `opts.suppress = true`：捕获态非释放组合返回 `1` 屏蔽 PC，用于「屏蔽版验收」。
    /// - `sink` 必须 `Send`（钩子线程跨线程持有）。
    pub fn install(
        opts: HookOptions,
        sink: Box<dyn HookSink + Send>,
    ) -> Result<HookGuard, Error> {
        let tid: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        let err: Arc<Mutex<Option<Error>>> = Arc::new(Mutex::new(None));
        // 8.2：Raw Input 注册结果回传上层（0=未决 / 1=成功 / 2=失败），禁止「静默半死」。
        let raw_input: Arc<AtomicU8> = Arc::new(AtomicU8::new(0));
        let tid_in = Arc::clone(&tid);
        let err_in = Arc::clone(&err);
        let raw_in = Arc::clone(&raw_input);

        let handle = thread::spawn(move || {
            // 钩子线程 Win32 id（供 Drop 投递 WM_QUIT）。
            let my_tid = unsafe { GetCurrentThreadId() };
            *tid_in.lock().unwrap_or_else(|p| p.into_inner()) = Some(my_tid);

            // 把共享状态放进线程局部，钩子回调即可读取。
            // 8.3：翻译器配置来自 `HookOptions`（config.toml），安装时一次性拷贝，
            // 钩子线程此后不再触碰配置文件（与 move_scale 的「只读原子量」同款纪律）。
            let tcfg = opts.translator;
            let shared = SharedState {
                mods: 0,
                last_dbg: None,
                translator: Translator::new(tcfg),
                opts,
                sink,
            };
            STATE.with(|c| *c.borrow_mut() = Some(shared));

            // 8.4：版本水印降为 TRACE（由上层 logger 串行化；默认 Info 不输出）。
            crate::diag_emit(4, "[HOOK] MOUSE BUILD: RAWINPUT_V4 (2026-11-01)");

            // 阶段 8：注册 Raw Input —— 鼠标位移改由 WM_INPUT 直读设备相对量。
            // 必须在消息泵启动前完成，否则收不到 WM_INPUT。
            let raw_ready = unsafe {
                match create_raw_input_window() {
                    Some(hwnd) => {
                        let rid = RAWINPUTDEVICE {
                            usUsagePage: HID_USAGE_PAGE_GENERIC,
                            usUsage: HID_USAGE_GENERIC_MOUSE,
                            dwFlags: RIDEV_INPUTSINK,
                            hwndTarget: hwnd,
                        };
                        RegisterRawInputDevices(
                            &[rid],
                            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
                        )
                        .is_ok()
                    }
                    None => false,
                }
            };
            raw_in.store(if raw_ready { 1 } else { 2 }, Ordering::Release);
            if raw_ready {
                // DEBUG：8.2 冒烟用 `--log-level debug` 复跑时仍可读这行；默认 Info 由主线程的
                // 「Raw Input 已注册」INFO 行覆盖同一信息（不丢可观测性）。
                crate::diag_emit(3, "[MOUSE] raw input registered = true");
            } else {
                // 8.2：旧版只打印一行就继续跑 = 「静默半死状态」（鼠标位移全失效而不被察觉）。
                // 现在明确 ERROR 并回传标志，由上层决定告警 / 降级。
                crate::diag_emit(
                    0,
                    "[HOOK] Raw Input 注册失败：鼠标位移不可用（键盘仍可转发）；请检查会话与权限",
                );
            }

            unsafe {
                // 钩子过程位于本 EXE 自身代码中：hMod 传 NULL（windows 文档要求，避免依赖 Win32_System）。
                let hmod = HMODULE::default();
                let kb = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0) {
                    Ok(h) => h,
                    Err(e) => {
                        *err_in.lock().unwrap_or_else(|p| p.into_inner()) = Some(Error::Windows(
                            format!("SetWindowsHookExW(KEYBOARD_LL): {e:?}"),
                        ));
                        return;
                    }
                };
                let mo = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0) {
                    Ok(h) => h,
                    Err(e) => {
                        // 8.2：第二个钩子失败时必须先卸载第一个，否则泄漏一个全局 LL 钩子。
                        let _ = UnhookWindowsHookEx(kb);
                        *err_in.lock().unwrap_or_else(|p| p.into_inner()) = Some(Error::Windows(
                            format!("SetWindowsHookExW(MOUSE_LL): {e:?}"),
                        ));
                        return;
                    }
                };
                KBD_HOOK.with(|h| *h.borrow_mut() = kb);
                MOUSE_HOOK.with(|h| *h.borrow_mut() = mo);

                // 消息泵：必须带 GetMessage 循环，否则 LL 钩子回调永不触发（plan §7 红线）。
                // 阶段 8：WM_INPUT（Raw Input）在此**直接处理**，不再 Dispatch（无自定义窗口过程）。
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                    if msg.message == WM_INPUT {
                        // 8.2：Raw Input 解析异常不能杀死消息泵 —— 否则钩子仍在装、
                        // 回调却再也不会被处理，退化成「半死状态」。
                        let _ = catch_unwind(AssertUnwindSafe(|| {
                            handle_raw_input(msg.lParam);
                        }));
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }

                // 收到 WM_QUIT → 卸载钩子并清理线程局部。
                let _ = UnhookWindowsHookEx(kb);
                let _ = UnhookWindowsHookEx(mo);
                STATE.with(|c| *c.borrow_mut() = None);
            }
        });

        // 等钩子线程写完 tid，确保 Drop 一定能投递 WM_QUIT（避免 join 死等）。
        // 8.2：加超时 + 提前检查错误 —— 旧版若线程 panic / 未写回 tid，主线程会**无限忙等**。
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if tid.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
                break;
            }
            if let Some(e) = err.lock().unwrap_or_else(|p| p.into_inner()).clone() {
                let _ = handle.join();
                return Err(e);
            }
            if Instant::now() >= deadline {
                return Err(Error::Windows(
                    "钩子线程 5s 内未写回 tid（可能已 panic）；拒绝进入半死状态".to_string(),
                ));
            }
            thread::sleep(Duration::from_millis(1));
        }
        // 若钩子安装失败，线程已提前返回，这里返回 Err 并 join 回收。
        if let Some(e) = err.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = handle.join();
            return Err(e);
        }
        // 8.2：等 Raw Input 注册出结果再返回，否则上层 `raw_input_ready()` 会读到
        // 「0=未决」而误报 `[ERROR] Raw Input 未注册`（真机冒烟第 5/7 行暴露的竞态）。
        let raw_deadline = Instant::now() + Duration::from_secs(5);
        while raw_input.load(Ordering::Acquire) == 0 {
            if Instant::now() >= raw_deadline {
                crate::diag_emit(
                    0,
                    "[HOOK] Raw Input 注册结果 5s 未返回（钩子线程可能已异常）",
                );
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(HookGuard {
            thread: Some(handle),
            tid,
            raw_input,
        })
    }
}
