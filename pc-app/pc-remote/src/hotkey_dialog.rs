//! 采键弹窗的 **Win32 绑定层**（hotkey-config A5）。
//!
//! ⚠️ 绝不能在主线程建模态窗口：主线程持有 `Tray`（muda 对象线程绑定）与 `Machine`，
//! 模态循环放主线程会让托盘与串口全部停摆（清单 D4）。本模块在独立线程里建普通窗口 +
//! 自己的 `GetMessageW` 循环，结果经 `sync_channel<Result<HotkeySpec, ()>>` 回主线程 poll。
//!
//! ## 两条平台硬约束
//!
//! 1. **Alt 组合主键走 `WM_SYSKEYDOWN`**：只听 `WM_KEYDOWN` 会「按了没反应」（清单 D5）。
//!    这里同时处理 `WM_KEYDOWN` / `WM_SYSKEYDOWN` 及其 `WM_*KEYUP`。
//! 2. **忽略注入事件**：`GetMessageExtraInfo()` 的 `0xFF5157xx` 标记表示 SendInput 模拟，
//!    与 LL 钩子忽略 `LLMHF_INJECTED` 同款红线——热键必须物理按键设定。
//!
//! 窗口过程只做「取上下文 → 喂 [`KeyCapture`] → 更新 Static → 结束窗口」，所有采键规则
//! 都在 `hotkey_capture.rs` 的纯逻辑里，可跨平台单测。

use std::ffi::c_void;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use hotkey::spec::HotkeySpec;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM, ERROR_CLASS_ALREADY_EXISTS,
};
use windows::Win32::Graphics::Gdi::{HBRUSH, COLOR_WINDOW};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem,
    GetMessageExtraInfo, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    LoadCursorW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, TranslateMessage, BS_DEFPUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HMENU, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOSIZE, SWP_NOZORDER, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WS_CHILD,
    WS_CAPTION, WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
    WINDOW_STYLE, WNDCLASSW,
};

use crate::hotkey_capture::{CaptureState, KeyCapture};

const CLASS_NAME: PCWSTR = w!("ZkeyHotkeyCaptureDialog");
const CLASS_STATIC: PCWSTR = w!("Static");
const CLASS_BUTTON: PCWSTR = w!("Button");

const TEXT_HINT: PCWSTR = w!("请按下组合键（至少含 Ctrl / Alt / Shift 之一）后点确定");
const TEXT_EMPTY: PCWSTR = w!("（等待按键）");
const TEXT_OK: PCWSTR = w!("确定");
const TEXT_CANCEL: PCWSTR = w!("取消");

/// 子控件 id：`GetDlgItem` 用 i32，菜单位（`WM_COMMAND` 的 `LOWORD(wParam)`）用 u16。
const ID_DISPLAY: i32 = 2002;
const ID_OK: u16 = 1001;
const ID_CANCEL: u16 = 1002;

/// 窗口上下文（存 `GWLP_USERDATA`）：采键状态 + 结果回传通道 + 一次性结束标记。
struct DialogCtx {
    capture: KeyCapture,
    tx: SyncSender<Result<HotkeySpec, ()>>,
    done: bool,
}

/// 弹窗句柄：主线程用 [`try_result`](Self::try_result) 非阻塞 poll。
pub struct DialogHandle {
    rx: Receiver<Result<HotkeySpec, ()>>,
    thread: Option<JoinHandle<()>>,
}

impl DialogHandle {
    /// 非阻塞取一次结果。弹窗未结束时返回 `None`，主线程照常跑 2ms 循环。
    pub fn try_result(&self) -> Option<Result<HotkeySpec, ()>> {
        self.rx.try_recv().ok()
    }

    /// 阻塞等待结果并 join（退出路径用；正常路径用 `try_result` 后直接 drop）。
    pub fn wait(mut self) -> Option<Result<HotkeySpec, ()>> {
        let result = self.rx.recv().ok();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        result
    }
}

/// 在独立线程打开采键弹窗；**同步握手**，返回时窗口已创建完成（立即可见）。
///
/// 初始化失败（注册窗口类 / 建窗口失败）返回 `Err(说明)`，线程已退出，不留残留窗口。
pub fn spawn(title: &str) -> Result<DialogHandle, String> {
    let (tx, rx) = sync_channel(1);
    let (ready_tx, ready_rx) = sync_channel::<Result<(), String>>(0);
    let owned_title = title.to_string();
    let thread = thread::spawn(move || run_dialog(&owned_title, tx, ready_tx));

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(DialogHandle {
            rx,
            thread: Some(thread),
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err("弹窗线程在初始化前退出".to_string())
        }
    }
}

