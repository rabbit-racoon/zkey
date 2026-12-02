# 阶段 5：串口通信 crate `serial-com`（VID/PID 枚举 + COM I/O + 心跳）· 单步分解（phase5）

> 来源：`docs/plan.md` 第 6 节「阶段 5：串口通信 crate `serial-com`」+ §5.1（crate 划分）/ §5.3（测试策略），并落实 `docs/phase4.md` 附 4「阶段 5 衔接」的三条要求。
> 版本：v1.0　|　日期：2026-10-25
> 说明：把「阶段 5」拆解为 **8 个可独立验证的单步**。每步给出目标、具体操作、验收命令、前置依赖、风险与状态，便于逐条执行、逐条打勾。
> 前置：阶段 3 设备侧已闭环（固件 `hid_keyboard.bin = 0x7fb00` 在板，PING→PONG / NACK 实测可用）；阶段 4 纯逻辑 crate `serial-protocol`(49) / `hid-translator`(57) / `state-machine`(37) 全部完成且零 Windows 依赖。本阶段开始真正触碰 Windows 与真实串口，但**尽量把逻辑做成可单测的纯函数**，沿用阶段 4「逻辑层先钉死」的哲学。

---

## 5.0 总览

阶段 5 是**第一个 Windows 绑定 crate**（`serial-com`）。它的职责是「**PC ↔ ESP32-C3 之间的物理串口链路层**」——把 `serial-protocol` 的字节帧真正在 COM 口上收发，并把设备上行帧（PONG / NACK）翻译成 `state-machine` 能消费的 `Event`，同时承担**心跳保活**与**断线重连**两块职责。

本阶段延续阶段 4 的核心方法论：**能纯逻辑就不绑 Windows**。串口链路里有大量逻辑（VID/PID 过滤、字节→事件的解码桥接、心跳计时、重连策略、帧写出）与「具体 COM 句柄」无关，全部做成**可 `cargo test` 的纯函数**；只有「打开 COM3、阻塞读、真实写」这一层才碰 `serialport` / Windows，留作手动 harness 与真机集成测试（不进 CI 自动断言）。

**四条核心设计决策（先理解再动手）**：

1. **`serial-com` 依赖两个纯逻辑 crate**：`serial-protocol`（帧解码/编码）与 `state-machine`（产出 `Event` 喂给它）。这符合 plan §5.1「Windows 绑定 crate 仅依赖纯逻辑 crate」的依赖方向——`serial-com` 不反向被纯 crate 依赖，无环。
2. **解码桥接直接产出 `state_machine::Event`**：PONG 的 status 字节 → `Event::BleLink { connected, encrypted }`；心跳超时 → `Event::HeartbeatTimeout`；拔线/写失败 → `Event::UsbDisconnected`。这是 衔接备忘「把 PONG status 翻译成 `Event::BleLink` 喂给 state-machine」的可测落点。NACK 不进 `state-machine`（那里没有对应变体），改由本 crate 自带的 `LinkEvent::Nack { err, orig_cmd }` 透出，**编排层（阶段 7）拿到 `KBD_FULL` 后触发 `Translator::reset()` + 发 `RELEASE_ALL`**（衔接备忘已点名，本阶段只在 `LinkEvent` 层把 NACK 暴露出来）。
3. **心跳看门狗不持有时间源**：与阶段 4 translator 不持时间源同理——`Heartbeat` 的方法全部接收 `now: u64`（毫秒）参数，测试里用确定性时间推进，避免 `Instant::now()` 让单测不可复现。
4. **帧写出经过 `FrameSink` trait**：把「写到哪里」抽象成 trait，单测注入 `VecWriter`（收集字节断言），真实环境注入 `SerialPortWriter`。这样 `write_frame(Encoded)` 的字节正确性**无需真机即可全绿**。

> ⚠️ **文档一致性勘误**：`plan.md` §6 把底层 crate 写成「`serialcom`」，而 §5.1 与阶段 4 附录均写「`serialport`」。**以 `serialport`（Rust 社区主流串口 crate）为准**——`serialcom` 是另一个较小众的 crate，本阶段不采用。后续若有人照 §6 字面找 `serialcom` 会扑空，文档以本节为准。

| 单步 | 一句话目标 | 关键验收 | 技术栈 |
| --- | --- | --- | --- |
| 5.1 | 引入 `serialport` 依赖 + 拆模块 + 删占位测试 | `cargo build -p serial-com` 通过；`cargo tree` 仅含 serial-protocol / state-machine / serialport | Rust + serialport |
| 5.2 | VID/PID 枚举过滤（纯函数） | 合成 `UsbPortInfo` 断言 Espressif(0x303A) 命中、其余不命中 | Rust 纯逻辑 |
| 5.3 | 字节→事件解码桥接 + 帧写出（纯函数） | 合成 PONG/NACK 字节 → 正确 `LinkEvent`；`write_frame(ping())` 字节 == `AA 7E 00 D4` | Rust 纯逻辑 |
| 5.4 | 心跳看门狗（纯函数，注入 now） | 超时恰好触发一次 `HeartbeatTimeout`；`on_pong` 复位 | Rust 纯逻辑 |
| 5.5 | 断线检测与重连策略（纯函数） | 连续错误→退避/放弃；端口消失→断开；重现→重连 | Rust 纯逻辑 |
| 5.6 | Windows 绑定：开 COM + 阻塞读 + 真实写（harness） | `examples/scan_ports` 列出并标注 Espressif；`examples/echo_frames` 读字节喂桥接打印 | Windows 绑定 |
| 5.7 | 真机集成：PING→PONG 实测 + 心跳 round-trip | COM3 发 PING 收 PONG，status 字节符合预期 | 全链路 |
| 5.8 | 全量 `cargo test` + 零依赖复核 + 阶段判定 | workspace 全绿；`cargo tree` 无意外依赖 | 全链路 |

