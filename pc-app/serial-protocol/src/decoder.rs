//! 流式帧解码器（与固件侧 `cdc_rx.c` 状态机同构）
//!
//! 设计要点（见 `lib.rs` 顶部契约）：
//! - 逐字节 `push`，天然支持粘包、截断、以及**日志文本混在二进制里**的场景；
//! - 校验失败 / 长度非法 / 未知 CMD 时**只丢弃 1 字节并回到 WAIT_SYNC**，绝不丢弃整段缓冲；
//! - 未知 CMD 在收到该字节的瞬间即报错（早判，抗噪更快）。

use crate::{Cmd, Frame, ProtoError, MAX_PAYLOAD, SYNC};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Sync,
    Cmd,
    Len,
    Payload,
    Chk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Decoder {
    state: State,
    cmd: Cmd,
    len: usize,
    idx: usize,
    chk: u8,
    payload: [u8; MAX_PAYLOAD],
}

impl Decoder {
    pub const fn new() -> Self {
        Decoder {
            state: State::Sync,
            cmd: Cmd::Ping,
            len: 0,
            idx: 0,
            chk: 0,
            payload: [0u8; MAX_PAYLOAD],
        }
    }

    /// 丢弃半成品，回到 WAIT_SYNC（外部在处理错误后可选调用）
    pub fn reset(&mut self) {
        self.state = State::Sync;
        self.len = 0;
        self.idx = 0;
        self.chk = 0;
    }

