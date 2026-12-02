//! input-hook —— WH_KEYBOARD_LL / WH_MOUSE_LL 低层钩子 + 返回 1 屏蔽 + 钩子内识别 Q 释放
//! 类型：Windows 绑定，手动测试 harness（`examples/` 在 6.4 / 6.5 / 6.7 落地）
//!
//! 阶段 6（docs/phase6.md）：本 crate 负责「PC 本机输入捕获层」——把 Windows 低层钩子捕获到的
//! 键鼠事件经 [`classify`](crate::classify) 纯逻辑分类、经 `hid-translator` 翻译成 `FrameBatch`、
//! 再经 [`HookSink`] 回调交给上层（harness / 阶段 7）写出到 COM3。
//!
//! **依赖边界（红线）**：本 crate 只依赖纯逻辑 crate（`hid-translator` / `state-machine`）+ `windows`，
//! **绝不依赖 `serial-com`**——写出帧的动作经 [`HookSink::emit_frames`] 回调交给上层，保持依赖方向无环
//! （docs/phase6.md 附 2 红线 2）。

pub mod classify;
pub mod hook;
/// 8.2：输入路径的纯逻辑安全判定（Raw Input 长度/对齐/类型，跨平台可测）。
pub mod safety;

/// Windows 专属的钩子安装入口（仅在 Windows 编译/暴露；非 Windows 不提供，保持跨平台 `cargo test`）。
#[cfg(windows)]
pub use hook::win::{install, HookGuard};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

use crate::classify::ComboSpec;

use hid_translator::FrameBatch;
use state_machine::Event;

/// 本 crate 的统一错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Windows API 调用失败（包装 HRESULT 文本 / 错误码说明）。
    Windows(String),
    /// 钩子尚未安装或已卸载（调用 install 前的非法操作）。
    NotInstalled,
}

/// 钩子把「是否捕获 / 写帧 / 状态信号」回交给上层（harness 或阶段 7 编排层实现）。
///
/// 钩子回调**只捕获 + 分类 + 翻译 + 发信号**，不持有 `state_machine::Machine`：
/// 当前是否 `Capturing` 由上层通过 [`HookSink::is_capturing`] 实时回查；
/// 识别到 K/Q 组合只发 [`Event::Capture`] / [`Event::Release`] 信号，
/// 状态迁移仍归 `state-machine`（阶段 7 把信号喂 `Machine::handle`）。
pub trait HookSink {
    /// 当前是否处于 Capturing（钩子据此决策 Forward / Block）。
    fn is_capturing(&self) -> bool;
    /// 捕获态：把翻译好的帧批次交给上层写出（harness 注入 serial-com 的写入通道）。
    fn emit_frames(&mut self, batch: &FrameBatch);
    /// 钩子内识别到 K/Q 组合：交给上层驱动状态机。
    fn signal(&mut self, ev: Event);
}

/// 钩子行为开关：`suppress = false` 用于「先不屏蔽验转发正确性」，`suppress = true` 才真正屏蔽。
///
/// 对应 plan 阶段 6 的两条验收：先 `false`（手机同步 + PC 也响应）验转发，再 `true`（PC 不吃输入）验屏蔽。
/// 鼠标速度单位：**千分之一**（`1000` = 1.0x）。
///
/// 用整数原子量而非 `f32` 跨线程传递：`AtomicU32` 可直接 `load/store`，无需浮点原子
/// （std 无 `AtomicF32`），也**不用 `Mutex`**（钩子回调里禁止 lock，见阶段 7 红线）。
pub type MoveScale = Arc<AtomicU32>;

/// 默认鼠标速度（1.0x），与 `hid_translator::Config::default().move_scale` 一致。
pub const DEFAULT_MOVE_SCALE_PERMILLE: u32 = 1000;