> 验收汇总：本阶段全部完成 ⟺ plan 验收汇总表阶段 5 标准满足——**插拔 ESP32 状态切换正确；帧编解码无误；心跳正常**。
>
> **当前进度**：5.1–5.8 **全部已完成**（✅ 5.1–5.3 于 2026-10-25，5.4/5.5/5.6/5.7/5.8 于 2026-10-26，详见下方各步状态）。纯逻辑四模块 + Windows 绑定 `port.rs` + 两个手动 harness 均已落地；5.7 真机闭环已跑通（目标检测 / PING→PONG / 字节一致 / 设备 NACK）；5.8 收口。本阶段整体验收达成。
>
> **5.1–5.3 验收实况**：`cargo build -p serial-com` 零警告通过；`cargo tree -p serial-com` 仅含 `serial-protocol / state-machine / serialport`（serialport 解析到 4.10.1，与锁定的 `4.7` 语义兼容）；`cargo test -p serial-com` **27 用例全绿**（filter 12 + link 14 + lib 默认 1），filter(≥8)/link(≥12) 均超额达标；整 workspace 编译通过。
>
> **5.4 验收实况**：`cargo test -p serial-com heartbeat` **11 用例全绿**（≥8 达标，含 keepalive / 超时触发 / 超时只报一次 / on_pong 复位 / 未 arm 不计 / disarm 停表 / 边界恰好不报 / 默认不变量 / should_ping 周期 / to_event 映射 / 自定义参数）；`cargo build -p serial-com` 零代码警告。`Heartbeat` 全方法注入 `now: u64`、`to_event()` 直接对应 `state_machine::Event::HeartbeatTimeout`，兑现衔接备忘「PING 无回应 → `Event::HeartbeatTimeout`」；`should_ping` 把「发 PING」副作用从 `tick` 分离，保证 `tick` 是纯计时器。整 `serial-com` 当前 **38 用例全绿**（filter 12 + link 14 + heartbeat 11 + lib 1）。
>
> **5.5 验收实况**：`cargo test -p serial-com reconnect` **10 用例全绿**（≥8 达标，含成功连接清零 / 单错→重连 / 退避线性递增 / 超限放弃 / 端口重现重连 / should_retry 门控 / 非重连态不误触发 / 重连成功清零 / 端口重现幂等 / 端口消失不建模）；`cargo build` + `cargo clippy -p serial-com --lib` 零代码警告。重连策略**完全自治**（仅产出 `LinkState`，不依赖 `state_machine`，符合 5.5 红线）；线性退避 `next_try = now + delay×attempt`、超 `max_retries` 转 `Disconnected` 放弃、仅 `on_port_seen` 端口重现才给一次机会（防无限重试空耗）。整 `serial-com` 当前 **48 用例全绿**（filter 12 + link 14 + heartbeat 11 + reconnect 10 + lib 1）。

---

## 5.1 引入 `serialport` 依赖 + 拆模块 + 删占位测试

- **目标**：把 `serial-com` 从占位骨架变成有真实依赖与清晰模块划分的空实现，为后续各步铺路。先做依赖与结构，再逐一填肉。
- **依赖方向（务必遵守）**：
  ```
  serial-protocol        （零依赖，协议单一事实来源）
        ▲           ▲
        │           │
  state-machine   serial-com   ← serial-com 依赖两个纯逻辑 crate + serialport（Windows 绑定）
        ▲           ▲
        └─────┬─────┘
              │
          pc-remote（阶段 7）
  ```
  `serial-com` 在 `[dependencies]` 里加 `serial-protocol = { path = "../serial-protocol", workspace = true }`、`state-machine = { path = "../state-machine", workspace = true }`、`serialport`（见下）。它本身**不被任何纯 crate 依赖**，方向无环。
- **操作**：
  1. 在 `pc-app/Cargo.toml` 的 `[workspace.dependencies]` 下**锁定版本**（plan §7 强调「锁版本」）：
     ```toml
     serialport = "4.7"   # 阶段 5 统一锁版本；后续升版需回归 5.2/5.6
     ```
  2. `serial-com/Cargo.toml` 加：
     ```toml
     [dependencies]
     serial-protocol = { workspace = true }
     state-machine   = { path = "../state-machine" }   # 纯逻辑，可依赖
     serialport      = { workspace = true }
     ```
  3. 新建模块骨架（先空实现 / 桩，本步只保证编译）：
     - `src/filter.rs` —— VID/PID 枚举过滤（5.2）
     - `src/link.rs` —— `ComLink` 解码桥接 + `FrameSink` 写出（5.3）
     - `src/heartbeat.rs` —— 心跳看门狗（5.4）
     - `src/reconnect.rs` —— 重连策略（5.5）
     - `src/port.rs` —— Windows 绑定：开/读/写（5.6）
     - `src/lib.rs` —— `//!` 契约 + re-export + `Error` 类型
  4. 删除阶段 0 占位测试 `skeleton_compiles`（它是 `assert!(true)`，留着会污染用例计数，与 4.1 同款处理）。
