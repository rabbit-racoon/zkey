//! # serial-protocol —— PC ↔ ESP32-C3 串口帧协议（**单一事实来源**）
//!
//! 本 crate 是 PC(Rust) 与 ESP32-C3(ESP-IDF C) 之间串口协议的**契约本体**：
//! 固件侧 `main/cdc_rx.c/.h` 严格照抄本页规格。改动协议必须同步三处：
//! **①本文件文档注释 ②`docs/phase3.md` 附 1（golden 表）③固件 `cdc_rx.h` 宏**。
//!
//! ## 帧结构（阶段 3.1 冻结）
//!
//! ```text
//! 0xAA | CMD | LEN | PAYLOAD[LEN] | CHK
//! CHK = XOR(0xAA, CMD, LEN, PAYLOAD[0..LEN])   // 含 sync、含 LEN；不含 CHK 自身
//! MAX_PAYLOAD = 8      MAX_FRAME = 12
//! 多字节字段一律小端(LE)
//! ```
//!
//! ## 命令集
//!
//! | CMD | 名称 | 方向 | PAYLOAD |
//! | --- | --- | --- | --- |
//! | `0x01` | KEY_DOWN | PC→DEV | `modifier(1) + keycode(1)` |
//! | `0x02` | KEY_UP | PC→DEV | `modifier(1) + keycode(1)` |
//! | `0x03` | MOUSE_MOVE | PC→DEV | `buttons(1) + dx(int16) + dy(int16)` |
//! | `0x04` | MOUSE_BTN | PC→DEV | `mask(1) + state(1)`（1 按下 / 0 抬起） |
//! | `0x05` | WHEEL | PC→DEV | `delta(int8)` |
//! | `0x08` | WHEEL_H | PC→DEV | `delta(int8)`（阶段 8：横向滚轮 / AC Pan，对应触控板两指左右滑动） |
//! | `0x06` | CONSUMER | PC→DEV | `usage(uint16)`（阶段 3 仅编码，固件回 NACK） |
//! | `0x07` | RELEASE_ALL | PC→DEV | 空（阶段 3 扩展：防卡键） |
//! | `0x7C` | NACK | DEV→PC | `err(1) + orig_cmd(1)`（阶段 3 扩展） |
//! | `0x7E` | PING | PC→DEV | 空 |
//! | `0x7F` | PONG | DEV→PC | `status(1)`：bit0=connected，bit1=encrypted |
//!
//! NACK 错误码：`0x01` UNKNOWN_CMD / `0x02` BAD_CHKSUM / `0x03` LEN_TOO_LONG /
//! `0x04` UNSUPPORTED_CMD / `0x05` KBD_FULL（6 键槽满）。
//!
//! ## 五条设计决策（不要中途摇摆）
//!
//! 1. **不做字节转义(stuffing)**：payload 中出现 `0xAA` 不转义，接收端靠 `LEN` 定位帧尾、
//!    `CHK` 确认；只有失同步后才需要重新扫描。
//! 2. **校验失败只丢弃 1 字节（sync 字节）后继续扫描**，禁止丢弃整段缓冲——否则会吃掉
//!    紧随其后的真帧，表现为「偶发丢键」。
//! 3. **CMD 集合封闭**：未知 CMD 立即判协议错误（PC 侧在收到 CMD 字节时即报错并复位；
//!    固件侧同样可在 RX_CMD 阶段早判后回 NACK），不让上层拿到语义不明的帧。
//! 4. **`KEY_DOWN/UP` 的 modifier 字段 = 该帧涉及的修饰键位掩码**（非全局修饰键状态），
//!    因此**只有修饰键自身的 DOWN/UP 帧才带该位，普通键帧一律 `mod=0x00`**：
//!    按 Ctrl 发 `KEY_DOWN(0x01, 0x00)`、松 Ctrl 发 `KEY_UP(0x01, 0x00)`；
//!    而 Ctrl 按住期间按/放 C 都发 `KEY_DOWN/UP(0x00, 0x06)`。固件侧做 `|=` / `&=~`。
//!    ⚠️ 若给普通键帧也带上当前按住的修饰键（看似更「完整」），`&=~` 会在**松开普通键时
//!    把仍按住的 Ctrl 一起清掉**（阶段 3.7 实测：松 C 后报告变 `mod=0x00`），
//!    Ctrl+C / Ctrl+Shift+A 等组合键与「按住 Ctrl 连打多个字母」都会失效。
//! 5. **RELEASE_ALL / NACK 是阶段 3 新增扩展**（plan §4.2 之外），分别用于防卡键与链路诊断。
//!
//! ## 实现约束
//!
//! - 纯逻辑、零外部依赖、不依赖任何 Windows API（可在 Linux/macOS 上 `cargo test`）；
//! - 不使用 `Vec` / 堆分配，全部固定数组 + 长度，与固件侧 C 数组心智模型一致。

