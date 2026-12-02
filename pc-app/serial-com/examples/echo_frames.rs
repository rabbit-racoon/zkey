//! 打开目标 ESP32-C3，周期发 PING 并把收到的上行帧（PONG / NACK）经 `ComLink` 解码打印。
//!
//! 手动 harness，不进 CI。先关 `idf.py monitor` 再跑。
//!
//! ```bash
//! cargo run -p serial-com --example echo_frames
//! cargo run -p serial-com --example echo_frames -- --baud 460800 --port COM3
//! ```
//! 期望：持续打印 `上行事件: BleLink { connected: _, encrypted: _ }`（PING→PONG round-trip）。
//! - 未连手机：PONG status=0x00 → `BleLink { connected: false, encrypted: false }`
//! - 已连已加密手机：PONG status=0x03 → `BleLink { connected: true, encrypted: true }`

use serial_com::link::{ComLink, FrameSink};
use serial_com::port::{open_named, open_target, SerialPortWriter, DEFAULT_BAUD, READ_TIMEOUT_MS};
use serial_protocol::ping;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

fn main() {
    // 简易参数解析（避免引入 clap 依赖）
    let args: Vec<String> = std::env::args().collect();
    let mut baud = DEFAULT_BAUD;
    let mut port_arg: Option<String> = None;
    let mut require_pid = Some(0x1001u16);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--baud" => {
                baud = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_BAUD);
                i += 2;
            }
            "--port" => {
                port_arg = args.get(i + 1).cloned();
                i += 2;
            }
            "--pid" => {
                require_pid = args
                    .get(i + 1)
                    .and_then(|s| u16::from_str_radix(s.trim_start_matches("0x"), 16).ok());
                i += 2;
            }
            _ => i += 1,
        }
    }

    let boxed = match &port_arg {
        Some(name) => open_named(name, baud),
        None => open_target(baud, require_pid),
    };
    let boxed = match boxed {
        Ok(p) => p,
        Err(e) => {
            eprintln!("打开目标端口失败: {e}\n（提示：先关 idf.py monitor；确认 ESP32-C3 已接入 COM3）");
            std::process::exit(1);
        }
    };

    println!(
        "已打开端口 {}（baud={}, read_timeout={}ms）。Ctrl+C 退出。",
        boxed.name().unwrap_or_else(|| "?".to_string()),
        baud,
        READ_TIMEOUT_MS
    );

    let mut writer = SerialPortWriter::new(boxed);
    let mut link = ComLink::new();
    let mut buf = [0u8; 64];
    let ping_interval = Duration::from_millis(2000);
    let mut last_ping = Instant::now();

    loop {
        // 周期发 PING（副作用与 5.4 的计时看门狗解耦：本 harness 只发，不判死）
        if last_ping.elapsed() >= ping_interval {
            link.write_frame(&mut writer, &ping());
            writer.flush();
            last_ping = Instant::now();
        }

        match writer.read(&mut buf) {
            Ok(n) if n > 0 => {
                for ev in link.feed(&buf[..n]) {
                    println!("上行事件: {ev:?}");
                }
            }
            Ok(_) => { /* 无数据（部分平台超时返回 Ok(0)）*/ }
            Err(ref e) if e.kind() == ErrorKind::TimedOut => { /* 轮询继续 */ }
            Err(e) => {
                eprintln!("读错误（链路可能断开）: {e}");
                break;
            }
        }
    }
}