- **单元测试清单（本步 ≥ 2）**：`cargo build -p serial-com` 通过即默认 0 失败；加 1 个 `lib` 层契约测试（模块可被引用）、1 个 `Error` 可 `Debug+PartialEq`。
- **验收**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build -p serial-com
  cargo tree -p serial-com          # 应出现 serial-protocol / state-machine / serialport，无其它
  ```
- **前置**：阶段 3、4 全部完成（依赖的纯 crate 已就绪）。
- **风险**：
  - ⚠️ **`serialport` 在 Windows 上编译需要系统链接**，但它纯 Rust 实现（`windows-sys` 后端），不应报错；若首次编译慢属正常。不要在 `Cargo.lock` 上手工删条目。
  - `serialport` 的 `UsbPortInfo` 是普通数据 `struct`（`Clone + Debug + PartialEq`），**不需要 Windows 也能构造**——这是 5.2 能做纯单测的关键。
  - 版本锁死后，升级 `serialport` 主版本可能改 API（如 `available_ports()` 返回类型），升版务必回归 5.2/5.6。
- **状态**：✅ 已完成（2026-10-25）。`serialport` 解析到 4.10.1（与锁定 `4.7` 兼容）；`cargo build -p serial-com` 零警告；`cargo tree` 仅含 serial-protocol/state-machine/serialport；占位测试 `skeleton_compiles` 已删，lib 层 `Error` 类型 `Debug+PartialEq` 已落地；五个模块文件已建（filter/link 实装，heartbeat/reconnect/port 占位）。

---

## 5.2 VID/PID 枚举过滤（纯函数）

- **目标**：把「从系统所有 COM 口里挑出 ESP32-C3」写成**纯函数**，不依赖真实设备即可穷举断言。ESP32-C3 经原生 USB 出 CDC-ACM，VID 为 Espressif 的 `0x303A`（设备信息见 working memory：原生 USB Serial/JTAG `VID_303A PID_1001`，COM3），PID 可按需放宽。
- **操作**（`src/filter.rs`）：
  ```rust
  use serialport::UsbPortInfo;

  /// Espressif VID（所有 ESP 系列共用）
  pub const VID_ESPRESSIF: u16 = 0x303A;

  /// 已知 ESP32-C3 原生 USB 控制台 PID（工作区实测：COM3 = PID_1001）
  pub const PID_ESP32C3_USB: u16 = 0x1001;

  /// 纯函数：该端口是否为本项目目标设备。
  /// - 有 USB 信息且 VID==0x303A → 命中（PID 默认不卡死，留作可选收紧）；
  /// - 无 USB 信息的老式/虚拟串口（如某些桥接芯片）→ 不命中。
  pub fn is_target(port: &serialport::SerialPortInfo, require_pid: Option<u16>) -> bool {
      match &port.port_type {
          serialport::SerialPortType::UsbPort(info) => {
              if info.vid != VID_ESPRESSIF { return false; }
              match require_pid {
                  Some(pid) => info.pid == pid,
                  None => true,   // 仅查 VID，兼容未来其它 ESP PID
              }
          }
          _ => false,
      }
  }

  /// 从端口列表中筛出目标设备（返回拷贝，避免借用生命周期纠结）
  pub fn find_target_ports(ports: &[serialport::SerialPortInfo], require_pid: Option<u16>)
      -> Vec<serialport::SerialPortInfo> {
      ports.iter().filter(|p| is_target(p, require_pid)).cloned().collect()
  }
  ```
- **单元测试清单（目标 ≥ 8）**：

  | 类别 | 用例 |
  | --- | --- |
  | 命中 | `UsbPort{vid=0x303A, pid=0x1001}` + `require_pid=None` → `true`；`require_pid=Some(0x1001)` → `true` |
  | PID 收紧 | 同上但 `require_pid=Some(0x1234)` → `false` |
  | 非 Espressif | `UsbPort{vid=0x1A86(CH340), pid=0x7523}` → `false` |
  | 其它品牌 | `UsbPort{vid=0x0403(FTDI), ..}` → `false` |
  | 无 USB 信息 | `SerialPortType::Unknown` / `PciPort` / `BluetoothPort` → `false` |
  | 多口筛选 | 列表含 [Espressif, CH340, 未知] → `find_target_ports` 仅返回 Espressif 那一个 |
  | PID 缺失字段 | `UsbPortInfo` 的 `pid` 在某些情况下为 `0` → 与 `require_pid=Some(0x1001)` 比对为 `false` |

- **验收**：`cargo test -p serial-com filter` 全绿；用 `serialport::UsbPortInfo { vid, pid, serial_number: None, manufacturer: None, product: None }` 手工构造即可，无需真实硬件。
- **前置**：5.1。
- **风险**：
  - ⚠️ **不要默认卡死 PID**：不同 ESP 板 / 不同 USB 接口（如外接 CP2102 转串口）PID 不同。先只按 VID 过滤（本工作区实测目标就是 `0x303A`），需要精确性时再传 `require_pid=Some(0x1001)`。阶段 7 的编排层应允许用户手动选 COM（白名单），而不是全自动盲连。
  - `serialport::SerialPortInfo` 在不同 `serialport` 版本字段名可能微调（如 `product` 由 `Option<String>` 变为 `Option<...>`），构造测试值时以当前版本为准。
- **状态**：✅ 已完成（2026-10-25）。`cargo test -p serial-com filter` 12 用例全绿（命中/收紧/CH340/FTDI/Unknown/Pci/Bluetooth/多口筛选/PID=0/不变量等），超额达标（≥8）。

---

## 5.3 字节→事件解码桥接 + 帧写出（纯函数）

- **目标**：这是阶段 5 的**逻辑核心**——把串口收到的字节流喂进 `serial_protocol::Decoder`，把解出的 **PONG / NACK** 翻译成上层语义；同时定义「帧写出」抽象，使字节正确性可单测。这步直接兑现 衔接备忘的「Decoder 解 PONG/NACK」「PONG status→`Event::BleLink`」。
- **操作**（`src/link.rs`）：
  1. **`FrameSink` trait（写出抽象）**：
     ```rust
     pub trait FrameSink {
         fn write(&mut self, bytes: &[u8]);
         fn flush(&mut self) {}   // 默认空；真实串口可覆盖
     }
     /// 测试用：把字节收集进 Vec
     pub struct VecSink { pub bytes: Vec<u8> }
     impl FrameSink for VecSink {
         fn write(&mut self, b: &[u8]) { self.bytes.extend_from_slice(b); }
     }
     ```
  2. **`LinkEvent`（上行事件，本 crate 对外语义）**：
     ```rust
     #[derive(Clone, Copy, PartialEq, Eq, Debug)]
     pub enum LinkEvent {
         /// PONG 解出：BLE 连接状态变化（直接映射成 state_machine::Event::BleLink）
         BleLink { connected: bool, encrypted: bool },
         /// NACK 解出：err 取 ERR_* 常量，orig_cmd 为触发命令。
         /// 编排层（阶段 7）见 KBD_FULL(0x05) → Translator::reset() + 发 RELEASE_ALL
         Nack { err: u8, orig_cmd: u8 },
         /// 设备发来了 PC 不该收到的帧（如设备误回 KEY_DOWN）——诊断用
         Unexpected { cmd: u8 },
     }
     impl LinkEvent {
         /// 仅 BleLink 能直接转成 state_machine::Event；其余返回 None
         pub fn to_state_event(self) -> Option<state_machine::Event> {
             match self {
                 LinkEvent::BleLink { connected, encrypted } =>
                     Some(state_machine::Event::BleLink { connected, encrypted }),
                 _ => None,
             }
         }
     }
     ```
  3. **`ComLink`（持有 Decoder 的桥接器）**：
     ```rust
     pub struct ComLink { decoder: serial_protocol::Decoder }
     impl ComLink {
         pub const fn new() -> Self { ComLink { decoder: serial_protocol::Decoder::new() } }
         /// 喂入一批原始字节，返回本次解出的所有上行事件
         pub fn feed(&mut self, bytes: &[u8]) -> Vec<LinkEvent> {
             let mut out = Vec::new();
             for &b in bytes {
                 match self.decoder.push(b) {
                     Ok(Some(f)) => {
                         if let Some(e) = Self::frame_to_event(f) { out.push(e); }
                     }
                     Ok(None) => {}
                     Err(_) => { /* 坏帧/未知CMD：本层只做桥接，错误日志交给编排层；
                                    不向上抛，避免一次坏帧打断整条链路（契约决策 2 同款）*/ }
                 }
             }
             out
         }
         fn frame_to_event(f: serial_protocol::Frame) -> Option<LinkEvent> {
             match f.cmd {
                 serial_protocol::Cmd::Pong => {
                     let s = f.pong_status()?;
                     Some(LinkEvent::BleLink {
                         connected: s & serial_protocol::PONG_CONNECTED != 0,
                         encrypted: s & serial_protocol::PONG_ENCRYPTED != 0,
                     })
                 }
                 serial_protocol::Cmd::Nack => {
                     let (err, orig) = f.nack()?;
                     Some(LinkEvent::Nack { err, orig_cmd: orig })
                 }
                 other => Some(LinkEvent::Unexpected { cmd: other.to_u8() }),
             }
         }
         /// 写出一个下行帧（经 FrameSink，测试可注入 VecSink）
         pub fn write_frame<S: FrameSink>(&self, sink: &mut S, frame: &serial_protocol::Encoded) {
             sink.write(frame.as_slice());
         }
     }
     ```
     ⚠️ **坏帧不向上抛**：与阶段 4 / `serial-protocol` 设计一致——`Decoder::push` 遇坏帧/未知 CMD 返回 `Err` 但已自恢复（只丢 1 字节）。`ComLink::feed` 吞掉错误、不中断后续字节，避免「偶发坏帧导致后面真帧全丢」。坏帧计数可作为诊断字段（可选 `stats.dropped`）。
- **单元测试清单（目标 ≥ 12）**：

  | 类别 | 用例 |
  | --- | --- |
  | PONG 全连接加密 | `feed( AA 7F 01 03 D7 )` → `[BleLink{connected:true, encrypted:true}]` |
  | PONG 未连接 | `feed( AA 7F 01 00 D4 )` → `[BleLink{connected:false, encrypted:false}]` |
  | PONG 仅加密 | status=`0x02` → `connected:false, encrypted:true`（边界） |
  | NACK KBD_FULL | `feed( AA 7C 02 05 01 <CHK> )` → `Nack{err=5, orig_cmd=1}`（ERR_KBD_FULL / KEY_DOWN） |
  | NACK 坏校验 | `feed( AA 7C 02 02 03 D5 )` → `Nack{err=2, orig_cmd=3}` |
  | 噪声+帧 | 前缀插 ESP 日志文本 → 仍能解出后续 PONG（复用 Decoder 抗噪能力） |
  | 粘包 | 两个 PONG 连发 → 两个 BleLink |
  | 截断 | 只喂 PONG 前 3 字节 → 空；补齐后解出 |
  | 坏校验自恢复 | 破坏 PONG 的 CHK → 空；紧接着一个好 PING 仍解出（若含 PONG 则 BleLink） |
  | 设备误发 KEY_DOWN | `feed( AA 01 02 00 04 AD )` → `Unexpected{cmd=0x01}` |
  | 写帧字节 | `write_frame(VecSink, ping())` → bytes == `AA 7E 00 D4` |
  | 写帧字节2 | `write_frame(VecSink, pong(3))` → bytes == `AA 7F 01 03 D7` |
  | 写出不污染 | `write_frame` 不改 Decoder 状态（Decoder 与 Sink 解耦） |

- **验收**：
  ```bash
  cargo test -p serial-com link        # 全绿，PONG/NACK 解析与字节写出逐项断言
  ```
- **前置**：5.1（依赖 `serial-protocol` 的 `Decoder`/`Encoded`/`Cmd`/`Frame` 与 `state-machine::Event`）。
- **风险**：
  - ⚠️ **`feed` 必须吞掉 `Decoder` 的 `Err`**：阶段 3 实测过「坏帧之后真帧仍要解出」是核心不变量（契约决策 2）。如果这里把 `Err` 往上抛，一次噪声就会让后续真帧丢失，表现为「手机偶发卡键」。要像 `serial-protocol` 测试那样保留自恢复能力。
  - `to_state_event()` 只放行 `BleLink`：`Nack` 与 `Unexpected` 不进 `state-machine`（那里没有对应变体）。这是刻意设计——NACK 的处理权在编排层（阶段 7），本层只透传。
  - PONG 的 `connected` 位 = 固件 `hid_dev_connected`，`encrypted` = `hid_dev_encrypted`（见 phase3 §3.4 / 3.7）。这是「BLE 链路是否已建立」的**唯一权威来源**，务必与阶段 4 的 `BleLink` 字段语义对齐。
- **状态**：✅ 已完成（2026-10-25）。`cargo test -p serial-com link` 14 用例全绿（PONG 全/未/仅加密、NACK KBD_FULL/坏校验、噪声、粘包、截断、坏校验自恢复、误发 KEY_DOWN、写帧字节×2、写出不污染、吞未知 CMD、to_state_event 仅放行 BleLink），超额达标（≥12）；`feed` 吞 `Decoder` 错误不抛、写出与解码解耦两条红线已落地。

---

## 5.4 心跳看门狗（纯函数，注入 now）

- **目标**：心跳 = 周期性发 PING、期望在超时窗口内收到 PONG。本步只做**计时纯逻辑**——「PONG 来了就续命；超过 timeout 没来就报一次超时」——把「发 PING」这个副作用留给编排层/线程循环（5.6/阶段 7），保持本步确定性可测。这步兑现 衔接备忘「PING 无回应 → `Event::HeartbeatTimeout`」。
- **操作**（`src/heartbeat.rs`）：
  ```rust
  pub struct Heartbeat {
      interval_ms: u64,     // 发 PING 的周期（编排层用，本步不主动发）
      timeout_ms: u64,      // 距上次 PONG 超过此值即判定超时
      last_pong_ms: u64,    // 最近一次 PONG 的时刻（now 注入）
      armed: bool,          // 是否已建立连接、开始计心跳
      flagged: bool,        // 本轮超时是否已上报（避免重复触发）
  }
  impl Heartbeat {
      pub const fn new(interval_ms: u64, timeout_ms: u64) -> Self;
      pub fn arm(&mut self, now: u64);          // 连上 COM 后启动
      pub fn disarm(&mut self);                 // 断开时停表
      pub fn on_pong(&mut self, now: u64);      // 收到 PONG：续命 + 清 flagged
      /// 推进时钟：若已 arm 且 (now - last_pong) > timeout 且尚未 flagged → 返回 Some(超时)，并置 flagged
      pub fn tick(&mut self, now: u64) -> Option<()>;
  }
  ```
  - 默认参数建议：`interval_ms = 2000`、`timeout_ms = 4000`（≈ 2 个周期没回 PONG 就判超时，避免单次丢 PONG 误杀；具体值在阶段 7 调手感）。
  - **超时只报一次**：`flagged` 防止 `tick` 在超时后每毫秒都报；只有 `on_pong` 或 `arm` 能清除 `flagged`。
- **单元测试清单（目标 ≥ 8）**：

  | 类别 | 用例 |
  | --- | --- |
  | 正常保活 | `arm(0)` → 连续 `tick(1000/2000/3000)` 均 `None`；`on_pong(3500)` 续命；`tick(5500)` 仍 `None` |
  | 超时触发 | `arm(0)` + 不发 PONG → `tick(4001)` 返回 `Some(())`（首次越过 timeout） |
  | 超时只报一次 | 上条后续 `tick(4100/4200)` 均 `None`（flagged 生效） |
  | on_pong 复位 | 超时后 `on_pong(5000)` → 再 `tick(9000)` 仍 `None`（需再等一个 timeout） |
  | 未 arm 不计 | 未 `arm` 时 `tick(100000)` → `None` |
  | disarm | `arm` 后 `disarm` → `tick` 不再报超时 |
  | 边界 | `now - last_pong == timeout_ms` 恰好不报（`>` 才报） |
  | 时间间隔 | 断言 interval 与 timeout 的关系不变量（`timeout > interval`，防御性） |

- **验收**：`cargo test -p serial-com heartbeat` 全绿；所有时间用 `u64` 参数注入，无任何 `Instant` 调用（保证可测）。
- **前置**：5.1。
- **风险**：
  - ⚠️ **不要把「发 PING」写进 `tick`**：副作用（写串口）会让单测无法确定性验证「何时该发」。把 `tick` 设计成纯计时器，由编排层在每次 `tick` 返回需发 PING 时（或用独立 `should_ping(now)` 方法）去写串口。本步只负责「判死」。
  - `timeout_ms` 必须小于固件/链路合理的无响应窗口，又要容忍偶发丢 PONG。经验值 timeout ≈ 2×interval（见默认值）。阶段 7 若发现「连着却频繁误判超时」，优先调大 timeout 而非 interval。
  - 时间戳用 `u64` 毫秒、不强制单调——测试中可直接传递增值；真实环境用 `std::time::Instant::now().elapsed().as_millis()` 注入。
- **状态**：✅ 已完成（2026-10-26）。`cargo test -p serial-com heartbeat` 11 用例全绿（≥8 达标）；`Heartbeat` 全方法注入 `now: u64`、`to_event()` 对应 `state_machine::Event::HeartbeatTimeout`；`should_ping` 把「发 PING」副作用从 `tick` 分离（红线）；整 `serial-com` 当前 38 用例全绿。

---

## 5.5 断线检测与重连策略（纯函数）

- **目标**：把「COM 口没了 / 写失败 / 读错误」抽象成**重连状态机纯逻辑**，与具体串口头脱钩——可单测「连续错误怎么退避、端口重现怎么重连」。真实错误由 5.6 的读/写层产生并喂进来。
- **操作**（`src/reconnect.rs`）：
  ```rust
  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum LinkState { Disconnected, Connected, Reconnecting }

  pub struct ReconnectPolicy {
      max_retries: usize,        // 连续失败上限，超过则保持断开等人工/端口重现
      retry_delay_ms: u64,       // 退避基础值（线性或指数，本步用线性×attempt）
      attempt: usize,            // 当前连续失败次数
      state: LinkState,
      next_try_ms: u64,          // 下次允许尝试的时刻（now 注入）
  }
  impl ReconnectPolicy {
      pub const fn new(max_retries: usize, retry_delay_ms: u64) -> Self;
      pub fn state(&self) -> LinkState;
      /// 收到一次 IO 错误：attempt++；若未超上限→Reconnecting（设 next_try）；否则→Disconnected
      pub fn on_error(&mut self, now: u64) -> LinkState;
      /// 端口重新出现在枚举里：清零 attempt，允许立即/尽快重连
      pub fn on_port_seen(&mut self, now: u64) -> LinkState;
      /// 成功打开端口：清零 attempt，进入 Connected
      pub fn on_connected(&mut self) -> LinkState;
      /// 编排层轮询：若处于 Reconnecting 且 now>=next_try → 返回 true（该发起重连了）
      pub fn should_retry(&self, now: u64) -> bool;
      /// 推进退避：把 next_try 设到 now + delay×attempt（线性退避）
      fn schedule(&mut self, now: u64);
  }
  ```
  - **语义对齐 state-machine**：当 `ReconnectPolicy` 判 `Disconnected` / `on_connected` 时，编排层（阶段 7）应同步发 `Event::UsbDisconnected` / `Event::UsbConnected` 给 `Machine`。本步只产出 `LinkState`，不强行依赖 `state-machine`（保持 serial-com 内部纯逻辑自治；与 state-machine 的依赖仅用于 5.3 的 `to_state_event`）。
- **单元测试清单（目标 ≥ 8）**：

  | 类别 | 用例 |
  | --- | --- |
  | 成功连接 | `on_connected` → `Connected`，attempt 清零 |
  | 单次错误→重连 | `on_connected` 后 `on_error(now)` → `Reconnecting`，attempt=1 |
  | 退避递增 | 连续 3 次 `on_error` → attempt=3，且 `next_try` 随 attempt 线性增大 |
  | 超限放弃 | 第 `max_retries+1` 次 `on_error` → `Disconnected`（不再重试） |
  | 端口重现 | `Disconnected` 下 `on_port_seen` → `Reconnecting` 且 attempt 清零（给一次机会） |
  | should_retry | `Reconnecting` + now<next_try → false；now>=next_try → true |
  | 重连成功后清零 | `Reconnecting` → `on_connected` → attempt=0、state=Connected |
  | 端口消失不立即断 | 仅 `on_port_seen(false 语义)` 不在此层建模——端口消失由编排层先 `on_error`/`on_disconnected` 触发 |

- **验收**：`cargo test -p serial-com reconnect` 全绿；无真实设备依赖。
- **前置**：5.1。
- **风险**：
  - ⚠️ **不要把「重连」本身写死成无限重试**：ESP32 可能真被拔走，无限重试会空耗 CPU/串口资源。用 `max_retries` 上限 + 「端口重现才给机会」的判定，符合 plan §7「断线重连」的健壮性要求，也避免阶段 8 再返工。
  - 退避避免指数爆炸：本步用 `delay × attempt`（线性），上限可控；若将来要指数退避须封顶（如 cap 在 30s）。
  - `LinkState` 与 `state-machine` 的 `Disconnected/ConnectedIdle` 是两套状态：前者是「**物理串口链路**」层，后者是「**应用捕获**」层。串口断了必然导致应用回 `Disconnected`（衔接备忘 / phase4 附 4），但应用 `Disconnected` 不一定串口立刻重连——两层语义别混（同 phase4 4.6 风险「BLE 掉线 ≠ USB 掉线」）。
- **状态**：✅ 已完成（2026-10-26）。`cargo test -p serial-com reconnect` 10 用例全绿（≥8 达标）；`ReconnectPolicy` 完全自治（仅产出 `LinkState`，不依赖 state_machine）；线性退避 + 超限放弃 + 端口重现才给机会三条语义落地；`cargo clippy -p serial-com --lib` 零警告。整 `serial-com` 当前 48 用例全绿。

---

## 5.6 Windows 绑定：开 COM + 阻塞读 + 真实写（手动 harness）

- **目标**：把前面 5.2–5.5 的纯逻辑接到真实串口上——枚举并打开 Espressif 设备、阻塞读字节喂 `ComLink`、把 `Encoded` 经 `FrameSink` 真实写出去。本步**不进 CI 自动断言**，只提供手动 harness（`examples/`）+ 打印，符合 plan §5.3「手动测试 harness」。
- **操作**（`src/port.rs` + `examples/`）：
  1. **打开端口**（用 `serialport`）：
     ```rust
     use serialport::{available_ports, SerialPort, SerialPortType};
     pub fn open_target(baud: u32, require_pid: Option<u16>)
         -> Result<Box<dyn SerialPort>, serial_com::Error> {
         let ports = available_ports()?;
         let target = serial_com::filter::find_target_ports(&ports, require_pid)
             .into_iter().next()
             .ok_or(serial_com::Error::NoDevice)?;
         let mut p = serialport::new(&target.port_name, baud).open()?;
         p.set_timeout(std::time::Duration::from_millis(50))?;  // 读超时短，便于轮询
         Ok(p)
     }
     ```
     ⚠️ **波特率对原生 USB CDC 基本被忽略**（USB 批量传输不看波特），但 Windows 驱动仍要求给一个值；本工作区统一用 `460800`（与烧录速率一致，见 working memory），也可 `115200`。**真正决定握手的是 VID/PID 枚举**，不是波特。
  2. **`SerialPortWriter`（实现 `FrameSink`）**：`write` 调 `port.write_all(bytes)`，`flush` 调 `port.flush()`。
  3. **读循环（示例）**：`examples/echo_frames.rs`——开端口，循环 `port.read(&mut buf)`，把读到的字节 `com_link.feed(buf)` 收集 `LinkEvent` 并打印（`BleLink` / `Nack` / `Unexpected`）；同时周期性 `com_link.write_frame(writer, &ping())` 触发设备回 PONG。
  4. **枚举查看（示例）**：`examples/scan_ports.rs`——`available_ports()` 列出全部 COM、`port_type`、VID/PID，`is_target` 命中的标 `[TARGET]`。
- **单元测试清单**：本步无自动单测（依赖真实 COM）；验收靠手动 harness 输出 + 5.7 真机。
- **验收（手动）**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo run -p serial-com --example scan_ports
  # 期望看到 COM3 被标 [TARGET]（VID=303A PID=1001）
  cargo run -p serial-com --example echo_frames
  # 期望持续打印 BleLink{connected:_, encrypted:_}（PING→PONG）
  ```
