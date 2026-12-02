//! VID/PID 枚举过滤（阶段 5.2）—— **纯函数**，不依赖真实设备即可穷举断言。
//!
//! ESP32-C3 经原生 USB 出 CDC-ACM，VID 为 Espressif 的 `0x303A`（见 working memory：
//! 原生 USB Serial/JTAG `VID_303A PID_1001`，COM3）。PID 可按需收紧。
//!
//! ⚠️ **不要默认卡死 PID**：不同 ESP 板 / 不同 USB 接口（如外接 CP2102 转串口）PID 不同。
//! 先只按 VID 过滤（本工作区实测目标就是 `0x303A`），需要精确性时再传 `require_pid`。
//! 阶段 7 的编排层应允许用户手动选 COM（白名单），而不是全自动盲连。

use serialport::{SerialPortInfo, SerialPortType};

// 仅测试构建需要：构造合成 UsbPortInfo 用例
#[cfg(test)]
use serialport::UsbPortInfo;

/// Espressif VID（所有 ESP 系列共用）
pub const VID_ESPRESSIF: u16 = 0x303A;

/// 已知 ESP32-C3 原生 USB 控制台 PID（工作区实测：COM3 = PID_1001）
pub const PID_ESP32C3_USB: u16 = 0x1001;

/// 纯函数：该端口是否为本项目目标设备。
///
/// - 有 USB 信息且 `VID == 0x303A` → 命中（PID 默认不卡死，留作可选收紧）；
/// - 无 USB 信息的老式/虚拟串口（`Unknown` / `PciPort` / `BluetoothPort`）→ 不命中。
pub fn is_target(port: &SerialPortInfo, require_pid: Option<u16>) -> bool {
    is_target_vid(port, VID_ESPRESSIF, require_pid)
}

/// 阶段 8.3：`vid` 可配置版（`config.toml [serial].vid`）。
///
/// 旧 [`is_target`] 保留为固定 `0x303A` 的包装，阶段 5 的既有单测与 harness 全部不受影响。
pub fn is_target_vid(port: &SerialPortInfo, vid: u16, require_pid: Option<u16>) -> bool {
    match &port.port_type {
        SerialPortType::UsbPort(info) => {
            if info.vid != vid {
                return false;
            }
            match require_pid {
                Some(pid) => info.pid == pid,
                None => true, // 仅查 VID，兼容未来其它 ESP PID
            }
        }
        _ => false,
    }
}

/// 从端口列表中筛出目标设备（返回拷贝，避免借用生命周期纠结）。
pub fn find_target_ports(
    ports: &[SerialPortInfo],
    require_pid: Option<u16>,
) -> Vec<SerialPortInfo> {
    find_target_ports_vid(ports, VID_ESPRESSIF, require_pid)
}

/// 阶段 8.3：可配置 VID 版列表过滤。
pub fn find_target_ports_vid(
    ports: &[SerialPortInfo],
    vid: u16,
    require_pid: Option<u16>,
) -> Vec<SerialPortInfo> {
    ports
        .iter()
        .filter(|p| is_target_vid(p, vid, require_pid))
        .cloned()
        .collect()
}

/// 测试辅助：构造一个 Espressif USB 端口（默认 PID=0x1001）。
#[cfg(test)]
fn esp_port(pid: u16) -> SerialPortInfo {
    SerialPortInfo {
        port_name: "COM3".to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid: VID_ESPRESSIF,
            pid,
            serial_number: None,
            manufacturer: None,
            product: None,
        }),
    }
}