#![forbid(unsafe_code)]

mod decoder;

pub use decoder::Decoder;

/// 帧起始同步字节
pub const SYNC: u8 = 0xAA;
/// payload 最大长度
pub const MAX_PAYLOAD: usize = 8;
/// 完整帧最大长度 = sync + cmd + len + payload + chk
pub const MAX_FRAME: usize = MAX_PAYLOAD + 4;

// ---- 命令字 ----
pub const CMD_KEY_DOWN: u8 = 0x01;
pub const CMD_KEY_UP: u8 = 0x02;
pub const CMD_MOUSE_MOVE: u8 = 0x03;
pub const CMD_MOUSE_BTN: u8 = 0x04;
pub const CMD_WHEEL: u8 = 0x05;
pub const CMD_CONSUMER: u8 = 0x06;
pub const CMD_RELEASE_ALL: u8 = 0x07;
/// 横向滚轮（触控板两指左右滑动）→ HID AC Pan。阶段 8 新增：固件鼠标 Report Map 加
/// AC Pan 字段后由 `0x05` 的纵向兄弟命令扩展而来；payload 与 `WHEEL` 同构（`delta(int8)`）。
pub const CMD_WHEEL_H: u8 = 0x08;
pub const CMD_NACK: u8 = 0x7C;
pub const CMD_PING: u8 = 0x7E;
pub const CMD_PONG: u8 = 0x7F;

// ---- NACK 错误码 ----
pub const ERR_UNKNOWN_CMD: u8 = 0x01;
pub const ERR_BAD_CHKSUM: u8 = 0x02;
pub const ERR_LEN_TOO_LONG: u8 = 0x03;
pub const ERR_UNSUPPORTED_CMD: u8 = 0x04;
pub const ERR_KBD_FULL: u8 = 0x05;

// ---- PONG status 位 ----
pub const PONG_CONNECTED: u8 = 0x01;
pub const PONG_ENCRYPTED: u8 = 0x02;

/// 协议命令（封闭集合，与常量一一对应）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    KeyDown,
    KeyUp,
    MouseMove,
    MouseBtn,
    Wheel,
    WheelH,
    Consumer,
    ReleaseAll,
    Nack,
    Ping,
    Pong,
}

impl Cmd {
    pub const fn to_u8(self) -> u8 {
        match self {
            Cmd::KeyDown => CMD_KEY_DOWN,
            Cmd::KeyUp => CMD_KEY_UP,
            Cmd::MouseMove => CMD_MOUSE_MOVE,
            Cmd::MouseBtn => CMD_MOUSE_BTN,
            Cmd::Wheel => CMD_WHEEL,
            Cmd::WheelH => CMD_WHEEL_H,
            Cmd::Consumer => CMD_CONSUMER,
            Cmd::ReleaseAll => CMD_RELEASE_ALL,
            Cmd::Nack => CMD_NACK,
            Cmd::Ping => CMD_PING,
            Cmd::Pong => CMD_PONG,
        }
    }