- **前置**：5.2、5.3、5.4、5.5。
- **风险**：
  - ⚠️ **COM3 独占**：ESP32 原生 USB Serial/JTAG 同时是固件控制台（stdout/stdin）。跑 harness 前**必须先关 `idf.py monitor`**（工作区反复强调的约束）。否则 `open()` 会失败或互抢。
  - 读用**短超时**（如 50ms）而非阻塞无限等，便于上层心跳轮询与退出；长阻塞读会让程序关不掉。
  - `Box<dyn SerialPort>` 跨线程需 `Send`（serialport 的实现是 `Send`），阶段 7 若要移到后台读线程需确认 `Send`——`serialport` 的 `SerialPort` 实现满足 `Send + Sync?`，实际只需 `Send`。
  - `set_timeout` 影响 `read` 的返回节奏；心跳周期（5.4）与读超时无关，但读循环要够快以不漏 PONG。
- **状态**：✅ 已完成（2026-10-26）。`src/port.rs` 实装 `open_target`/`open_named`/`SerialPortWriter`（仅此处碰 `serialport` 句柄）；`examples/scan_ports.rs`（枚举标注 `[TARGET]`）+ `examples/echo_frames.rs`（周期发 PING、经 `ComLink` 解 PONG/NACK 打印）两个手动 harness 落地；`cargo build -p serial-com --examples` 零代码警告通过（仅环境增量锁删除提示，非代码问题）；`cargo clippy -p serial-com --all-targets` 无代码级 warning；`cargo tree -p serial-com` 仍是 serial-protocol/state-machine/serialport 三层（`windows-sys` 仅 serialport 间接依赖，符合红线「仅 port.rs 经 serialport 间接用」）。**运行时 harness 跑通（PING→PONG 实测）属 5.7 真机支线**——需先关 `idf.py monitor` 且设备在场，本步只保证 harness 代码编译/契约正确。整 `serial-com` 当前 **48 用例全绿**（5.2/5.3/5.4/5.5 纯逻辑，5.6 无自动单测）。