/// 线程主函数：建窗口 → 同步握手 → 跑消息循环。
fn run_dialog(
    title: &str,
    tx: SyncSender<Result<HotkeySpec, ()>>,
    ready_tx: SyncSender<Result<(), String>>,
) {
    unsafe {
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => HINSTANCE(h.0),
            Err(e) => {
                let _ = ready_tx.send(Err(format!("GetModuleHandleW: {e}")));
                return;
            }
        };

        // 重复打开时注册类已存在（1410）不是错误，继续用同一个类建窗口。
        let atom = RegisterClassW(&WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut c_void),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: CLASS_NAME,
        });
        if atom == 0 {
            let err = GetLastError();
            if err != ERROR_CLASS_ALREADY_EXISTS {
                let _ = ready_tx.send(Err(format!("RegisterClassW 失败: {err:?}")));
                return;
            }
        }

        let title_h = HSTRING::from(title);
        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            CLASS_NAME,
            &title_h,
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            200,
            150,
            440,
            190,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("CreateWindowExW: {e}")));
                return;
            }
        };

        let _hint = CreateWindowExW(
            Default::default(),
            CLASS_STATIC,
            TEXT_HINT,
            WS_CHILD | WS_VISIBLE,
            16,
            14,
            396,
            26,
            hwnd,
            HMENU::default(),
            hinstance,
            None,
        );
        let _display = CreateWindowExW(
            Default::default(),
            CLASS_STATIC,
            TEXT_EMPTY,
            WS_CHILD | WS_VISIBLE,
            16,
            46,
            396,
            44,
            hwnd,
            hmenu_for(ID_DISPLAY),
            hinstance,
            None,
        );
        let _ok = CreateWindowExW(
            Default::default(),
            CLASS_BUTTON,
            TEXT_OK,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            96,
            108,
            110,
            30,
            hwnd,
            hmenu_for(ID_OK as i32),
            hinstance,
            None,
        );
        let _cancel = CreateWindowExW(
            Default::default(),
            CLASS_BUTTON,
            TEXT_CANCEL,
            WS_CHILD | WS_VISIBLE,
            224,
            108,
            110,
            30,
            hwnd,
            hmenu_for(ID_CANCEL as i32),
            hinstance,
            None,
        );

        // 上下文所有权交给窗口：WM_DESTROY 里 Box::from_raw 释放。
        let mut ctx = Box::new(DialogCtx {
            capture: KeyCapture::new(),
            tx,
            done: false,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *ctx as *mut DialogCtx) as isize);
        std::mem::forget(ctx);

        // 屏幕居中 + 置前（否则弹窗可能被主窗口盖住，用户以为「按了没反应」）。
        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            (screen_w - (rect.right - rect.left)) / 2,
            (screen_h - (rect.bottom - rect.top)) / 2,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER,
        );
        let _ = SetForegroundWindow(hwnd);

        // 握手：调用方拿到 handle 时窗口已可见。
        let _ = ready_tx.send(Ok(()));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 子控件 id 走 HMENU 菜单位（Windows 惯用法）。
fn hmenu_for(id: i32) -> HMENU {
    HMENU(id as *mut c_void)
}

/// 当前消息是否由 SendInput 注入（`GetMessageExtraInfo` 低 24 位 `0xFF5157xx`）。
fn is_injected() -> bool {
    unsafe { (GetMessageExtraInfo().0 as u32 & 0xFF515700) == 0xFF515700 }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogCtx;
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            let vk = wparam.0 as u16;
            // lParam bit 30 = 之前已按下（repeat）。
            let is_repeat = (lparam.0 as u64 & (1 << 30)) != 0;
            if let Some(ctx) = ctx_ptr.as_mut() {
                let state = ctx
                    .capture
                    .on_key(vk, is_down, is_repeat, is_injected());
                update_display(hwnd, ctx);
                match state {
                    CaptureState::Ready(spec) => finish(hwnd, Ok(spec)),
                    CaptureState::Cancelled => finish(hwnd, Err(())),
                    CaptureState::Pending => {}
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 as u64 & 0xFFFF) as u16;
            match id {
                ID_OK => {
                    if let Some(ctx) = ctx_ptr.as_mut() {
                        if let Some(vk) = ctx.capture.primary() {
                            let mods = ctx.capture.mods();
                            finish(hwnd, Ok(HotkeySpec { mods, vk }));
                        }
                        // 未采到组合就不关闭，让用户继续按或点取消。
                    }
                }
                ID_CANCEL => finish(hwnd, Err(())),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            finish(hwnd, Err(()));
            LRESULT(0)
        }
        WM_DESTROY => {
            if !ctx_ptr.is_null() {
                drop(Box::from_raw(ctx_ptr));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 提交结果并关闭窗口。`done` 保证多次触发（OK + WM_CLOSE）只回传一次。
unsafe fn finish(hwnd: HWND, result: Result<HotkeySpec, ()>) {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogCtx;
    if let Some(ctx) = ctx_ptr.as_mut() {
        if !ctx.done {
            ctx.done = true;
            let _ = ctx.tx.try_send(result);
        }
    }
    let _ = DestroyWindow(hwnd);
}

/// 把 A1 显示串（如 `Alt+Shift+Z`）转成弹窗里更好读的 `Alt + Shift + Z`。
unsafe fn update_display(hwnd: HWND, ctx: &DialogCtx) {
    if let Ok(h) = GetDlgItem(hwnd, ID_DISPLAY) {
        let raw = ctx.capture.display();
        let text = if raw.is_empty() {
            "（等待按键）".to_string()
        } else {
            raw.replace('+', " + ")
        };
        let htext = HSTRING::from(text);
        let _ = SetWindowTextW(h, &htext);
    }
}