/// 热键配置的**跨线程共享句柄**（hotkey-config A3/D3）。
///
/// 每项用 `AtomicU32` 高 16 位存 `vk`、低 8 位存 `mods`（3 位归一化掩码），一次原子读拿到
/// 完整 `ComboSpec`——避免「两次读之间用户改键」造成 mods/vk 拼错。打包函数纯逻辑，可单测。
///
/// 钩子回调每次事件做两次 `load(Ordering::Relaxed)`：**零锁零 IO**（阶段 7 红线）。
/// 主线程（托盘改键）用 `store` 写，钩子线程下一次事件即生效，无需重启。
#[derive(Clone, Debug)]
pub struct HotkeyConfig {
    capture: Arc<AtomicU32>,
    release: Arc<AtomicU32>,
}

impl HotkeyConfig {
    /// 把 `(mods, vk)` 打包进一个 `u32`：高 16 位 `vk`、低 8 位 `mods`。
    pub fn pack(mods: u8, vk: u16) -> u32 {
        ((vk as u32) << 16) | (mods as u32)
    }

    /// 解包（与 [`pack`](Self::pack) 互逆）。
    pub fn unpack(packed: u32) -> ComboSpec {
        ComboSpec::new((packed & 0xFF) as u8, (packed >> 16) as u16)
    }

    /// 由两个 `ComboSpec` 构造（默认值取 [`classify::DEFAULT_CAPTURE`] / [`classify::DEFAULT_RELEASE`]）。
    pub fn new(capture: ComboSpec, release: ComboSpec) -> Self {
        HotkeyConfig {
            capture: Arc::new(AtomicU32::new(Self::pack(capture.mods, capture.vk))),
            release: Arc::new(AtomicU32::new(Self::pack(release.mods, release.vk))),
        }
    }

    /// 快照读当前接管组合（钩子线程 / 单测用）。
    #[inline]
    pub fn capture(&self) -> ComboSpec {
        Self::unpack(self.capture.load(Ordering::Relaxed))
    }

    /// 快照读当前释放组合。
    #[inline]
    pub fn release(&self) -> ComboSpec {
        Self::unpack(self.release.load(Ordering::Relaxed))
    }

    /// 主线程改键：原子写回，钩子线程下次事件即生效。
    pub fn set_capture(&self, spec: ComboSpec) {
        self.capture
            .store(Self::pack(spec.mods, spec.vk), Ordering::Release);
    }

    /// 主线程改键（释放键）。
    pub fn set_release(&self, spec: ComboSpec) {
        self.release
            .store(Self::pack(spec.mods, spec.vk), Ordering::Release);
    }
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self::new(classify::DEFAULT_CAPTURE, classify::DEFAULT_RELEASE)
    }
}

/// ⚠️ 不再是 `Copy`：含 [`MoveScale`] 共享句柄（`Arc`）。
#[derive(Clone, Debug)]
pub struct HookOptions {
    /// 为 `true` 时，捕获态非释放组合的键鼠事件返回 `1` 屏蔽 PC 自身输入；
    /// 为 `false` 时即使捕获态也返回 `0`（PC 正常响应），仅用于验收第一步。
    pub suppress: bool,
    /// 鼠标速度（千分之一；`1000` = 1.0x）——**跨线程共享句柄**（阶段 8：托盘菜单可调）。
    ///
    /// 托盘菜单在**主线程** `store`；钩子线程每次处理 Raw Input 前 `load` 并写进
    /// `Translator`（缩放仍由 `scale_clamp` 施加，语义不变）。
    pub move_scale: MoveScale,
    /// 8.3：翻译器配置（`config.toml [input]` 的 wheel_divisor / forward_gui /
    /// forward_lock / enable_consumer）。在钩子线程安装时一次性拷进 `Translator`，
    /// 之后不再读配置对象（钩子线程零文件 IO、零锁）。
    pub translator: hid_translator::Config,
    /// hotkey-config A3：可配置热键（接管 / 释放）的跨线程共享句柄。
    /// 主线程改键原子写，钩子线程每次事件快照读；默认 Alt+Shift+Z/Q。
    pub hotkeys: Arc<HotkeyConfig>,
    /// hotkey-config A5/A7：配置弹窗打开期间置 `true`，钩子**完全透传**且不发信号
    /// （防止弹窗采键被转发到手机 / 触发 Capture-Release）。主线程写、钩子读，零锁。
    pub paused: Arc<AtomicBool>,
}