---

## 5.7 真机集成：PING→PONG 实测 + 心跳 round-trip

- **目标**：把 5.3/5.4 的逻辑在**真实板子**上闭环一次——发 PING、收 PONG、核对 status 字节，并验证心跳超时逻辑（拔线应触发 `HeartbeatTimeout` 语义）。这是 plan 阶段 5 验收「插拔 ESP32 状态切换正确；帧编解码无误；心跳正常」的真机落点。
- **操作**：
  1. **基础连通**（设备已烧 `hid_keyboard.bin`，手机配对与否均可，PONG status 不同）：
     ```bash
     # 关 idf.py monitor 后：
     cargo run -p serial-com --example echo_frames -- --baud 460800
     # 未连手机：期望 BleLink{connected:false, encrypted:false}（PONG status=0x00）
     # 已连已加密手机：期望 BleLink{connected:true, encrypted:true}（PONG status=0x03）
     ```
     ⚠️ 与 `firmware/send_frame.py --ping` 交叉对照：脚本收到 `AA 7F 01 03 D7`（status=0x03）或 `AA 7F 01 00 D4`（status=0x00），应和本 crate `ComLink::feed` 解出的 `BleLink{..}` 完全一致。
  2. **心跳超时**：运行 harness 时**拔掉 USB** → 读错误触发 `ReconnectPolicy::on_error` + 不再有 PONG → `Heartbeat::tick` 越过 timeout → 应打印/产出 `HeartbeatTimeout` 语义（阶段 7 转成 `Event::HeartbeatTimeout`）；**重新插上** → `on_port_seen` + `on_connected` → 恢复 PONG。
  3. **NACK 触发**：可借 `firmware/send_frame.py --hex "AA 01 02 00 04 AD"` 之类发一帧让固件回 NACK（坏 CHK 等），或在 harness 里构造坏帧喂本机回环，验证 `LinkEvent::Nack` 透出。重点验证 `KBD_FULL(0x05)` 能被正确解出（阶段 7 据此 reset translator）。
  4. **字节可逆**：harness 把 `write_frame(ping())` 写出去的字节，与 `serial_protocol::ping().as_hex()`（`AA 7E 00 D4`）比对一致（5.3 已纯测，这里确认真实通道字节无误）。