    /// 封闭集合解析：未知值一律 `None`（上层按协议错误处理）
    pub const fn from_u8(v: u8) -> Option<Cmd> {
        match v {
            CMD_KEY_DOWN => Some(Cmd::KeyDown),
            CMD_KEY_UP => Some(Cmd::KeyUp),
            CMD_MOUSE_MOVE => Some(Cmd::MouseMove),
            CMD_MOUSE_BTN => Some(Cmd::MouseBtn),
            CMD_WHEEL => Some(Cmd::Wheel),
            CMD_WHEEL_H => Some(Cmd::WheelH),
            CMD_CONSUMER => Some(Cmd::Consumer),
            CMD_RELEASE_ALL => Some(Cmd::ReleaseAll),
            CMD_NACK => Some(Cmd::Nack),
            CMD_PING => Some(Cmd::Ping),
            CMD_PONG => Some(Cmd::Pong),
            _ => None,
        }
    }
}

/// 协议错误（编码与解码共用）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProtoError {
    UnknownCmd(u8),
    BadChecksum,
    LenTooLong { len: u8 },
    PayloadTooLarge { len: usize },
    BufferTooSmall { need: usize, have: usize },
    /// 帧结构合法，但 payload 长度与该 CMD 语义不符
    BadPayload { cmd: u8, len: usize },
}

/// 解码器错误（与 `ProtoError` 同一类型，便于统一处理）
pub type DecodeError = ProtoError;

/// 解码出的一帧（payload 定长，有效部分为 `payload[..len]`）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    pub cmd: Cmd,
    pub len: usize,
    pub payload: [u8; MAX_PAYLOAD],
}

impl Frame {
    /// 校验 `len` 后构造；payload 超长或 CMD 语义长度不符则报错
    pub fn new(cmd: Cmd, payload: &[u8]) -> Result<Frame, ProtoError> {
        if payload.len() > MAX_PAYLOAD {
            return Err(ProtoError::PayloadTooLarge { len: payload.len() });
        }
        if !cmd_accepts_len(cmd, payload.len()) {
            return Err(ProtoError::BadPayload {
                cmd: cmd.to_u8(),
                len: payload.len(),
            });
        }
        let mut buf = [0u8; MAX_PAYLOAD];
        buf[..payload.len()].copy_from_slice(payload);
        Ok(Frame {
            cmd,
            len: payload.len(),
            payload: buf,
        })
    }

    pub fn payload_slice(&self) -> &[u8] {
        &self.payload[..self.len]
    }

    /// KEY_DOWN / KEY_UP → (modifier, keycode)
    pub fn key(&self) -> Option<(u8, u8)> {
        match self.cmd {
            Cmd::KeyDown | Cmd::KeyUp if self.len == 2 => Some((self.payload[0], self.payload[1])),
            _ => None,
        }
    }

    /// MOUSE_MOVE → (buttons, dx, dy)
    pub fn mouse_move(&self) -> Option<(u8, i16, i16)> {
        if self.cmd == Cmd::MouseMove && self.len == 5 {
            let dx = i16::from_le_bytes([self.payload[1], self.payload[2]]);
            let dy = i16::from_le_bytes([self.payload[3], self.payload[4]]);
            Some((self.payload[0], dx, dy))
        } else {
            None
        }
    }

    /// MOUSE_BTN → (mask, pressed)
    pub fn mouse_btn(&self) -> Option<(u8, bool)> {
        if self.cmd == Cmd::MouseBtn && self.len == 2 {
            Some((self.payload[0], self.payload[1] != 0))
        } else {
            None
        }
    }

    /// WHEEL → delta
    pub fn wheel(&self) -> Option<i8> {
        if self.cmd == Cmd::Wheel && self.len == 1 {
            Some(self.payload[0] as i8)
        } else {
            None
        }
    }

    /// WHEEL_H → delta（横向滚轮 / AC Pan）
    pub fn wheel_h(&self) -> Option<i8> {
        if self.cmd == Cmd::WheelH && self.len == 1 {
            Some(self.payload[0] as i8)
        } else {
            None
        }
    }

    /// CONSUMER → usage
    pub fn consumer(&self) -> Option<u16> {
        if self.cmd == Cmd::Consumer && self.len == 2 {
            Some(u16::from_le_bytes([self.payload[0], self.payload[1]]))
        } else {
            None
        }
    }