impl Default for HookOptions {
    fn default() -> Self {
        HookOptions {
            suppress: false,
            move_scale: Arc::new(AtomicU32::new(DEFAULT_MOVE_SCALE_PERMILLE)),
            translator: hid_translator::Config::default(),
            hotkeys: Arc::new(HotkeyConfig::default()),
            paused: Arc::new(AtomicBool::new(false)),
        }
    }
}

// ---------------------------------------------------------------------------
// 8.4：诊断输出注入通道（保持依赖方向无环 + LL 回调零锁零 IO）
// ---------------------------------------------------------------------------
//
// 钩子线程在阶段 7 用裸 `eprintln!` 打 ERROR / `[MOUSE] RAW`，与主线程 stdout 的
// `println!` 会行交错（8.1 真机观测到 `dx=6Frames(1)`）。8.4 起统一交给上层注入的
// logger：**同一个输出锁、同一套级别**；未注入时（例如 6.x harness）完全静默。
//
// 级别用 `u8` 传递（0=error … 4=trace），避免本 crate 反向依赖 `pc-remote`。
/// 诊断输出函数签名：`(级别 0..=4, 已格式化的单行文本)`。
pub type DiagnosticSink = fn(u8, &str);

static DIAG_SINK: OnceLock<DiagnosticSink> = OnceLock::new();
static DIAG_READY: AtomicBool = AtomicBool::new(false);
/// 当前会产生输出的最高级别（由上层 logger 注入；默认 2 = Info）。
static DIAG_MAX_LEVEL: AtomicU8 = AtomicU8::new(2);

/// 由 `pc-remote` 在启动早期调用（`logging::diag_sink`）。
/// `max_level` = 上层 `console_level` 与 `file_level` 的较大者；`None` 关闭输出。
pub fn set_diagnostic_sink(sink: Option<DiagnosticSink>, max_level: u8) {
    if let Some(f) = sink {
        // OnceLock：首次注入生效；重复调用只更新级别/开关（生产只注入一次）。
        let _ = DIAG_SINK.set(f);
    }
    DIAG_MAX_LEVEL.store(max_level.min(4), Ordering::Release);
    DIAG_READY.store(sink.is_some() && DIAG_SINK.get().is_some(), Ordering::Release);
}

/// 高频点（TRACE）在**格式化字符串之前**用它早退：LL 回调里不取锁、不做 IO。
pub fn diag_enabled(level: u8) -> bool {
    DIAG_READY.load(Ordering::Acquire) && level <= DIAG_MAX_LEVEL.load(Ordering::Acquire)
}

