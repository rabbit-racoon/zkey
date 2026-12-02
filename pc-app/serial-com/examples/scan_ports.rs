//! 枚举并列出全部 COM 口，标注本项目的目标设备（VID=0x303A 的 ESP32-C3）。
//!
//! 手动 harness，不进 CI。先关 `idf.py monitor` 再跑。
//!
//! ```bash
//! cargo run -p serial-com --example scan_ports
//! ```
//! 期望：COM3 被标 `[TARGET]`（VID=303A PID=1001）。

use serial_com::filter;
use serialport::{available_ports, SerialPortType};

fn main() {
    let ports = match available_ports() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("枚举串口失败: {e}");
            std::process::exit(1);
        }
    };
    if ports.is_empty() {
        println!("（系统中无可用串口）");
        return;
    }

    println!("枚举到 {} 个串口：", ports.len());
    for p in &ports {
        let target = filter::is_target(p, None);
        let tag = if target { "  [TARGET]" } else { "" };
        let detail = match &p.port_type {
            SerialPortType::UsbPort(info) => format!("USB VID={:04X} PID={:04X}", info.vid, info.pid),
            other => format!("{other:?}"),
        };
        println!("  {}  |  {}{}", p.port_name, detail, tag);
    }

    let targets = filter::find_target_ports(&ports, None);
    println!("\n命中目标设备(Vendor=0x303A): {} 个", targets.len());
    for t in &targets {
        println!("  -> {}", t.port_name);
    }
}