    /// PONG → status（bit0 connected / bit1 encrypted）
    pub fn pong_status(&self) -> Option<u8> {
        if self.cmd == Cmd::Pong && self.len == 1 {
            Some(self.payload[0])
        } else {
            None
        }
    }

    /// NACK → (err, orig_cmd)
    pub fn nack(&self) -> Option<(u8, u8)> {
        if self.cmd == Cmd::Nack && self.len == 2 {
            Some((self.payload[0], self.payload[1]))
        } else {
            None
        }
    }
}

/// 各类 CMD 允许的 payload 长度（封闭语义，防止阶段 4/5 手搓错长度）
fn cmd_accepts_len(cmd: Cmd, len: usize) -> bool {
    match cmd {
        Cmd::KeyDown | Cmd::KeyUp => len == 2,
        Cmd::MouseMove => len == 5,
        Cmd::MouseBtn => len == 2,
        Cmd::Wheel => len == 1,
        Cmd::WheelH => len == 1,
        Cmd::Consumer => len == 2,
        Cmd::ReleaseAll | Cmd::Ping => len == 0,
        Cmd::Pong => len == 1,
        Cmd::Nack => len == 2,
    }
}

/// 编码后的一帧：`buf[..len]` 为可直接写到串口的字节
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Encoded {
    pub len: usize,
    pub buf: [u8; MAX_FRAME],
}

impl Encoded {
    pub fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// 大写空格分隔的 hex，如 `"AA 01 02 00 04 AD"`（供脚本与日志核对）
    pub fn as_hex(&self) -> String {
        let s: Vec<String> = self.as_slice().iter().map(|b| format!("{:02X}", b)).collect();
        s.join(" ")
    }
}

/// XOR(全部字节)，用于 `CHK`
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, b| acc ^ b)
}

/// 编码一帧到调用方 buffer，返回帧长（= 4 + payload.len()）
pub fn encode(cmd: Cmd, payload: &[u8], out: &mut [u8]) -> Result<usize, ProtoError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(ProtoError::PayloadTooLarge { len: payload.len() });
    }
    let need = 4 + payload.len();
    if out.len() < need {
        return Err(ProtoError::BufferTooSmall {
            need,
            have: out.len(),
        });
    }
    out[0] = SYNC;
    out[1] = cmd.to_u8();
    out[2] = payload.len() as u8;
    out[3..3 + payload.len()].copy_from_slice(payload);
    out[3 + payload.len()] = checksum(&out[..3 + payload.len()]);
    Ok(need)
}

/// 内部构造：payload 长度由各 typed 函数保证 ≤ MAX_PAYLOAD
fn build(cmd: Cmd, payload: &[u8]) -> Encoded {
    let mut buf = [0u8; MAX_FRAME];
    let len = encode(cmd, payload, &mut buf).expect("payload within MAX_FRAME");
    Encoded { len, buf }
}

// ---- 类型化构造（阶段 4/5/6 直接使用，禁止各处手搓字节）----

/// 修饰键位掩码（键盘报告 modifier 字节，与 HID 规范一致）
pub mod modifier {
    pub const LCTRL: u8 = 0x01;
    pub const LSHIFT: u8 = 0x02;
    pub const LALT: u8 = 0x04;
    pub const LGUI: u8 = 0x08;
    pub const RCTRL: u8 = 0x10;
    pub const RSHIFT: u8 = 0x20;
    pub const RALT: u8 = 0x40;
    pub const RGUI: u8 = 0x80;
}

/// 原始 KEY_DOWN：modifier 字段由调用方给出。
///
/// ⚠️ **优先用 [`key_down_plain`] / [`mod_down`]** —— 契约决策 5：modifier 是
/// **该帧涉及的修饰键掩码**，普通键帧必须 `mod=0x00`。直接给普通键帧塞上当前按住的
/// Ctrl 位，会让固件 `&=~` 在**松开普通键时把 Ctrl 一起清掉**（阶段 3.7 实测）。
pub fn key_down(modifier: u8, keycode: u8) -> Encoded {
    build(Cmd::KeyDown, &[modifier, keycode])
}