/// 钩子线程统一诊断出口；级别不通过则直接返回。
pub fn diag_emit(level: u8, msg: &str) {
    if !diag_enabled(level) {
        return;
    }
    if let Some(f) = DIAG_SINK.get() {
        f(level, msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_is_debug_and_partial_eq() {
        assert_eq!(Error::NotInstalled, Error::NotInstalled);
        let e = Error::Windows("boom".to_string());
        assert_eq!(e, Error::Windows("boom".to_string()));
        // Debug 可用
        let _ = format!("{:?}", e);
    }

    #[test]
    fn modules_and_contract_are_reachable() {
        // 仅验证模块与契约类型可被引用（编译期即保证骨架可用）。
        let _ = crate::classify::MOD_LCTRL;
        let _opts = HookOptions {
            suppress: true,
            ..Default::default()
        };
        // HookSink 作为 trait 在此仅做类型层可达性检查（具体 impl 在 harness / 阶段 7）。
        fn _assert_trait_obj(_: &dyn HookSink) {}
    }

    /// 8.4：诊断注入通道 —— 未注入静默；注入后按级别门控；可再关闭。
    /// ⚠️ 本 crate 唯一会改全局诊断状态的测试（其余测试不碰它）。
    static DIAG_LINES: std::sync::Mutex<Vec<(u8, String)>> = std::sync::Mutex::new(Vec::new());
    fn record_sink(level: u8, msg: &str) {
        DIAG_LINES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((level, msg.to_string()));
    }

    #[test]
    fn diagnostic_sink_gates_levels_and_can_be_disabled() {
        set_diagnostic_sink(None, 2);
        assert!(!diag_enabled(0), "未注入时连 ERROR 也不该尝试输出");
        diag_emit(0, "dropped");
        assert!(DIAG_LINES.lock().unwrap().is_empty());

        set_diagnostic_sink(Some(record_sink), 2); // max=Info
        assert!(diag_enabled(0));
        assert!(diag_enabled(2));
        assert!(!diag_enabled(3), "DEBUG 在 Info 下必须早退");
        assert!(!diag_enabled(4), "TRACE 在 Info 下必须早退");
        diag_emit(0, "err-ok");
        diag_emit(4, "trace-hidden");
        diag_emit(3, "debug-hidden");

        set_diagnostic_sink(Some(record_sink), 4); // max=Trace
        assert!(diag_enabled(4));
        diag_emit(4, "trace-visible");

        let lines = DIAG_LINES.lock().unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], (0, "err-ok".to_string()));
        assert_eq!(lines[1], (4, "trace-visible".to_string()));
        drop(lines);

        set_diagnostic_sink(None, 2); // 收尾：恢复静默，避免影响其它测试
        assert!(!diag_enabled(0));
    }

    /// 阶段 8：`HookOptions::default()` 速度必须是 1.0x（1000‰），且 `Clone` 共享同一句柄。
    #[test]
    fn hook_options_defaults_one_x_move_scale() {
        use std::sync::atomic::Ordering;
        let opts = HookOptions::default();
        assert!(!opts.suppress);
        assert_eq!(
            opts.move_scale.load(Ordering::Relaxed),
            DEFAULT_MOVE_SCALE_PERMILLE
        );
        // Clone 共享同一句柄：主线程改速度，钩子线程必须看到同一个值。
        let cloned = opts.clone();
        cloned.move_scale.store(1500, Ordering::Relaxed);
        assert_eq!(opts.move_scale.load(Ordering::Relaxed), 1500);
    }

    // ---- hotkey-config A3：HotkeyConfig 共享句柄 ----

    #[test]
    fn hotkey_config_pack_unpack_is_inverse() {
        for (mods, vk) in [(0, 0x5A), (0x06, 0x51), (0x07, 0x4B), (0x01, 0xFFFF)] {
            let packed = HotkeyConfig::pack(mods, vk);
            let back = HotkeyConfig::unpack(packed);
            assert_eq!(back.mods, mods);
            assert_eq!(back.vk, vk);
        }
    }

    #[test]
    fn hotkey_config_defaults_to_new_alt_shift_combos() {
        let c = HotkeyConfig::default();
        assert_eq!(c.capture(), classify::DEFAULT_CAPTURE);
        assert_eq!(c.release(), classify::DEFAULT_RELEASE);
        assert_eq!(c.capture().vk, hid_translator::vk::VK_Z);
        assert_eq!(c.release().vk, hid_translator::vk::VK_Q);
    }

    /// Clone 共享同一句柄：主线程 set_capture，钩子线程通过 clone 读到同一个值。
    #[test]
    fn hotkey_config_clone_shares_updates() {
        use std::sync::atomic::Ordering;
        let c = HotkeyConfig::default();
        let reader = c.clone();
        let new_cap = ComboSpec::new(0x07, hid_translator::vk::VK_K);
        c.set_capture(new_cap);
        assert_eq!(reader.capture(), new_cap, "Clone 必须共享同一原子量");
        assert_eq!(
            c.capture.load(Ordering::Relaxed) >> 16,
            hid_translator::vk::VK_K as u32
        );
    }

    #[test]
    fn hook_options_default_has_hotkeys_and_unpaused() {
        use std::sync::atomic::Ordering;
        let opts = HookOptions::default();
        assert!(!opts.paused.load(Ordering::Relaxed));
        assert_eq!(opts.hotkeys.capture(), classify::DEFAULT_CAPTURE);
    }
}