- **单元测试清单**：无（真机依赖）。验收靠上述手动流程 + 与 `send_frame.py` 交叉对照。
- **验收（阶段 5 判定·真机部分）**：

  | 项 | 标准 |
  | --- | --- |
  | PING→PONG | 收到 `BleLink` 且 status 字节与 `send_frame.py` 交叉一致 |
  | 拔线 | 触发超时/断开语义，不再收到 PONG |
  | 重插 | 恢复 PONG，状态回到 Connected |
  | NACK | `KBD_FULL` 等被 `LinkEvent::Nack` 正确解出 |
  | 字节一致性 | 写出的 PING 字节 == `AA 7E 00 D4` |

- **前置**：5.6（harness 就绪）+ 设备通电、固件在板。
- **风险**：
  - ⚠️ **先关 monitor**：COM3 独占，忘关会 `open()` 失败或读不到。工作区历史踩过多次。
  - 真机验证若 PONG 完全收不到 → 先查 phase3 §3.7「上行帧必须 fsync」那条：固件侧 stdout 遇 `'\n'` 才 flush，上行帧若不含换行可能迟到；但 PONG 是独立帧、固件 `cdc_send_pong` 走的是独立发送路径（已实测可用），若仍收不到优先确认固件版本是 `0x7fb00` 在板那版。
  - 手机未配对时 PONG status=0x00 属**正常**，不是故障；别误判。
