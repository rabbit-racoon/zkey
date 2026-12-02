//! 8.2：输入路径的**纯逻辑**安全判定（不依赖 `windows`，跨平台 `cargo test` 可跑）。
//!
//! 为什么抽成纯函数：LL 钩子回调跑在 `extern "system"` FFI 边界内，任何 panic 都会
//! abort 掉整个进程（表现为「托盘突然消失」）。Raw Input 缓冲区的长度/对齐/类型判定
//! 是这里最容易触发 panic 或 UB 的一段，把「能不能安全解析」做成可断言的纯函数，
//! 才能用单测锁死「短数据 / 异常长度 / 错误哨兵 / 绝对定位」这些边界
//! （docs/phase8.md §8.2 操作 1）。

/// `GetRawInputData` 失败时的返回哨兵（Windows 文档：`(UINT)-1`）。
pub const RAW_INPUT_ERROR: u32 = u32::MAX;

/// Raw Input 缓冲区大小上限（字节）。
///
/// 正常鼠标 `RAWINPUT` 只有几十字节；设上限是为了防止 API 返回异常 `size` 时
/// `vec![0u8; size]` 巨量分配 → OOM → 钩子线程 panic → 进程 abort。
pub const MAX_RAW_INPUT_BYTES: u32 = 4096;

/// `MOUSE_MOVE_ABSOLUTE`（`RAWMOUSE.usFlags` bit0）：置位时 `lLastX/lLastY` 是绝对坐标，
/// 不能当相对位移转发，否则手机光标会瞬移。
pub const MOUSE_MOVE_ABSOLUTE: u32 = 0x0001;

/// 第一次 `GetRawInputData(..., pData=None, ...)` 查询所需长度后，
/// 判断这个 `size` 能否**安全分配并容纳一个完整 `RAWINPUT`**。
///
/// - `ret`：第一次调用的返回值（失败为 [`RAW_INPUT_ERROR`]）。
/// - `size`：API 写回的所需字节数。
/// - `hdr_size`：`size_of::<RAWINPUTHEADER>()`。
/// - `struct_size`：`size_of::<RAWINPUT>()`。
///
/// 必须同时满足「返回值不是错误」「长度非零」「够放 header」「够放完整结构体」「不超上限」。
/// 少任何一条都会在后续强转 `&RAWINPUT` 时越界读或未对齐读。
pub fn raw_input_query_ok(ret: u32, size: u32, hdr_size: u32, struct_size: u32) -> bool {
    if ret == RAW_INPUT_ERROR {
        return false;
    }
    if size == 0 || size < hdr_size || size < struct_size {
        return false;
    }
    size <= MAX_RAW_INPUT_BYTES
}

/// 第二次 `GetRawInputData`（真正拷贝数据）后，判断是否完整拷贝且非错误。
///
/// 注意：`copied != RAW_INPUT_ERROR` 不能省 —— 若 `expected` 恰好等于哨兵值会误判成功。
pub fn raw_input_copy_ok(copied: u32, expected: u32) -> bool {
    copied != RAW_INPUT_ERROR && copied == expected
}

/// 这条 Raw Input 是否是「相对位移的鼠标」数据。
///
/// - 非鼠标设备（键盘等）→ `false`（其 `data.mouse` union 字段无意义）。
/// - `MOUSE_MOVE_ABSOLUTE` 置位 → `false`（绝对定位帧，`lLastX/lLastY` 是坐标而非位移）。
pub fn is_relative_mouse(dw_type: u32, mouse_flags: u32, rim_typemouse: u32) -> bool {
    dw_type == rim_typemouse && (mouse_flags & MOUSE_MOVE_ABSOLUTE) == 0
}

