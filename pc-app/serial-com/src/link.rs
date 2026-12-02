//! 字节→事件解码桥接 + 帧写出（阶段 5.3）—— **纯函数核心**。
//!
//! 把串口收到的字节流喂进 [`serial_protocol::Decoder`]，把解出的 **PONG / NACK** 翻译成
//! 上层语义；同时定义「帧写出」抽象 [`FrameSink`]，使字节正确性可单测。本步直接兑现
//! `docs/phase4.md` 附 4「Decoder 解 PONG/NACK」「PONG status → `Event::BleLink`」。
//!
//! ## 关键不变量（红线）
//!
//! - **`ComLink::feed` 吞掉 `Decoder` 的错误、不向上抛**：与 `serial-protocol` 设计一致——
//!   `Decoder::push` 遇坏帧/未知 CMD 返回 `Err` 但已自恢复（只丢 1 字节）。`feed` 吞掉错误、
//!   不中断后续字节，避免「偶发坏帧导致后面真帧全丢」（表现为「手机偶发卡键」）。
//! - `to_state_event()` 只放行 `BleLink`：`Nack` 与 `Unexpected` 不进 `state-machine`（那里
//!   没有对应变体）。NACK 的处理权在编排层（阶段 7），本层只透传。

use serial_protocol::{Decoder, Encoded, Frame, Cmd};
use state_machine::Event;

/// 写出抽象：把「写到哪里」与「写什么」解耦，使帧字节正确性可单测（注入 `VecSink`）。
pub trait FrameSink {
    /// 写入一批字节（已经是 `Encoded.as_slice()` 的完整帧）。
    fn write(&mut self, bytes: &[u8]);
    /// 刷新（默认空；真实串口可覆盖）。写出正确性不依赖 flush，故默认无操作。
    fn flush(&mut self) {}
}

/// 测试用 Sink：把字节收集进 `Vec`，供断言。
#[derive(Default)]
pub struct VecSink {
    pub bytes: Vec<u8>,
}

impl VecSink {
    pub fn new() -> Self {
        VecSink { bytes: Vec::new() }
    }
}

impl FrameSink for VecSink {
    fn write(&mut self, b: &[u8]) {
        self.bytes.extend_from_slice(b);
    }
}

/// 上行事件（本 crate 对外的语义层）。
///
/// PONG/NACK 之外的设备帧（理论上设备不应主动发 KEY_DOWN 等）归类为 `Unexpected`，供诊断。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkEvent {
    /// PONG 解出：BLE 连接状态变化。可经 [`LinkEvent::to_state_event`] 直接映射成
    /// `state_machine::Event::BleLink`。
    BleLink { connected: bool, encrypted: bool },
    /// NACK 解出：`err` 取 `ERR_*` 常量，`orig_cmd` 为触发命令。
    /// 编排层（阶段 7）见 `KBD_FULL(0x05)` → `Translator::reset()` + 发 `RELEASE_ALL`。
    Nack { err: u8, orig_cmd: u8 },
    /// 设备发来了 PC 不该收到的帧（如设备误回 KEY_DOWN）——诊断用。
    Unexpected { cmd: u8 },
}

impl LinkEvent {
    /// 仅 `BleLink` 能直接转成 `state_machine::Event`；其余返回 `None`。
    ///
    /// 这是刻意设计：NACK / Unexpected 的处理权在编排层（阶段 7），本层只透传，
    /// 不污染 `state-machine` 的纯逻辑（那里没有对应变体）。
    pub fn to_state_event(self) -> Option<Event> {
        match self {
            LinkEvent::BleLink { connected, encrypted } => {
                Some(Event::BleLink { connected, encrypted })
            }
            _ => None,
        }
    }
}

/// 解码桥接器：持有 [`Decoder`]，把原始字节流翻译成 [`LinkEvent`] 序列。
#[derive(Default)]
pub struct ComLink {
    decoder: Decoder,
    /// 坏帧/未知 CMD 计数（诊断用；吞错误但不中断链路）。
    dropped: u64,
}

impl ComLink {
    pub const fn new() -> Self {
        ComLink {
            decoder: Decoder::new(),
            dropped: 0,
        }
    }