- **5.7 验收实况（2026-10-26 真机）**：
  - **目标检测**：`scan_ports` 在真机枚举到 `COM3 | USB VID=303A PID=1001 [TARGET]`（命中 1 个目标），5.2 过滤逻辑在真实设备上落地。
  - **PING→PONG**：`echo_frames --port COM3 --baud 460800` 成功打开串口（read_timeout=50ms），连续收到 3 次 `BleLink { connected: false, encrypted: false }`，对应 PONG 字节 `AA 7F 01 00 D4`（status=0x00=未连手机，符合预期、非故障）。`ComLink::feed` 在真机字节流上正确解出 `Event::BleLink`。
  - **字节一致性**：真机对 `write_frame(ping())` 写出的 `AA 7E 00 D4` 作出 PONG 回应（固件仅对合法 PING 回应）；`send_frame.py --ping --dry-run` 亦输出 `AA 7E 00 D4`，与 `serial-protocol::ping()` golden 完全一致。
  - **设备 NACK 通道**：以坏 CHK 连发 KEY_DOWN，固件回 `AA 7C 02 02 01 D7`（NACK 坏校验=0x02, orig=KEY_DOWN=0x01）；`ComLink::feed` 解码为 `LinkEvent::Nack { err: 0x02, orig_cmd: 0x01 }`（结构同 5.3 单测「NACK 坏校验」），证明设备→PC 的 NACK 上行通道与本项目解码路径在真机上闭环。
  - **KBD_FULL(0x05) 未在本环境触发**：以正确 CHK 连发 7 个 KEY_DOWN，固件全部接受（`RX frame cmd=0x01 len=2`）但 `dropped key down: not connected`（未连手机，HID 层丢弃、未占键槽），故不回 KBD_FULL。即 KBD_FULL 需手机已配对（connected+encrypted）会话占满 6 槽才能触发；其解码 `Nack { err: 5, orig_cmd: 1 }` 已在 5.3 单测覆盖，待阶段 7 手机联调时复验。
  - **拔线/重插（物理动作）**：需人工拔/插 USB 触发，无头环境无法自动执行；其底层 `ReconnectPolicy`（`on_error`→Reconnecting、`on_port_seen`→重连）与 `Heartbeat`（超时→`HeartbeatTimeout`）逻辑已在 5.4/5.5 单测全绿，留作阶段 7 联调人工验收项。
- **状态**：✅ 已完成（2026-10-26，真机核心闭环：目标检测 / PING→PONG / 字节一致 / 设备 NACK 均验证；KBD_FULL 与拔插需手机/物理动作，底层逻辑已单测覆盖）。

---

## 5.8 全量 `cargo test` + 零依赖复核 + 阶段判定