/// 为 Raw Input 数据分配**8 字节对齐**缓冲所需的 `u64` 字数。
///
/// `Vec<u8>` 只保证 1 字节对齐，直接 `buf.as_ptr() as *const RAWINPUT` 是未对齐 UB
/// （x86 上多半能跑，x64/ARM 上可能崩或被优化器误判）。改用 `Vec<u64>` 承载原始字节，
/// 再把首地址强转为 `*const RAWINPUT`，对齐自然满足。
pub fn aligned_word_count(byte_len: u32) -> usize {
    (byte_len as usize).div_ceil(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 用与 Win32 一致的典型尺寸做测试基准；纯函数不依赖真实类型。
    const HDR: u32 = 24;
    const STRUCT: u32 = 48;

    #[test]
    fn query_accepts_normal_mouse_packet() {
        assert!(raw_input_query_ok(0, 48, HDR, STRUCT));
        assert!(raw_input_query_ok(0, 64, HDR, STRUCT));
    }

    #[test]
    fn query_rejects_api_error_sentinel_even_with_plausible_size() {
        assert!(!raw_input_query_ok(RAW_INPUT_ERROR, 48, HDR, STRUCT));
    }

    #[test]
    fn query_rejects_zero_and_short_packets() {
        assert!(!raw_input_query_ok(0, 0, HDR, STRUCT));
        // 只有 header，不足以读 data.mouse。
        assert!(!raw_input_query_ok(0, HDR, HDR, STRUCT));
        assert!(!raw_input_query_ok(0, STRUCT - 1, HDR, STRUCT));
        assert!(!raw_input_query_ok(0, 8, HDR, STRUCT));
    }

    #[test]
    fn query_rejects_oversize_packets_to_prevent_oom() {
        assert!(!raw_input_query_ok(0, MAX_RAW_INPUT_BYTES + 1, HDR, STRUCT));
        assert!(!raw_input_query_ok(0, RAW_INPUT_ERROR - 1, HDR, STRUCT));
        // 边界：恰好等于上限仍允许。
        assert!(raw_input_query_ok(0, MAX_RAW_INPUT_BYTES, HDR, STRUCT));
    }

    #[test]
    fn copy_requires_exact_length_and_no_error() {
        assert!(raw_input_copy_ok(48, 48));
        assert!(!raw_input_copy_ok(RAW_INPUT_ERROR, 48));
        assert!(!raw_input_copy_ok(0, 48));
        assert!(!raw_input_copy_ok(47, 48));
        // 哨兵值与 expected 相同也必须判失败。
        assert!(!raw_input_copy_ok(RAW_INPUT_ERROR, RAW_INPUT_ERROR));
    }

    #[test]
    fn relative_mouse_accepts_only_relative_mouse_packets() {
        const RIM_TYPEMOUSE: u32 = 0;
        assert!(is_relative_mouse(RIM_TYPEMOUSE, 0, RIM_TYPEMOUSE));
        // 相对位之外的其它标志位（如 MOUSE_VIRTUAL_DESKTOP 0x2）不影响。
        assert!(is_relative_mouse(RIM_TYPEMOUSE, 0x0002, RIM_TYPEMOUSE));
        // 绝对定位帧必须早退。
        assert!(!is_relative_mouse(
            RIM_TYPEMOUSE,
            MOUSE_MOVE_ABSOLUTE,
            RIM_TYPEMOUSE
        ));
        assert!(!is_relative_mouse(
            RIM_TYPEMOUSE,
            MOUSE_MOVE_ABSOLUTE | 0x0002,
            RIM_TYPEMOUSE
        ));
        // 键盘等非鼠标设备。
        assert!(!is_relative_mouse(1, 0, RIM_TYPEMOUSE));
    }

    #[test]
    fn aligned_word_count_rounds_up_to_u64() {
        assert_eq!(aligned_word_count(0), 0);
        assert_eq!(aligned_word_count(1), 1);
        assert_eq!(aligned_word_count(8), 1);
        assert_eq!(aligned_word_count(9), 2);
        assert_eq!(aligned_word_count(48), 6);
        assert_eq!(aligned_word_count(MAX_RAW_INPUT_BYTES), 512);
    }

    #[test]
    fn constants_are_stable() {
        assert_eq!(RAW_INPUT_ERROR, u32::MAX);
        assert_eq!(MOUSE_MOVE_ABSOLUTE, 1);
        const {
            assert!(MAX_RAW_INPUT_BYTES >= 64);
        }
    }
}