    /// 喂入 1 字节；返回 `Ok(Some(frame))` 表示解出一帧，`Ok(None)` 表示还需更多字节
    pub fn push(&mut self, b: u8) -> Result<Option<Frame>, ProtoError> {
        match self.state {
            State::Sync => {
                if b == SYNC {
                    self.chk = SYNC; // CHK 含 sync，起算点
                    self.state = State::Cmd;
                }
                // 非 sync 字节（如 ESP_LOG 文本）直接忽略
                Ok(None)
            }
            State::Cmd => match Cmd::from_u8(b) {
                Some(c) => {
                    self.cmd = c;
                    self.chk ^= b;
                    self.state = State::Len;
                    Ok(None)
                }
                None => {
                    self.reset();
                    Err(ProtoError::UnknownCmd(b))
                }
            },
            State::Len => {
                if b as usize > MAX_PAYLOAD {
                    self.reset();
                    return Err(ProtoError::LenTooLong { len: b });
                }
                self.len = b as usize;
                self.idx = 0;
                self.chk ^= b;
                self.state = if self.len == 0 {
                    State::Chk
                } else {
                    State::Payload
                };
                Ok(None)
            }
            State::Payload => {
                self.payload[self.idx] = b;
                self.idx += 1;
                self.chk ^= b;
                if self.idx >= self.len {
                    self.state = State::Chk;
                }
                Ok(None)
            }
            State::Chk => {
                // 整帧 XOR（含 CHK）为 0 ⟺ 校验通过，与 encode 侧互为验证
                let ok = b == self.chk;
                let frame = if ok {
                    Some(Frame {
                        cmd: self.cmd,
                        len: self.len,
                        payload: self.payload,
                    })
                } else {
                    None
                };
                self.reset();
                if ok {
                    Ok(frame)
                } else {
                    Err(ProtoError::BadChecksum)
                }
            }
        }
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{consumer, key_down, key_up, mouse_btn, mouse_move, ping, release_all, wheel};

    /// 逐字节喂入，收集所有非 None 结果
    fn feed(d: &mut Decoder, bytes: &[u8]) -> Vec<Result<Option<Frame>, ProtoError>> {
        bytes.iter().map(|b| d.push(*b)).collect()
    }

    /// 取回所有成功解出的帧（错误项被忽略，用于验证「坏帧之后仍能恢复」）
    fn ok_frames(res: Vec<Result<Option<Frame>, ProtoError>>) -> Vec<Frame> {
        res.into_iter().filter_map(|r| r.ok().flatten()).collect()
    }

    fn concat(parts: &[&[u8]]) -> Vec<u8> {
        parts.iter().flat_map(|p| p.iter().copied()).collect()
    }

    // ---------- 粘包 ----------

    #[test]
    fn two_frames_stuck_together() {
        let a = key_down(0, 0x04);
        let b = key_up(0, 0x04);
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, &concat(&[a.as_slice(), b.as_slice()])));
        assert_eq!(fs.len(), 2);
        assert_eq!(fs[0].cmd, Cmd::KeyDown);
        assert_eq!(fs[1].cmd, Cmd::KeyUp);
    }

    #[test]
    fn three_frames_stuck_together_keep_order() {
        let a = key_down(0, 0x04);
        let b = key_up(0, 0x04);
        let c = mouse_move(0, 10, 0);
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, &concat(&[a.as_slice(), b.as_slice(), c.as_slice()])));
        assert_eq!(fs.len(), 3);
        assert_eq!(fs[0].key(), Some((0, 0x04)));
        assert_eq!(fs[1].key(), Some((0, 0x04)));
        assert_eq!(fs[2].mouse_move(), Some((0, 10, 0)));
    }

    // ---------- 噪声（日志文本混入） ----------

    #[test]
    fn noise_prefix_then_frame() {
        let f = key_down(0, 0x04);
        let mut bytes = b"I (123) SERIAL_TEST: recv 'h'".to_vec();
        bytes.extend_from_slice(f.as_slice());
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, &bytes));
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].key(), Some((0, 0x04)));
    }

    #[test]
    fn stray_sync_bytes_do_not_eat_the_real_frame() {
        // 0xAA 0xAA 前缀：只丢 1 字节重扫，后续真帧仍要解出
        let f = ping();
        let mut bytes = vec![0xAA, 0xAA];
        bytes.extend_from_slice(f.as_slice());
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, &bytes));
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].cmd, Cmd::Ping);
    }

    // ---------- 坏帧与自恢复 ----------

    #[test]
    fn bad_checksum_reports_error() {
        let mut f = key_down(0, 0x04).as_slice().to_vec();
        let last = f.len() - 1;
        f[last] ^= 0xFF; // 破坏 CHK
        let mut d = Decoder::new();
        let res = feed(&mut d, &f);
        assert_eq!(res.last().unwrap(), &Err(ProtoError::BadChecksum));
    }

    #[test]
    fn recovers_after_bad_checksum() {
        let mut bad = key_down(0, 0x04).as_slice().to_vec();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        let good = key_up(0, 0x04);
        let mut bytes = bad;
        bytes.extend_from_slice(good.as_slice());
        let mut d = Decoder::new();
        let res = feed(&mut d, &bytes);
        // 8.6：clippy `manual_contains` —— 直接 contains，省一次手写闭包。
        assert!(res.contains(&Err(ProtoError::BadChecksum)));
        let fs = ok_frames(res);
        assert_eq!(fs.len(), 1, "坏帧之后的真帧必须仍能解出");
        assert_eq!(fs[0].cmd, Cmd::KeyUp);
    }

    #[test]
    fn len_too_long_reports_error_and_recovers() {
        let mut bytes = vec![0xAA, 0x01, 0x09];
        bytes.extend_from_slice(ping().as_slice());
        let mut d = Decoder::new();
        let res = feed(&mut d, &bytes);
        assert!(res.contains(&Err(ProtoError::LenTooLong { len: 0x09 })));
        assert_eq!(ok_frames(res).len(), 1);
    }

    #[test]
    fn unknown_cmd_reports_error_and_recovers() {
        let mut bytes = vec![0xAA, 0x99];
        bytes.extend_from_slice(release_all().as_slice());
        let mut d = Decoder::new();
        let res = feed(&mut d, &bytes);
        assert!(res.contains(&Err(ProtoError::UnknownCmd(0x99))));
        assert_eq!(ok_frames(res).len(), 1);
    }

    // ---------- 截断 ----------

    #[test]
    fn partial_frame_yields_none_until_chk() {
        let f = mouse_move(0, 10, 0);
        let s = f.as_slice();
        let mut d = Decoder::new();
        for b in &s[..s.len() - 1] {
            assert_eq!(d.push(*b), Ok(None));
        }
        assert_eq!(d.push(s[s.len() - 1]), Ok(Some(Frame {
            cmd: Cmd::MouseMove,
            len: 5,
            payload: [0, 10, 0, 0, 0, 0, 0, 0],
        })));
    }

    #[test]
    fn state_survives_across_calls() {
        // 分两次 push（模拟串口 read 分块到达）
        let f = wheel(1);
        let s = f.as_slice();
        let mut d = Decoder::new();
        for b in &s[..2] {
            assert!(d.push(*b).unwrap().is_none());
        }
        let fs = ok_frames(feed(&mut d, &s[2..]));
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].wheel(), Some(1));
    }

    #[test]
    fn reset_clears_partial_state() {
        let f = mouse_move(0, 1, 1);
        let mut d = Decoder::new();
        feed(&mut d, &f.as_slice()[..5]);
        d.reset();
        // reset 后重新完整喂一帧应正常解出
        let fs = ok_frames(feed(&mut d, f.as_slice()));
        assert_eq!(fs.len(), 1);
    }

    // ---------- payload 含 0xAA（不做转义的关键验证） ----------

    #[test]
    fn payload_containing_sync_byte_decodes() {
        // dx=170 → 低字节 0xAA；靠 LEN 定位而非扫描 sync
        let f = mouse_move(0, 170, 0);
        assert!(f.as_slice()[4..9].contains(&0xAA));
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, f.as_slice()));
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].mouse_move(), Some((0, 170, 0)));
    }

    #[test]
    fn payload_containing_sync_byte_in_chk_position() {
        // dy=-86 → 0xAA；同时验证粘包下帧边界不被误判
        let a = mouse_move(0, 0, -86);
        let b = consumer(0x00CD);
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, &concat(&[a.as_slice(), b.as_slice()])));
        assert_eq!(fs.len(), 2);
        assert_eq!(fs[0].mouse_move(), Some((0, 0, -86)));
        assert_eq!(fs[1].consumer(), Some(0x00CD));
    }

    // ---------- 其它 ----------

    #[test]
    fn empty_payload_frames_decode() {
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, ping().as_slice()));
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].len, 0);
        assert_eq!(fs[0].payload_slice(), &[] as &[u8]);
    }

    #[test]
    fn short_payload_is_zero_padded() {
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, wheel(1).as_slice()));
        assert_eq!(fs[0].len, 1);
        assert_eq!(fs[0].payload_slice(), &[0x01]);
        assert_eq!(fs[0].payload[1..], [0u8; 7]);
    }

    #[test]
    fn mouse_btn_roundtrip_in_stream() {
        let mut d = Decoder::new();
        let fs = ok_frames(feed(&mut d, mouse_btn(0x02, true).as_slice()));
        assert_eq!(fs[0].mouse_btn(), Some((0x02, true)));
    }

    #[test]
    fn default_equals_new() {
        assert_eq!(Decoder::default(), Decoder::new());
    }
}
