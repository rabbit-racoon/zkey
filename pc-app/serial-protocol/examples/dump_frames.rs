//! 打印各类帧的 golden 字节（**单一事实来源的输出口**）
//!
//! 用法：
//!   cargo run -p serial-protocol --example dump_frames
//!
//! 用途：把输出直接粘进 `firmware/send_frame.py --hex "..."` 做设备侧验证（阶段 3.7），
//! 保证「发给固件的字节」与「单测里验证过的字节」是同一份。

use serial_protocol::{
    consumer, key_down_plain, key_up_plain, mod_down, mod_up, mouse_btn, mouse_move, nack, ping,
    pong, release_all, wheel, CMD_KEY_DOWN, CMD_MOUSE_MOVE, ERR_BAD_CHKSUM, ERR_KBD_FULL,
    ERR_UNKNOWN_CMD, PONG_CONNECTED, PONG_ENCRYPTED,
};

fn main() {
    let rows: Vec<(&str, String)> = vec![
        ("PING", ping().as_hex()),
        ("KEY_DOWN A", key_down_plain(0x04).as_hex()),
        ("KEY_UP A", key_up_plain(0x04).as_hex()),
        // Ctrl+C 序列：修饰键只在自己那两帧出现，C 帧 mod=0x00（契约决策 5）
        ("KEY_DOWN LCtrl", mod_down(0x01).as_hex()),
        ("KEY_DOWN C (Ctrl held)", key_down_plain(0x06).as_hex()),
        ("KEY_UP C (Ctrl held)", key_up_plain(0x06).as_hex()),
        ("KEY_UP LCtrl", mod_up(0x01).as_hex()),
        ("MOUSE_MOVE dx=+10", mouse_move(0, 10, 0).as_hex()),
        ("MOUSE_BTN L down", mouse_btn(0x01, true).as_hex()),
        ("MOUSE_BTN L up", mouse_btn(0x01, false).as_hex()),
        ("WHEEL +1", wheel(1).as_hex()),
        ("CONSUMER Play/Pause", consumer(0x00CD).as_hex()),
        ("RELEASE_ALL", release_all().as_hex()),
        ("PONG status=0x03", pong(PONG_CONNECTED | PONG_ENCRYPTED).as_hex()),
        ("PONG status=0x00", pong(0).as_hex()),
        (
            "NACK BAD_CHKSUM for MOUSE_MOVE",
            nack(ERR_BAD_CHKSUM, CMD_MOUSE_MOVE).as_hex(),
        ),
        ("NACK UNKNOWN_CMD for 0x99", nack(ERR_UNKNOWN_CMD, 0x99).as_hex()),
        ("NACK KBD_FULL for KEY_DOWN", nack(ERR_KBD_FULL, CMD_KEY_DOWN).as_hex()),
        ("CONSUMER raw usage 0x0000", consumer(0x0000).as_hex()),
    ];

    println!("serial-protocol golden frames (frame = AA|CMD|LEN|PAYLOAD|CHK)");
    println!("--------------------------------------------------------------");
    for (name, hx) in &rows {
        println!("{:32} {}", name, hx);
    }
    println!("--------------------------------------------------------------");
    println!("total: {} frames", rows.len());
}