    /// 坏帧计数（诊断）。
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// 喂入一批原始字节，返回本次解出的所有上行事件。
    ///
    /// ⚠️ **吞掉 `Decoder` 错误、不向上抛**：坏帧/未知 CMD 只让 `dropped` 自增，
    /// 后续字节继续喂入（`Decoder` 已自恢复回到 WAIT_SYNC）。这保证「偶发坏帧不会
    /// 吃掉紧随其后的真帧」——核心不变量，源自 `serial-protocol` 的契约决策 2。
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LinkEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            match self.decoder.push(b) {
                Ok(Some(f)) => {
                    if let Some(e) = Self::frame_to_event(f) {
                        out.push(e);
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    // 坏帧/未知 CMD：只记诊断计数，不向上抛（抗噪自恢复）。
                    self.dropped += 1;
                }
            }
        }
        out
    }

    /// 把一帧映射成上行事件；无法识别语义的帧返回 `None`（理论不会发生，因 Cmd 已封闭）。
    fn frame_to_event(f: Frame) -> Option<LinkEvent> {
        match f.cmd {
            Cmd::Pong => {
                let s = f.pong_status()?;
                Some(LinkEvent::BleLink {
                    connected: s & serial_protocol::PONG_CONNECTED != 0,
                    encrypted: s & serial_protocol::PONG_ENCRYPTED != 0,
                })
            }
            Cmd::Nack => {
                let (err, orig) = f.nack()?;
                Some(LinkEvent::Nack { err, orig_cmd: orig })
            }
            other => Some(LinkEvent::Unexpected {
                cmd: other.to_u8(),
            }),
        }
    }

    /// 写出一个下行帧（经 `FrameSink`，测试可注入 `VecSink`）。
    ///
    /// 注意：写出与解码完全解耦——本方法签名是 `&self`，不触碰内部 `Decoder`，
    /// 因此调用它绝不会改变后续 `feed` 的解码状态（见测试 `write_frame_does_not_pollute_decoder`）。
    pub fn write_frame<S: FrameSink>(&self, sink: &mut S, frame: &Encoded) {
        sink.write(frame.as_slice());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_protocol::{pong, ping, nack, CMD_KEY_DOWN, CMD_MOUSE_MOVE, ERR_BAD_CHKSUM, ERR_KBD_FULL};

    // ---------- PONG 解析 ----------

    #[test]
    fn pong_connected_encrypted() {
        // AA 7F 01 03 D7
        let mut link = ComLink::new();
        let evs = link.feed(pong(serial_protocol::PONG_CONNECTED | serial_protocol::PONG_ENCRYPTED).as_slice());
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: true, encrypted: true }]);
    }

    #[test]
    fn pong_not_connected() {
        // AA 7F 01 00 D4
        let mut link = ComLink::new();
        let evs = link.feed(pong(0).as_slice());
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: false, encrypted: false }]);
    }

    #[test]
    fn pong_only_encrypted() {
        // status=0x02（bit1=encrypted, bit0=0）→ 边界：connected=false, encrypted=true
        // AA 7F 01 02 D6
        let mut link = ComLink::new();
        let evs = link.feed(pong(0x02).as_slice());
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: false, encrypted: true }]);
    }

    // ---------- NACK 解析 ----------

    #[test]
    fn nack_kbd_full() {
        // AA 7C 02 05 01 D0 → err=0x05(KBD_FULL), orig_cmd=0x01(KEY_DOWN)
        let mut link = ComLink::new();
        let evs = link.feed(nack(ERR_KBD_FULL, CMD_KEY_DOWN).as_slice());
        assert_eq!(evs, vec![LinkEvent::Nack { err: ERR_KBD_FULL, orig_cmd: CMD_KEY_DOWN }]);
    }

    #[test]
    fn nack_bad_checksum() {
        // AA 7C 02 02 03 D5 → err=0x02(BAD_CHKSUM), orig_cmd=0x03(MOUSE_MOVE)
        let mut link = ComLink::new();
        let evs = link.feed(nack(ERR_BAD_CHKSUM, CMD_MOUSE_MOVE).as_slice());
        assert_eq!(evs, vec![LinkEvent::Nack { err: ERR_BAD_CHKSUM, orig_cmd: CMD_MOUSE_MOVE }]);
    }

    // ---------- 噪声（日志文本混入） ----------

    #[test]
    fn noise_then_pong() {
        // 前缀插 ESP 日志文本 → 仍能解出后续 PONG（复用 Decoder 抗噪能力）
        let mut link = ComLink::new();
        let mut bytes = b"I (123) SERIAL: recv 'h'\r\n".to_vec();
        bytes.extend_from_slice(pong(0).as_slice());
        let evs = link.feed(&bytes);
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: false, encrypted: false }]);
    }

    // ---------- 粘包 ----------

    #[test]
    fn sticky_two_pongs() {
        // 两个 PONG 连发 → 两个 BleLink
        let mut link = ComLink::new();
        let mut bytes = pong(0).as_slice().to_vec();
        bytes.extend_from_slice(pong(serial_protocol::PONG_CONNECTED | serial_protocol::PONG_ENCRYPTED).as_slice());
        let evs = link.feed(&bytes);
        assert_eq!(
            evs,
            vec![
                LinkEvent::BleLink { connected: false, encrypted: false },
                LinkEvent::BleLink { connected: true, encrypted: true },
            ]
        );
    }

    // ---------- 截断 ----------

    #[test]
    fn truncated_then_complete_pong() {
        // 只喂 PONG 前 3 字节 → 空；补齐后解出
        let mut link = ComLink::new();
        let full = pong(0).as_slice().to_vec();
        let evs1 = link.feed(&full[..3]);
        assert!(evs1.is_empty());
        let evs2 = link.feed(&full[3..]);
        assert_eq!(evs2, vec![LinkEvent::BleLink { connected: false, encrypted: false }]);
    }

    // ---------- 坏校验自恢复 ----------

    #[test]
    fn bad_checksum_recovers_with_good_pong() {
        // 破坏 PONG 的 CHK → 空；紧接着一个好 PONG 仍解出（自恢复）
        let mut bad = pong(0).as_slice().to_vec();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF; // 破坏 CHK
        let good = pong(serial_protocol::PONG_CONNECTED | serial_protocol::PONG_ENCRYPTED);

        let mut link = ComLink::new();
        let evs1 = link.feed(&bad);
        assert!(evs1.is_empty(), "坏帧不应产出事件");
        assert!(link.dropped() >= 1, "坏帧应被计数");
        let evs2 = link.feed(good.as_slice());
        assert_eq!(evs2, vec![LinkEvent::BleLink { connected: true, encrypted: true }]);
    }

    // ---------- 设备误发 KEY_DOWN ----------

    #[test]
    fn unexpected_key_down_from_device() {
        // AA 01 02 00 04 AD（KEY_DOWN 帧，设备不应发）→ Unexpected{cmd=0x01}
        let mut link = ComLink::new();
        let evs = link.feed(&[0xAA, CMD_KEY_DOWN, 0x02, 0x00, 0x04, 0xAD]);
        assert_eq!(evs, vec![LinkEvent::Unexpected { cmd: CMD_KEY_DOWN }]);
    }

    // ---------- 帧写出字节正确性 ----------

    #[test]
    fn write_frame_ping_bytes() {
        // write_frame(ping()) → bytes == AA 7E 00 D4
        let link = ComLink::new();
        let mut sink = VecSink::new();
        link.write_frame(&mut sink, &ping());
        assert_eq!(sink.bytes, vec![0xAA, 0x7E, 0x00, 0xD4]);
        assert_eq!(ping().as_hex(), "AA 7E 00 D4");
    }

    #[test]
    fn write_frame_pong_bytes() {
        // write_frame(pong(3)) → bytes == AA 7F 01 03 D7
        let link = ComLink::new();
        let mut sink = VecSink::new();
        link.write_frame(&mut sink, &pong(serial_protocol::PONG_CONNECTED | serial_protocol::PONG_ENCRYPTED));
        assert_eq!(sink.bytes, vec![0xAA, 0x7F, 0x01, 0x03, 0xD7]);
    }

    // ---------- 写出不污染解码状态 ----------

    #[test]
    fn write_frame_does_not_pollute_decoder() {
        // write_frame 是 &self，绝不碰内部 Decoder；调用它后 feed 仍正常解出 PONG
        let link = ComLink::new();
        let mut sink = VecSink::new();
        link.write_frame(&mut sink, &ping()); // 写出 PING
        assert_eq!(sink.bytes, vec![0xAA, 0x7E, 0x00, 0xD4]);

        let mut link = link; // 仍可变借用（Copy/复用）
        let evs = link.feed(pong(0).as_slice());
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: false, encrypted: false }]);
        assert_eq!(link.dropped(), 0);
    }

    // ---------- feed 吞掉未知 CMD 错误 ----------

    #[test]
    fn feed_swallows_unknown_cmd_error() {
        // 0xAA 0x99（未知 CMD）→ Err 被吞，不抛、不产出事件；后续真帧仍解出
        let mut link = ComLink::new();
        let mut bytes = vec![0xAA, 0x99];
        bytes.extend_from_slice(pong(0).as_slice());
        let evs = link.feed(&bytes);
        assert_eq!(evs, vec![LinkEvent::BleLink { connected: false, encrypted: false }]);
        assert!(link.dropped() >= 1);
    }

    // ---------- to_state_event 只放行 BleLink ----------

    #[test]
    fn to_state_event_only_ble_link() {
        assert_eq!(
            LinkEvent::BleLink { connected: true, encrypted: false }.to_state_event(),
            Some(Event::BleLink { connected: true, encrypted: false })
        );
        assert_eq!(LinkEvent::Nack { err: 1, orig_cmd: 2 }.to_state_event(), None);
        assert_eq!(LinkEvent::Unexpected { cmd: 0x01 }.to_state_event(), None);
    }
}
