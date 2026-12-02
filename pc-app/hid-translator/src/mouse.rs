//! # 鼠标翻译（阶段 4.4）
//!
//! 鼠标三件套：位移**拆帧** / 按键 / 滚轮。所有帧都通过 `serial_protocol` 的类型化
//! 构造函数生成，**禁止手搓字节**。
//!
//! ## 为什么「大位移拆帧」放在 PC 端（而不是交给固件钳位）
//!
//! 固件侧的 `clamp_to_i8(1000) = 127`，若把 `dx=1000` 直接发给手机，光标只走 127px，
//! 用户感知是「鼠标发飘 / 跟不上」。这是体验问题，不是可选项。故本阶段在 PC 端把大位移
//! 按 `MAX_STEP = 127`（HID 报告 X/Y 的 Logical Max）**等比拆成多段**，每段 ≤127，
//! 合成后总位移 ≈ 原值（整除场景误差为 0）。
//!
//! ## 关键约定（与 phase3 / 固件一致）
//!
//! - `MOUSE_MOVE` 帧的 `buttons` 字段**恒传 0**：固件侧 `hid_mouse_move_with_buttons()`
//!   会把帧内 buttons 与内部位图做 OR（阶段 3.6），拖拽状态已由 `MOUSE_BTN` 帧维护在
//!   固件侧；PC 端重复传 buttons 反而容易两边不一致。
//! - **X1 / X2 侧键不转发**：固件鼠标 Report Map 的 buttons 只有 **3 位**
//!   （`0x19,0x01,0x29,0x03` + `0x95,0x03` + 5 位 padding），第 4/5 键在报告里没有位
//!   可放 → 映射为 `Unsupported`，0 帧（要支持需改 Report Map = 手机必须重配对，留阶段 8）。
//! - 滚轮 `delta` 方向：Windows 向前滚为正，HID Wheel 正值也是向前（Report Map
//!   `0x09,0x38` + Logical -127..127），**无需取反**；`delta / wheel_divisor` 转 notch。

#![forbid(unsafe_code)]

use crate::MAX_FRAMES_PER_EVENT;
use serial_protocol::{mouse_btn, mouse_move, wheel, wheel_h};

/// 每轴单段位移上限 = HID 报告 X/Y 的 Logical Max（固件 `clamp_to_i8` 也按 ±127）。
pub const MAX_STEP: i32 = 127;
/// 单次事件位移上限 = 8 段 × 127（见 `phase4.md` 4.4 风险段）。
pub const MAX_MOVE: i32 = 1016;

/// 缩放并按幅值钳位到 `MAX_MOVE`。
///
/// - 先按 `scale` 缩放（`f32`，默认 1.0），四舍五入；
/// - 若 `max(|sdx|,|sdy|) > MAX_MOVE`，则**等比缩放**把最大轴压到 `MAX_MOVE`，
///   超出的部分丢弃（返回 `dropped` = 丢弃的最大轴幅值）；
/// - 返回 `(clamped_dx, clamped_dy, dropped)`。
pub fn scale_clamp(dx: i32, dy: i32, scale: f32) -> (i32, i32, u64) {
    let sdx = (dx as f32 * scale).round() as i32;
    let sdy = (dy as f32 * scale).round() as i32;
    let m = sdx.unsigned_abs().max(sdy.unsigned_abs()) as i32;
    if m <= MAX_MOVE {
        return (sdx, sdy, 0);
    }
    let factor = MAX_MOVE as f64 / m as f64;
    let cdx = (sdx as f64 * factor).round() as i32;
    let cdy = (sdy as f64 * factor).round() as i32;
    let cm = cdx.unsigned_abs().max(cdy.unsigned_abs()) as i32;
    (cdx, cdy, (m - cm) as u64)
}

/// 把 `(dx, dy)` 拆成最多 `max_segments` 段等比分步。
///
/// - 段数 `n = ceil(max(|dx|,|dy|) / MAX_STEP)`，并夹到 `[1, max_segments, MAX_FRAMES_PER_EVENT]`；
/// - 每段 `(dx/n, dy/n)` 四舍五入到最近整数，再**钳位到 ±127**（段数被 `max_segments`
///   压短时会发生，属「段数上限 → 丢距离」的既定行为）；
/// - 返回 `(segments, n)`：固定数组（无堆分配，供 `translate` 热路径直写 `FrameBatch`），
///   有效段为 `segments[..n]`。
///
/// 整除场景下各段之和精确还原 `(dx, dy)`；非整除（如 `dy=-200/3`）有 ≤1 的整数舍入误差。
pub(crate) fn compute_segments(dx: i32, dy: i32, max_segments: usize) -> ([(i8, i8); MAX_FRAMES_PER_EVENT], usize) {
    let mut segs = [(0i8, 0i8); MAX_FRAMES_PER_EVENT];
    let m = dx.unsigned_abs().max(dy.unsigned_abs()) as i32;
    if m == 0 {
        return (segs, 0); // 零位移 → 0 段（不产帧）
    }
    let natural = ((m + MAX_STEP - 1) / MAX_STEP) as usize; // ceil(m / 127)
    let n = natural.min(max_segments).clamp(1, MAX_FRAMES_PER_EVENT);
    let n_i32 = n as i32;
    for slot in segs.iter_mut().take(n) {
        *slot = (
            clamp_i8(round_div(dx, n_i32)),
            clamp_i8(round_div(dy, n_i32)),
        );
    }
    (segs, n)
}