/// 原始 KEY_UP：modifier 语义同 [`key_down`]，同样优先用 [`key_up_plain`] / [`mod_up`]
pub fn key_up(modifier: u8, keycode: u8) -> Encoded {
    build(Cmd::KeyUp, &[modifier, keycode])
}

/// **普通键按下**（modifier 字段恒为 0）—— 绝大多数场景应该用这个。
///
/// Ctrl+C 序列：`mod_down(LCTRL)` → `key_down_plain(0x06)` → `key_up_plain(0x06)` → `mod_up(LCTRL)`
pub fn key_down_plain(keycode: u8) -> Encoded {
    key_down(0x00, keycode)
}

/// **普通键抬起**（modifier 字段恒为 0）
pub fn key_up_plain(keycode: u8) -> Encoded {
    key_up(0x00, keycode)
}

/// **修饰键按下**（keycode 字段为 0，只有 modifier 位）
pub fn mod_down(mask: u8) -> Encoded {
    key_down(mask, 0x00)
}

/// **修饰键抬起**（keycode 字段为 0，只有 modifier 位）
pub fn mod_up(mask: u8) -> Encoded {
    key_up(mask, 0x00)
}

pub fn mouse_move(buttons: u8, dx: i16, dy: i16) -> Encoded {
    let mut p = [0u8; 5];
    p[0] = buttons;
    p[1..3].copy_from_slice(&dx.to_le_bytes());
    p[3..5].copy_from_slice(&dy.to_le_bytes());
    build(Cmd::MouseMove, &p)
}

pub fn mouse_btn(mask: u8, pressed: bool) -> Encoded {
    build(Cmd::MouseBtn, &[mask, u8::from(pressed)])
}

pub fn wheel(delta: i8) -> Encoded {
    build(Cmd::Wheel, &[delta as u8])
}

pub fn wheel_h(delta: i8) -> Encoded {
    build(Cmd::WheelH, &[delta as u8])
}

pub fn consumer(usage: u16) -> Encoded {
    let mut p = [0u8; 2];
    p.copy_from_slice(&usage.to_le_bytes());
    build(Cmd::Consumer, &p)
}

pub fn release_all() -> Encoded {
    build(Cmd::ReleaseAll, &[])
}

pub fn ping() -> Encoded {
    build(Cmd::Ping, &[])
}

/// PONG：status = PONG_CONNECTED | PONG_ENCRYPTED
pub fn pong(status: u8) -> Encoded {
    build(Cmd::Pong, &[status])
}