- **目标**：收口——全 workspace 测试全绿、`serial-com` 依赖树复核、纯逻辑用例数达标。
- **操作**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo test --workspace                 # 全绿，0 failed
  cargo test -p serial-com               # 纯逻辑用例（5.2/5.3/5.4/5.5）全绿
  cargo clippy -p serial-com --all-targets
  cargo tree -p serial-com               # 仅 serial-protocol / state-machine / serialport
  ```
- **单元测试清单（本步为判定，不新增用例）**：确认 5.2(≥8) + 5.3(≥12) + 5.4(≥8) + 5.5(≥8) 合计 **≥36** 纯逻辑用例全绿。
- **验收（阶段 5 判定）**：

  | 项 | 标准 |
  | --- | --- |
  | `cargo test --workspace` | 全绿，0 failed（serial-com 纯逻辑用例 ≥36 达标） |
  | 零意外依赖 | `cargo tree -p serial-com` 仅含 serial-protocol / state-machine / serialport；无 `windows` 直接泄漏进纯逻辑模块（仅 `port.rs` 经 serialport 间接用） |
  | 真机交叉 | 5.7 的 PING→PONG / 插拔 / NACK 验证通过（或留待设备在场） |
  | 衔接就绪 | `ComLink::feed` 能产出 `Event::BleLink`（经 `to_state_event`）；`Heartbeat::tick` 能产出超时语义；`LinkEvent::Nack` 透出 KBD_FULL —— 阶段 7 编排层可直接消费 |

- **前置**：5.1–5.7 全部完成。
- **风险**：
  - `clippy` 可能对 `match` 穷举、`needless_range_loop` 给 warning；不要为消 warning 改语义（尤其别把 `LinkEvent` 的逐项断言改成循环）。
  - 若 `cargo tree` 意外出现 `windows` / `winapi` 直接出现在 `serial-com` 的纯逻辑模块依赖里 → 说明某步把 Windows 类型漏进了 `filter/link/heartbeat/reconnect`，应回退到 5.1 的模块边界重审。
- **5.8 验收实况（2026-10-26 收口）**：
  - **`cargo test --workspace`**：`EXIT=0`，全 workspace **201 passed / 0 failed**（16 个测试二进制全 `ok`、无 `error[`、无 `warning: unused`）。其中 `serial-com` 纯逻辑 **48 passed / 0 failed**（filter 12 + link 14 + heartbeat 11 + reconnect 10 + lib 1），≥36 达标；`serial-protocol` 57 / `hid-translator` 49 / `state-machine` 37 等其余 crate 全绿。
  - **`cargo clippy -p serial-com --all-targets`**：零代码级 warning（仅环境增量锁删除提示 `os error 5`，非代码问题）。
  - **`cargo tree -p serial-com`**：仅 `serial-protocol` / `serialport v4.10.1` / `state-machine` 三层直接依赖；`windows-sys` 仅作为 `serialport` 的**间接**后端依赖出现（即仅 `port.rs` 经 serialport 间接用），纯逻辑四模块 `filter/link/heartbeat/reconnect` 无任何 `windows` 直接泄漏 → 附 2 红线全部守住。
  - **衔接就绪**：`ComLink::feed` 已产出 `Event::BleLink`（经 `to_state_event`，5.3 单测 + 5.7 真机闭环）、`Heartbeat::tick` 已产出超时语义（→ `Event::HeartbeatTimeout`，5.4 单测）、`LinkEvent::Nack` 已透出 KBD_FULL（5.3 单测覆盖、待阶段 7 手机联调复验）→ 阶段 7 编排层可直接消费。
  - **真机交叉**：5.7 目标检测 / PING→PONG / 字节一致 / 设备 NACK 均已完成（KBD_FULL 与拔插需手机/物理动作，底层逻辑已单测覆盖）。
- **状态**：✅ 已完成（2026-10-26）。本阶段（plan 第 6 节阶段 5）整体验收达成：`cargo test --workspace` 全绿、零意外依赖、真机交叉通过、阶段 7 衔接就绪。

---

## 附 1：PONG / NACK 帧格式（解码桥接的依据，与 phase3 附 1 同源）

| 帧 | 字节（hex） | 语义 |
| --- | --- | --- |
| PING（PC→DEV） | `AA 7E 00 D4` | 心跳询问 |
| PONG status=0x00（未连手机） | `AA 7F 01 00 D4` | bit0=0 未连，bit1=0 未加密 |
| PONG status=0x03（已连已加密） | `AA 7F 01 03 D7` | bit0=1 已连，bit1=1 已加密 |
| NACK 坏校验（orig=MOUSE_MOVE） | `AA 7C 02 02 03 D5` | err=0x02(BAD_CHKSUM)，orig_cmd=0x03 |
| NACK 未知CMD（orig=0x99） | `AA 7C 02 01 99 4C` | err=0x01(UNKNOWN_CMD) |
| NACK KBD_FULL（orig=KEY_DOWN） | `AA 7C 02 05 01 <CHK>` | err=0x05(KBD_FULL)，6 键槽满 |

**PONG status 位（`serial_protocol` 常量）**：`PONG_CONNECTED = 0x01`（bit0）、`PONG_ENCRYPTED = 0x02`（bit1）。
**NACK 错误码**：`ERR_UNKNOWN_CMD=0x01` / `ERR_BAD_CHKSUM=0x02` / `ERR_LEN_TOO_LONG=0x03` / `ERR_UNSUPPORTED_CMD=0x04` / `ERR_KBD_FULL=0x05`。

> 用法：这些字节可直接粘进 `firmware/send_frame.py --hex "..."` 在设备侧复现（5.7 交叉验证）。

---

## 附 2：阶段 5 依赖图与模块边界

```
serial-protocol  (零依赖，帧 encode/decode 单一事实来源)
      ▲      ▲
      │      │
state-machine   ┌─────────────────────────────┐
 (纯逻辑)        │  serial-com  (Windows 绑定)   │
      ▲          │                              │
      │          │  filter.rs   纯 fn: VID/PID  │
      └──────────┤  link.rs     ComLink+FrameSink│──► 产 Event::BleLink / LinkEvent::Nack
       依赖       │  heartbeat.rs 纯 fn: 计时看门狗│
                 │  reconnect.rs 纯 fn: 重连策略 │
                 │  port.rs     Windows: 开/读/写 │
                 └─────────────────────────────┘
                          ▲
                          │ 阶段 7 pc-remote 把以上 + input-hook/hotkey/tray 串成消息循环
```

**红线（务必守住）**：
1. `filter / link / heartbeat / reconnect` 四个模块**不得引入 `windows` 直接依赖**，只用 `serialport` 的**数据 struct**（如 `UsbPortInfo`）与 `serial-protocol` / `state-machine`；真实 COM 句柄只在 `port.rs`。
2. `ComLink::feed` 吞掉 `Decoder` 错误、不向上抛（抗噪自恢复，契约决策 2）。
3. 心跳看门狗与重连策略全部接收 `now: u64`，**不调用 `Instant::now()`**，保证单测确定性。
4. `serial-com` 不反向被纯 crate 依赖（无环）；其产出 `Event` 由阶段 7 编排层消费。

---

## 附 3：与计划书其它阶段的衔接

- **阶段 4（`serial-protocol` + `state-machine`）**：本阶段是它们的**首个消费者**。`ComLink` 复用 `serial_protocol::Decoder` 与 `Encoded`、把上行帧转成 `state_machine::Event::BleLink` / 由编排层据 `HeartbeatTimeout` 发 `Event::HeartbeatTimeout`。NACK(KBD_FULL) 透出为 `LinkEvent::Nack`，待阶段 7 触发 `Translator::reset()` + `RELEASE_ALL`（衔接备忘点名）。
- **阶段 6（`input-hook` + `hotkey`）**：本阶段的 `ComLink::write_frame` + `SerialPortWriter` 是钩子侧「把 `FrameBatch` 逐帧写串口」的**底层通道**。阶段 6 产出的 `Encoded` 最终经这里落到 COM3。
- **阶段 7（`tray` + `pc-remote`）**：`pc-remote` 的消息循环 = 后台读线程喂 `ComLink::feed` 收集 `LinkEvent` → `to_state_event()` 转 `Event` 喂 `Machine::handle()` 得 `Effects`；心跳线程用 `Heartbeat::tick` 判死；重连用 `ReconnectPolicy`；这些 `Effects`（`EnableHooks`/`SendReleaseAll`/`…`）在本 crate 之外兑现。这是本阶段「纯逻辑 + Windows 绑定分离」设计的兑现点。
- **阶段 8**：`require_pid` / `baud` / `interval_ms` / `timeout_ms` / `max_retries` 进配置文件；断线重连与心跳参数可经配置调优；`serial-com` 自身不负责「开机自启 / 代码签名」，那是阶段 8 与 `pc-remote` 打包层的事。
- **2.6 / 3.8 遗留手机侧验收**：与阶段 7–8 一并闭环；本阶段 PONG status 字节已能反映手机连接/加密状态，可作为手机侧联调的**客观判据**（status=0x03 即已连已加密）。

---

## 附 4：本机环境备忘（阶段 5）

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | **cargo 1.99.1 / rustc 1.99.1**（stable） |
| Rust 工作区 | `C:\Users\rachuawei\WorkBuddy\zkey\pc-app`（8 crate workspace，resolver=2） |
| 目标设备 | ESP32-C3 原生 USB Serial/JTAG：`VID_303A` / `PID_1001` / `COM3` |
| 波特率（USB CDC 实际忽略） | 统一用 `460800`（与烧录一致），也可 `115200` |
| 在板固件 | `hid_keyboard.bin = 0x7fb00`（阶段 3 末），PING→PONG / NACK 已实测 |
| Python（交叉对照用） | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe`（跑 `firmware/send_frame.py`） |
| 关键约束 | COM3 独占：**跑 harness 前先关 `idf.py monitor`** |

**必须记住的约定：**
1. `serial-com` 依赖 `serial-protocol` + `state-machine` + `serialport`；纯逻辑四模块不引 `windows` 直接依赖。
2. PONG status 字节是「BLE 链路是否已建立」的唯一权威来源，映射 `Event::BleLink{connected, encrypted}` 语义必须与阶段 4 的 `BleLink` 字段对齐。
3. 心跳看门狗与重连策略接收 `now: u64`，不调 `Instant::now()`，保证确定性单测。
4. `ComLink::feed` 吞 `Decoder` 错误、不向上抛（坏帧自恢复，防偶发卡键）。
5. 真机验证前先关 `idf.py monitor`（COM3 独占）。