/// 测试辅助：构造任意 VID/PID 的 USB 端口。
#[cfg(test)]
fn usb_port(vid: u16, pid: u16) -> SerialPortInfo {
    SerialPortInfo {
        port_name: "COMx".to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid,
            pid,
            serial_number: None,
            manufacturer: None,
            product: None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- 命中 ----------

    #[test]
    fn espressif_vid_only_matches() {
        // VID 命中 + 不卡 PID → true
        assert!(is_target(&esp_port(PID_ESP32C3_USB), None));
    }

    #[test]
    fn espressif_vid_and_pid_match() {
        // 同时卡 PID → true
        assert!(is_target(&esp_port(PID_ESP32C3_USB), Some(PID_ESP32C3_USB)));
    }

    // ---------- PID 收紧 ----------

    #[test]
    fn pid_mismatch_when_required() {
        // require_pid 与实测 PID 不符 → false
        assert!(!is_target(&esp_port(PID_ESP32C3_USB), Some(0x1234)));
    }

    // ---------- 非 Espressif ----------

    #[test]
    fn ch340_not_espressif() {
        // CH340 桥接芯片（VID=0x1A86, PID=0x7523）→ false
        assert!(!is_target(&usb_port(0x1A86, 0x7523), None));
    }

    #[test]
    fn ftdi_not_espressif() {
        // FTDI（VID=0x0403）→ false
        assert!(!is_target(&usb_port(0x0403, 0x6001), None));
    }

    // ---------- 无 USB 信息 ----------

    #[test]
    fn unknown_type_not_target() {
        let p = SerialPortInfo {
            port_name: "COM9".to_string(),
            port_type: SerialPortType::Unknown,
        };
        assert!(!is_target(&p, None));
    }

    #[test]
    fn pci_port_not_target() {
        let p = SerialPortInfo {
            port_name: "COM9".to_string(),
            port_type: SerialPortType::PciPort,
        };
        assert!(!is_target(&p, None));
    }

    #[test]
    fn bluetooth_port_not_target() {
        let p = SerialPortInfo {
            port_name: "COM9".to_string(),
            port_type: SerialPortType::BluetoothPort,
        };
        assert!(!is_target(&p, None));
    }

    // ---------- 多口筛选 ----------

    #[test]
    fn find_target_ports_filters_list() {
        let ports = vec![
            esp_port(PID_ESP32C3_USB), // 命中
            usb_port(0x1A86, 0x7523),  // CH340，不命中
            SerialPortInfo {
                // 无 USB 信息
                port_name: "COM9".to_string(),
                port_type: SerialPortType::Unknown,
            },
        ];
        let found = find_target_ports(&ports, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].port_name, "COM3");
    }

    #[test]
    fn find_target_ports_with_pid_filter() {
        // 列表里放两个 Espressif（不同 PID），卡 PID=0x1001 应只返回那一个
        let ports = vec![esp_port(0x1001), esp_port(0x1000)];
        let found = find_target_ports(&ports, Some(0x1001));
        assert_eq!(found.len(), 1);
        match &found[0].port_type {
            SerialPortType::UsbPort(info) => assert_eq!(info.pid, 0x1001),
            _ => panic!("expected usb port"),
        }
    }

    // ---------- PID 缺失字段 ----------

    #[test]
    fn pid_zero_field_mismatches_required() {
        // 某些情况下 UsbPortInfo.pid 为 0；与 require_pid=Some(0x1001) 比对为 false
        assert!(!is_target(&usb_port(VID_ESPRESSIF, 0), Some(PID_ESP32C3_USB)));
    }

    // ---------- 不变量 ----------

    #[test]
    fn is_target_ignores_pid_when_none() {
        // require_pid=None 时，任何 Espressif VID 都命中，无论 PID 为何
        assert!(is_target(&usb_port(VID_ESPRESSIF, 0xFFFF), None));
    }

    // ---------- 8.3：可配置 VID（COM 白名单） ----------

    #[test]
    fn custom_vid_matches_only_that_vendor() {
        let other = 0x1A86; // CH340 等第三方桥接芯片
        let ch340 = usb_port(other, 0x7523);
        assert!(is_target_vid(&ch340, other, None));
        assert!(!is_target_vid(&ch340, VID_ESPRESSIF, None));
        assert!(!is_target(&ch340, None), "旧 API 仍只认 Espressif");
        // 自定义 VID 下 Espressif 设备不再命中
        assert!(!is_target_vid(&esp_port(PID_ESP32C3_USB), other, None));
    }

    #[test]
    fn custom_vid_list_filter_and_pid_narrowing() {
        let other = 0x1A86;
        let ports = vec![
            usb_port(other, 0x7523),
            usb_port(other, 0x5523),
            esp_port(PID_ESP32C3_USB),
        ];
        assert_eq!(find_target_ports_vid(&ports, other, None).len(), 2);
        assert_eq!(
            find_target_ports_vid(&ports, other, Some(0x7523)).len(),
            1,
            "自定义 VID + PID 应精确到一个端口"
        );
        assert_eq!(find_target_ports(&ports, None).len(), 1, "旧 API 行为不变");
    }
}