/// NACK：err 取 `ERR_*`，orig_cmd 为触发错误的命令字
pub fn nack(err: u8, orig_cmd: u8) -> Encoded {
    build(Cmd::Nack, &[err, orig_cmd])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(e: &Encoded) -> String {
        e.as_hex()
    }

    // ---------- 编码 golden（与 docs/phase3.md 附 1 逐字节一致）----------

    #[test]
    fn golden_ping() {
        assert_eq!(hex(&ping()), "AA 7E 00 D4");
    }

    #[test]
    fn golden_key_down_a() {
        assert_eq!(hex(&key_down(0x00, 0x04)), "AA 01 02 00 04 AD");
    }

    #[test]
    fn golden_key_up_a() {
        assert_eq!(hex(&key_up(0x00, 0x04)), "AA 02 02 00 04 AE");
    }

    #[test]
    fn golden_key_down_lctrl() {
        assert_eq!(hex(&key_down(0x01, 0x00)), "AA 01 02 01 00 A8");
    }

    #[test]
    fn golden_combo_ctrl_c_down() {
        /* 契约决策 5：C 帧 mod=0x00，不是 0x01（带上 Ctrl 会在松 C 时把 Ctrl 清掉） */
        assert_eq!(hex(&key_down_plain(0x06)), "AA 01 02 00 06 AF");
    }

    #[test]
    fn golden_combo_ctrl_c_up() {
        assert_eq!(hex(&key_up_plain(0x06)), "AA 02 02 00 06 AC");
    }

    #[test]
    fn golden_modifier_helpers_match_raw() {
        assert_eq!(hex(&mod_down(0x01)), hex(&key_down(0x01, 0x00)));
        assert_eq!(hex(&mod_up(0x01)), hex(&key_up(0x01, 0x00)));
        assert_eq!(hex(&key_down_plain(0x06)), hex(&key_down(0x00, 0x06)));
    }

    #[test]
    fn golden_ctrl_c_full_sequence() {
        let seq = [
            hex(&mod_down(0x01)),
            hex(&key_down_plain(0x06)),
            hex(&key_up_plain(0x06)),
            hex(&mod_up(0x01)),
        ];
        assert_eq!(seq, ["AA 01 02 01 00 A8",
                         "AA 01 02 00 06 AF",
                         "AA 02 02 00 06 AC",
                         "AA 02 02 01 00 AB"]);
    }

    #[test]
    fn golden_key_up_lctrl() {
        assert_eq!(hex(&key_up(0x01, 0x00)), "AA 02 02 01 00 AB");
    }

    #[test]
    fn golden_mouse_move_dx10() {
        assert_eq!(hex(&mouse_move(0, 10, 0)), "AA 03 05 00 0A 00 00 00 A6");
    }

    #[test]
    fn golden_mouse_btn_down() {
        assert_eq!(hex(&mouse_btn(0x01, true)), "AA 04 02 01 01 AC");
    }

    #[test]
    fn golden_mouse_btn_up() {
        assert_eq!(hex(&mouse_btn(0x01, false)), "AA 04 02 01 00 AD");
    }

    #[test]
    fn golden_wheel_plus1() {
        assert_eq!(hex(&wheel(1)), "AA 05 01 01 AF");
    }

    #[test]
    fn golden_wheel_h_plus1() {
        assert_eq!(hex(&wheel_h(1)), "AA 08 01 01 A2");
    }

    #[test]
    fn golden_consumer_play_pause() {
        assert_eq!(hex(&consumer(0x00CD)), "AA 06 02 CD 00 63");
    }

    #[test]
    fn golden_release_all() {
        assert_eq!(hex(&release_all()), "AA 07 00 AD");
    }

    #[test]
    fn golden_pong_connected_encrypted() {
        assert_eq!(hex(&pong(PONG_CONNECTED | PONG_ENCRYPTED)), "AA 7F 01 03 D7");
    }

    #[test]
    fn golden_pong_idle() {
        assert_eq!(hex(&pong(0)), "AA 7F 01 00 D4");
    }

    #[test]
    fn golden_nack_bad_chksum_for_move() {
        assert_eq!(
            hex(&nack(ERR_BAD_CHKSUM, CMD_MOUSE_MOVE)),
            "AA 7C 02 02 03 D5"
        );
    }

    #[test]
    fn golden_nack_unknown_cmd() {
        assert_eq!(hex(&nack(ERR_UNKNOWN_CMD, 0x99)), "AA 7C 02 01 99 4C");
    }

    // ---------- 编码结构 ----------

    #[test]
    fn encode_writes_frame_header() {
        let e = key_down(0x02, 0x05);
        let s = e.as_slice();
        assert_eq!(s[0], SYNC);
        assert_eq!(s[1], CMD_KEY_DOWN);
        assert_eq!(s[2], 2);
        assert_eq!(&s[3..5], &[0x02, 0x05]);
        assert_eq!(s[5], checksum(&s[..5]));
        assert_eq!(e.len, 6);
    }

    #[test]
    fn encode_empty_payload_frame_len_is_4() {
        assert_eq!(ping().len, 4);
        assert_eq!(release_all().len, 4);
    }

    #[test]
    fn encode_checksum_covers_sync_cmd_and_len() {
        // CHK 必须含 0xAA/CMD/LEN：改动任一字节都会导致整体 XOR 变化
        let e = mouse_move(0, 1, 1);
        assert_eq!(checksum(e.as_slice()), 0); // 整帧（含 CHK）XOR 必为 0
    }

    #[test]
    fn encode_rejects_payload_too_large() {
        let mut out = [0u8; MAX_FRAME];
        assert_eq!(
            encode(Cmd::Ping, &[0u8; MAX_PAYLOAD + 1], &mut out),
            Err(ProtoError::PayloadTooLarge { len: MAX_PAYLOAD + 1 })
        );
    }

    #[test]
    fn encode_rejects_buffer_too_small() {
        let mut out = [0u8; 5];
        assert_eq!(
            encode(Cmd::KeyUp, &[1, 2], &mut out),
            Err(ProtoError::BufferTooSmall { need: 6, have: 5 })
        );
    }

    // ---------- 边界值（含跨零、极值、小端） ----------

    #[test]
    fn boundary_mouse_move_extremes() {
        let e = mouse_move(0, i16::MAX, i16::MIN);
        // payload 布局：buttons | dx(LE) | dy(LE)
        assert_eq!(&e.as_slice()[3..8], &[0x00, 0xFF, 0x7F, 0x00, 0x80]);
        let f = decode_one(&e);
        assert_eq!(f.mouse_move(), Some((0, 32767, -32768)));
    }

    #[test]
    fn boundary_wheel_extremes() {
        let f = decode_one(&wheel(-128));
        assert_eq!(f.wheel(), Some(-128));
        let f = decode_one(&wheel(127));
        assert_eq!(f.wheel(), Some(127));
    }

    #[test]
    fn boundary_consumer_extremes() {
        let f = decode_one(&consumer(0xFFFF));
        assert_eq!(f.consumer(), Some(0xFFFF));
        let f = decode_one(&consumer(0x0000));
        assert_eq!(f.consumer(), Some(0x0000));
    }

    #[test]
    fn boundary_modifier_all_bits() {
        let f = decode_one(&key_down(0xFF, 0x65));
        assert_eq!(f.key(), Some((0xFF, 0x65)));
    }

    // ---------- 往返 ----------

    #[test]
    fn roundtrip_all_cmds() {
        let cases: [Encoded; 8] = [
            key_down(0, 0x04),
            key_up(0, 0x04),
            mouse_move(0x03, -1, 1),
            mouse_btn(0x04, true),
            wheel(-1),
            consumer(0x00CD),
            release_all(),
            ping(),
        ];
        for e in cases {
            let f = decode_one(&e);
            assert_eq!(f.cmd.to_u8(), e.as_slice()[1]);
            assert_eq!(f.payload_slice(), &e.as_slice()[3..e.len - 1]);
        }
    }

    #[test]
    fn roundtrip_typed_accessors() {
        let f = decode_one(&mouse_move(0x02, 300, -300));
        assert_eq!(f.mouse_move(), Some((0x02, 300, -300)));
        let f = decode_one(&mouse_btn(0x02, false));
        assert_eq!(f.mouse_btn(), Some((0x02, false)));
        let f = decode_one(&key_up(0x01, 0x06));
        assert_eq!(f.key(), Some((0x01, 0x06)));
        let f = decode_one(&pong(PONG_CONNECTED));
        assert_eq!(f.pong_status(), Some(PONG_CONNECTED));
        let f = decode_one(&nack(ERR_KBD_FULL, CMD_KEY_DOWN));
        assert_eq!(f.nack(), Some((ERR_KBD_FULL, CMD_KEY_DOWN)));
    }

    #[test]
    fn frame_new_rejects_wrong_payload_len() {
        assert!(Frame::new(Cmd::KeyDown, &[1]).is_err());
        assert!(Frame::new(Cmd::Ping, &[1]).is_err());
        assert!(Frame::new(Cmd::MouseMove, &[0u8; 4]).is_err());
        assert!(Frame::new(Cmd::KeyDown, &[1, 2]).is_ok());
    }

    // ---------- 字符串 hex（脚本互操作） ----------

    #[test]
    fn hex_format_uppercase_space_separated() {
        assert_eq!(key_down(0, 0x04).as_hex(), "AA 01 02 00 04 AD");
    }

    /// 测试辅助：把一整帧喂给 Decoder 并取出唯一结果
    fn decode_one(e: &Encoded) -> Frame {
        let mut d = Decoder::new();
        let mut out = None;
        for b in e.as_slice() {
            if let Some(f) = d.push(*b).expect("valid frame") {
                out = Some(f);
            }
        }
        out.expect("frame decoded")
    }
}
