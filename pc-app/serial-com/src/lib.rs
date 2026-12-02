//! # serial-com —— VID/PID 枚举 + COM 打开/收发 + 断线重连 + PING/PONG 心跳
//!
//! **类型**：Windows 绑定 crate（阶段 5）。
//! **职责**：PC ↔ ESP32-C3 之间的**物理串口链路层**——把 `serial-protocol` 的字节帧在 COM 口上
//! 真正收发，把设备上行帧（PONG / NACK）翻译成 `state-machine` 能消费的 `Event`，并承担
//! **心跳保活**与**断线重连**。
//!
//! ## 依赖方向（务必遵守，见 `docs/phase5.md` 附 2 红线）
//!
//! ```text
//! serial-protocol        （零依赖，协议单一事实来源）
//!       ▲           ▲
//!       │           │
//! state-machine   serial-com   ← serial-com 依赖两个纯逻辑 crate + serialport
//!       ▲           ▲
//!       └─────┬─────┘
//!             │
//!         pc-remote（阶段 7）
//! ```
//!
//! `serial-com` **不被任何纯 crate 反向依赖**，方向无环。
//!
//! ## 模块边界（阶段 5 红线）
//!
//! - `filter`      —— **纯函数**：VID/PID 枚举过滤（5.2）。仅用 `serialport` 的数据 struct。
//! - `link`        —— **纯函数**：字节→事件解码桥接 `ComLink` + 帧写出 `FrameSink`（5.3）。
//! - `heartbeat`   —— **纯函数**：心跳看门狗，注入 `now: u64`（5.4）。
//! - `reconnect`   —— **纯函数**：断线检测与重连策略（5.5）。
//! - `port`        —— **Windows 绑定**：开 COM / 阻塞读 / 真实写，仅此处碰 `serialport` 句柄（5.6）。
//!
//! 前四个模块**不得引入 `windows` 直接依赖**，只用 `serialport` 的**数据 struct**（`UsbPortInfo`
//! 等）与 `serial-protocol` / `state-machine`；真实 COM 句柄只在 `port.rs`。

#![forbid(unsafe_code)]

// 阶段 5 模块（5.2 / 5.3 / 5.4 / 5.5 / 5.6 已实装）
pub mod filter;
pub mod link;
pub mod heartbeat; // 5.4 心跳看门狗（纯函数，注入 now）
pub mod reconnect; // 5.5 断线检测与重连策略（纯函数）
pub mod port;     // 5.6 Windows 绑定：开/读/写（仅此处碰 serialport 句柄）

/// `serial-com` 的统一错误类型。
///
/// 设计为 `Debug + PartialEq`，便于纯逻辑层在测试里直接断言（`Error` 不得携带
/// 无法比较的 `std::io::Error`——需要比较时把消息包成 `String`）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    /// 系统中没有枚举到本项目目标设备（VID=0x303A 的 ESP32-C3）。见 `filter::is_target`。
    NoDevice,
    /// 打开/配置 COM 端口失败（消息来自底层 `serialport`）。
    PortOpenFailed(String),
    /// 读/写 COM 端口时的 IO 错误（消息来自底层 `serialport`）。
    Io(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NoDevice => write!(f, "no target ESP32-C3 device found (VID=0x303A)"),
            Error::PortOpenFailed(s) => write!(f, "failed to open port: {s}"),
            Error::Io(s) => write!(f, "serial io error: {s}"),
        }
    }
}

impl std::error::Error for Error {}
