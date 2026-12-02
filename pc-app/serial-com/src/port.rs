//! Windows 绑定：开 COM / 阻塞读 / 真实写（阶段 5.6）。
//!
//! 本文件是阶段 5 **唯一**直接持有 `serialport` 句柄的模块（`available_ports` /
//! `SerialPort::open`）。`filter` / `link` / `heartbeat` / `reconnect` 四个纯逻辑模块
//! 不引 `windows` 直接依赖，红线见 `docs/phase5.md` 附 2。
//!
//! ⚠️ 关键约束（本机实测）：
//! - 波特率对原生 USB CDC **基本被忽略**（USB 批量传输不看波特），但 Windows 驱动仍要求给值；
//!   本工作区统一 [`DEFAULT_BAUD`]（与烧录速率一致）。
//! - 读用**短超时**（[`READ_TIMEOUT_MS`]）便于心跳轮询与退出；长阻塞读会让程序关不掉。
//! - **跑 harness 前先关 `idf.py monitor`**：ESP32 原生 USB Serial/JTAG 的 COM3 独占。

use std::io;
use std::time::Duration;

// ⚠️ `SerialPort` 只在**本 crate** 出现——上层（`pc-remote`）通过 [`PortBox`] 类型别名
// 与 `SerialPortWriter` 的方法拿句柄，不必再依赖 `serialport` 本身
// （实测：`Box<dyn SerialPort>` 上的方法调用无需把 trait 引入作用域）。
use serialport::{available_ports, SerialPort};

use crate::filter;
use crate::link::FrameSink;
use crate::Error;

/// 已打开的串口句柄的规范类型。
///
/// ⚠️ `dyn SerialPort` 的 supertrait 含 `Send`，故 `PortBox: Send`——可以在线程间
/// **移交所有权**（阶段 7.5 的句柄移交正依赖这一点）。
/// ⚠️ 但**禁止 `try_clone()`**：Windows 上等于再 `CreateFile` 一次，本环境会再复位
/// 一次 ESP32-C3 并断 BLE（phase6 §6.10.2）。读与写共用同一个句柄。
pub type PortBox = Box<dyn SerialPort>;

/// 默认读超时（毫秒）：短超时便于轮询与退出；心跳用 5.4 的 `Heartbeat` 独立判定，不依赖它。
pub const READ_TIMEOUT_MS: u64 = 50;

/// 本工作区统一波特率（USB CDC 实际忽略，仅作驱动要求）。
pub const DEFAULT_BAUD: u32 = 460_800;

/// 枚举系统所有串口，挑出本项目目标设备（VID=0x303A 的 ESP32-C3）并打开第一个。
///
/// - `baud`：波特率（USB CDC 实际忽略，填 [`DEFAULT_BAUD`] 即可）。
/// - `require_pid`：`Some(pid)` 时进一步卡死 PID；`None` 仅按 VID 过滤（兼容其它 ESP PID）。
pub fn open_target(baud: u32, require_pid: Option<u16>) -> Result<PortBox, Error> {
    open_target_vid(baud, filter::VID_ESPRESSIF, require_pid)
}

/// 阶段 8.3：可配置 VID 版（旧 [`open_target`] 保留为固定 `0x303A` 包装）。
pub fn open_target_vid(baud: u32, vid: u16, require_pid: Option<u16>) -> Result<PortBox, Error> {
    let ports = available_ports().map_err(|e| Error::PortOpenFailed(e.to_string()))?;
    let target = filter::find_target_ports_vid(&ports, vid, require_pid)
        .into_iter()
        .next()
        .ok_or(Error::NoDevice)?;
    open_named(&target.port_name, baud)
}

/// 按端口名直接打开（harness 可用 `--port COM3` 强制指定，绕过枚举）。
pub fn open_named(port_name: &str, baud: u32) -> Result<PortBox, Error> {
    let mut port = serialport::new(port_name, baud)
        .open()
        .map_err(|e| Error::PortOpenFailed(e.to_string()))?;
    port.set_timeout(Duration::from_millis(READ_TIMEOUT_MS))
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(port)
}

/// **只枚举、不打开**：系统里当前是否存在目标设备（阶段 7.5 重连退避期间的「端口重现」探测）。
///
/// ⚠️ 刻意不开端口——本机实测每次 open/close 都会复位 ESP32-C3 并断 BLE
/// （phase6 §6.10.2），而枚举（`available_ports`）不会。
pub fn target_present(require_pid: Option<u16>) -> bool {
    target_present_vid(filter::VID_ESPRESSIF, require_pid)
}

/// 阶段 8.3：可配置 VID 版「端口重现」探测（同样只枚举、不打开）。
pub fn target_present_vid(vid: u16, require_pid: Option<u16>) -> bool {
    match available_ports() {
        Ok(ports) => !filter::find_target_ports_vid(&ports, vid, require_pid).is_empty(),
        Err(_) => false, // 枚举失败当作「没看见」，下次再探
    }
}

/// 真实串口写出器：实现 [`FrameSink`]，把编码后的帧字节落到 COM 口。
///
/// 写出错误（如设备被拔）**不向上抛**——交给上层的 [`crate::reconnect::ReconnectPolicy`]
/// 处理（与 `ComLink::feed` 吞解码错误同一红线：一次失败不要打断整条链路）。
pub struct SerialPortWriter {
    port: PortBox,
}

impl SerialPortWriter {
    pub fn new(port: PortBox) -> Self {
        SerialPortWriter { port }
    }

    /// 取出内部句柄（读/配置复用）。
    pub fn into_inner(self) -> PortBox {
        self.port
    }

    /// 读一批字节（短超时；超时返回 `Err(TimedOut)`，由调用方当作「无数据」继续轮询）。
    /// transparent 包装 `Read::read`。
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.port.read(buf)
    }

    /// **非阻塞读的前置判据**：当前可读字节数（阶段 7.5 主循环靠它避免 50ms 短超时
    /// 阻塞消息泵——只有 >0 才真正 `read`）。
    pub fn bytes_to_read(&self) -> io::Result<u32> {
        // `serialport` 用自家 `Error` 类型；转成 `io::Error`。
        // ⚠️ 这一步会丢掉 `serialport::ErrorKind`，但 `bytes_to_read` 是同步查询
        // （不像 `read` 会短超时），失败只可能是「端口没了」→ 编排层判为断线即可。
        self.port.bytes_to_read().map_err(io::Error::other)
    }

    /// 原始写出（**返回 IO 结果**）：编排层据此判定「写失败 = 真断线」。
    /// [`FrameSink::write`] 是吞错误的便利包装（红线：一次失败不打断链路），
    /// 但「要不要重连」这个决策需要看到错误，故两者并存。
    pub fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.port.write_all(bytes)
    }

    /// 端口名（诊断打印）。
    pub fn name(&self) -> Option<String> {
        self.port.name()
    }
}

impl FrameSink for SerialPortWriter {
    fn write(&mut self, bytes: &[u8]) {
        // 写出失败 = 链路断开 → 上层重连逻辑接管；此处不抛（红线）。
        let _ = self.port.write_all(bytes);
    }

    fn flush(&mut self) {
        let _ = self.port.flush();
    }
}
