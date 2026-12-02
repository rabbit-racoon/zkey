//! # pc-remote —— 编排各 crate + 单一消息循环 → zkey.exe
//!
//! **类型**：二进制（bin）+ 可测库（lib）。
//!
//! 阶段 7.4 把「事件 → 状态机 → 兑现 Effects」这段**最容易出错的逻辑**放进
//! `pc_remote::runtime`（纯逻辑 + `Host` trait 注入，可 `cargo test`）；
//! `src/main.rs` 只负责拼真实 IO（串口 / 钩子 / 热键 / 托盘），7.5–7.7 落地。
//!
//! 这样划分的理由：bin crate 里未使用的 `pub` 项会触发 `dead_code`，而 lib 不会——
//! 编排内核先在 lib 里长好、测好，7.6 的主循环直接 `use` 即可。

//! 阶段 8.3 追加 `config`：配置解析 / 校验 / 原子写回的纯逻辑层（不碰 Windows API）。
//! 阶段 8.4 追加 `logging`：日志分级 / 输出串行化 / 文件轮转（同样是纯逻辑 + 标准库 IO）。

pub mod config;
pub mod logging;
pub mod runtime;
pub mod serial_worker;