/// 测试 / 外部便利：返回段列表（可能的少量堆分配，仅测试路径使用）。
///
/// 与 `compute_segments` 共用同一拆分算法；`translate` 热路径直接用 `compute_segments`
/// 避免堆分配。
pub fn split_move(dx: i32, dy: i32, max_segments: usize) -> Vec<(i8, i8)> {
    let (segs, n) = compute_segments(dx, dy, max_segments);
    segs[..n].to_vec()
}

#[inline]
fn round_div(a: i32, n: i32) -> i32 {
    // n > 0 恒成立；四舍五入到最近整数（half away from zero，与 f64::round 一致）
    (a as f64 / n as f64).round() as i32
}

#[inline]
fn clamp_i8(v: i32) -> i8 {
    v.clamp(i8::MIN as i32, i8::MAX as i32) as i8
}

/// 鼠标按键 → MOUSE_BTN 掩码（`Left/Right/Middle` 三类；`X1/X2` 由调用方判为 Unsupported）。
pub fn button_mask(b: crate::MouseButton) -> Option<u8> {
    match b {
        crate::MouseButton::Left => Some(0x01),
        crate::MouseButton::Right => Some(0x02),
        crate::MouseButton::Middle => Some(0x04),
        crate::MouseButton::X1 | crate::MouseButton::X2 => None, // 固件无位可放
    }
}

/// 把一次鼠标位移事件写进 `batch`：`buttons` 恒传 0（见模块注释）。
pub fn push_move(batch: &mut crate::FrameBatch, dx: i32, dy: i32, max_segments: usize) {
    let (segs, n) = compute_segments(dx, dy, max_segments);
    for &(sx, sy) in &segs[..n] {
        let _ = batch.push(mouse_move(0, sx as i16, sy as i16));
    }
}

/// 把一次鼠标按键事件写进 `batch`。返回 `true` 已产帧 / `false` 表示 Unsupported（X1/X2）。
pub fn push_button(batch: &mut crate::FrameBatch, button: crate::MouseButton, down: bool) -> bool {
    match button_mask(button) {
        Some(mask) => {
            let _ = batch.push(mouse_btn(mask, down));
            true
        }
        None => false,
    }
}

/// 把一次滚轮事件写进 `batch`：`delta / divisor` 取整为 notch，钳到 `i8`。
/// `notch == 0`（半格高精度触控板）→ 不产帧。
///
/// ⚠️ 阶段 8 修复：触控板两指滑动产生的是**大量小于 120 的小 delta**，直接 `delta/divisor`
/// 向零截断会把它们全变成 0 → 手机收不到滚动。累积逻辑已上移到 `Translator`
/// （`wheel_acc` / `wheel_h_acc`），本函数改为只负责「把已折算好的 notch 写进帧」，
/// 由调用方保证 notch 已是跨事件累积后的整数格。保留旧签名仅供单测。
pub fn push_wheel(batch: &mut crate::FrameBatch, delta: i32, divisor: i32) {
    if divisor == 0 {
        return; // 防御：除零保护（正常配置 divisor=120）
    }
    let notch = delta / divisor; // 向零截断
    if notch == 0 {
        return;
    }
    push_wheel_notch(batch, notch);
}

/// 把「已折算好的纵向滚轮 notch」写入 `batch`（内部 `Translator` 已完成跨事件累积）。
/// `notch == 0` 不产帧；`|notch| > 127` 钳到 ±127（避免 HID Wheel 字段溢出）。
pub fn push_wheel_notch(batch: &mut crate::FrameBatch, notch: i32) {
    if notch == 0 {
        return;
    }
    let clamped = (notch.unsigned_abs().min(127) as i32) * notch.signum();
    let _ = batch.push(wheel(clamped as i8));
}

/// 把「已折算好的横向滚轮 notch」写入 `batch`（对应 `WHEEL_H` / HID AC Pan）。
/// 与 [`push_wheel_notch`] 同构，仅使用横向滚轮帧类型。
pub fn push_wheel_notch_h(batch: &mut crate::FrameBatch, notch: i32) {
    if notch == 0 {
        return;
    }
    let clamped = (notch.unsigned_abs().min(127) as i32) * notch.signum();
    let _ = batch.push(wheel_h(clamped as i8));
}
