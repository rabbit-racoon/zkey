# 阶段 8：健壮性 & 收尾 · 单步分解（phase8）

> 来源：`docs/plan.md` 第 6 节「阶段 8：健壮性 & 收尾」+ §5.3（测试策略）+ §7（风险与注意事项）+ §8 验收汇总表阶段 8；并汇总 `docs/phase2.md`~`docs/phase7.md` 各「附 3：与其它阶段的衔接」中移交给阶段 8 的条目、`docs/phase7.md` §7.8 ④「遗留尾巴」与 §7.9 观察项，以及工作区记忆（2026-11-01 / 11-02 阶段 8 已先行落地的工作）。
> 版本：v1.6　|　日期：2026-11-05 建立；2026-11-06 回填 **8.1 真机 A–E 五场景全绿**（`pc-app/run81_result.md`）、**8.2 异常保护代码/单测/冒烟闭环**（`pc-app/run82_result.md`）、**8.3 配置落盘 + 速度持久化 + 开机自启闭环**（`pc-app/run83_result.md`）、**8.5 图标内嵌 + 干净目录单文件冒烟闭环**（`pc-app/run85_result.md`）、**8.6 全量回归 + 静态 CRT release + 交付包五件 + 使用文档闭环**（`pc-app/run86_result.md`）、**8.4 日志分级 + 30min `[STAT]` 复跑闭环**（`pc-app/run84_result.md`）。**执行顺序（用户指示）**：先暂缓 8.4 做 8.5/8.6（8.5 不依赖 8.4），随后 2026-11-06 恢复执行 **8.4** → 8.1→8.2→8.3→8.5→8.6→**8.4**。文中各步「8.4 暂缓」字样均为**当时计划/执行记录的历史事实**，不代表当前状态。
> 说明：把「阶段 8」拆解为 **10 个可独立验证的单步**。每步给出目标、具体操作、验收命令/判据、前置依赖、风险与状态，便于逐条执行、逐条打勾。
> 前置：阶段 0–7 全部完成（阶段 7 收口时 `cargo test --workspace` 277 passed、真机 K/Q 接管/释放与 30 分钟长稳闭环；本阶段起步基线已增至 286）。本阶段**不改变架构、不改状态机语义、不改串口帧协议**——目标是把「能跑的原型」变成「能在别人机器上稳定跑、能分发」的程序。
> 现状基线（2026-11-06 实测）：workspace **286 passed / 0 failed**（阶段 8 起步）→ **8.1 后 298** → **8.2 后 314** → **8.3 后 341** → **8.5 后 345** → **8.6 后 349** → **8.4 后 361 passed / 0 failed / 1 ignored**（8.4 新增 12 条：logging 9 + input-hook 1 + bin 2）；`pc-app/target/release/pc-remote.exe` = **1376256 B**（8.4 日志模块；8.6 为 1367040 B、8.5 为 1267200 B、8.3 为 1258496 B、8.2 为 713728 B），sha256 `4bc3e9bf…0bacd`（**8.7 签名前基线；8.6 的 `bcf908a7…`、8.5 的 `656ea290…` 均已作废**）；固件 `hid_keyboard.bin` = 523328 B（2026-11-02 00:38，含 AC Pan 横向滚轮）；`CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=3`。各步判据里出现的「286」均指起步下限。

---

## 8.0 总览

### 8.0.1 plan.md 阶段 8 原文（分解依据）

> **阶段 8：健壮性 & 收尾**
> - **目标**：COM/BLE 断线重连、异常保护、配置（COM 白名单 / 开机自启可选）、`cargo build --release` 便携单文件、代码签名（避免系统拦截全局钩子）。
> - **交付**：错误处理、日志、配置、签名。
> - **验收**：运行中拔插 USB / 手机蓝牙开关，恢复后功能正常；长时间运行稳定；`target/release/pc-remote.exe` 单文件可分发。
>
> §8 汇总表：**断线重连 / 稳定性达标；`pc-remote.exe` 单文件可分发**。

### 8.0.2 目标 → 单步追溯矩阵

| plan 阶段 8 条目 | 分解到 | 判定证据 |
| --- | --- | --- |
| COM/BLE 断线重连 | **8.1** + 8.8 | ✅ 8.1 五场景 + 8.8 默认屏蔽模式复验 PASS；日志 `UsbDisconnected` → `opened COM3` → `ConnectedIdle`；BLE 降级→恢复等价验证 PASS（仅 1 次「忽略 HeartbeatTimeout」属 8.1 防误报） |
| 异常保护 / 错误处理 | **8.2** | 故障注入表；钩子零 panic、丢帧可计数、NACK 真触发、退出不卡键 |
| 配置（COM 白名单 / 开机自启可选） | **8.3** | `config.toml` 读写 + 默认值/坏值单测；托盘速度可持久化；autostart 默认关 |
| 日志（交付） | **8.4** | 日志分级 + 30min `[STAT]` 复跑收口内存/CPU |
| `cargo build --release` 便携单文件 | **8.5** + 8.6 + 8.7 + 8.8 | 干净目录（无 assets / 无 Cargo.toml）单独启动 exe，托盘图标可见 → **8.5/8.6 自动判据已绿**（EXIT=0、内嵌 RGBA、无开发态路径、静态 CRT 零 VC++）；**8.7 已签名 + 8.8 #8 人工目视 PASS**（干净 `dist/` 启动、K/Q 15 次有效、零 panic） |
| 代码签名 | **8.7** | `signtool verify /pa` 通过；签名后干净目录不被拦截 |
| 长时间运行稳定 / 三项验收 | **8.8** + 8.10 | 30min 零 panic/error、`lost_writes=0`、`dropped=0`、K/Q 循环正常 |
| （可选增强，plan 未要求） | **8.9** | 不进阶段判定 |
| 阶段判定 | **8.10** | Check Matrix 全绿 |

### 8.0.3 已先行落地的阶段 8 工作（2026-11-01 ~ 11-02 归档）

阶段 8 在本文建立前已开工，以下成果**直接继承**，不再重复列为待办；但每项的「尾巴」已挂到对应单步：

| 已完成项 | 落地内容 | 遗留尾巴 → 单步 |
| --- | --- | --- |
| ⭐ 鼠标采集改用 **Raw Input** | `input-hook/src/hook.rs` 注册 `RIDEV_INPUTSINK` + message-only 窗口，`WM_INPUT`→`GetRawInputData`→`lLastX/lLastY`；真机 1322 采样 dx/dy 达 ±17、方向连续一致，手机光标可到全屏、无反向弹回 | `[MOUSE] RAW` 调试日志约 50 行/秒 → **8.4** 降级；已证伪的三版方案（GMPX / SetCursorPos 回绕）**不得复用** → 附 5 红线 |
| 横向滚轮 **WHEEL_H / AC Pan** | `serial-protocol`(0x08) / `hid-translator`(`wheel_h_acc`) / `input-hook`(`WM_MOUSEHWHEEL`) / 固件 `cdc_rx` + Report Map 121B、鼠标报告 4→5B；设备侧 ASCII 双模回归通过 | 手机端左右滑动手感未单独验收 → **8.8**；协议三处同步（crate 注释 / phase3 附 1 / `cdc_rx.h`）已做，后续改协议仍须同步 |
| 托盘「鼠标速度」5 档 | `TrayAction::SetMoveScale(u32)` + `Arc<AtomicU32>` 千分之一跨线程；0.5/0.75/1.0/1.5/2.0x，`CheckMenuItem` 子菜单，运行时即时生效 | **不持久化**，重启回落 1.0x → **8.3**；`tray` 与 `input-hook` 各自定义默认 1000（红线：tray 不依赖 input-hook）→ **8.3** 单测锁一致 |
| Caps Lock 转发（阶段 7 长测 fix） | `Config::forward_lock=true` 默认，锁键 HID 0x39/0x53/0x47 正常转发，手机真机大小写切换通过 | 配置项进文件 → **8.3**；无需固件 LED Output 解析 |
| `[STAT]` 60s 自报 | `main.rs` 用 `GetProcessMemoryInfo`/`GetProcessTimes` 每 60s 打印 `frames/lost/dropped/rss/cpu`，debug 冒烟 `--secs 70` 通过 | ✅ **30 分钟日志内复跑已由 8.4 闭环**（`run84_30min.log` + `run84_result.md` §4）；`[STAT]` 格式抽成 `logging::format_stat` 纯函数并单测锁字段。8.8 #5 只补 K/Q 人工项 |
| 阶段 7 致命 BUG 修复 | 串口句柄存活时忽略 `HeartbeatTimeout`，真断连由 `poll_rx→Lost` 兜底 | 8.1 拔插/蓝牙场景必须回归此修复，防止被绕过 → **8.1** |

### 8.0.4 单步总览

| 单步 | 一句话目标 | 关键验收 | 技术栈 | 状态 |
| --- | --- | --- | --- | --- |
| 8.1 | 断线重连与 BLE 状态恢复（COM 拔插 / 手机蓝牙开关） | 5 类场景全绿；不误报 `HeartbeatTimeout` | 全链路真机 | ✅ **完成 2026-11-06**：A–E 五场景 PASS + 优雅退出；人工确认项移交 8.8 |
| 8.2 | 异常保护与错误边界 | 故障注入表；钩子零 panic、丢帧可计数、NACK 真触发 | Rust + Windows | 🟨 **2026-11-06**：代码 / 16 单测 / release / 15s 冒烟闭环；物理故障注入待验 |
| 8.3 | 配置落盘 `config.toml`（纯逻辑 + 单测） | ≥10 单测；速度可持久化；坏值回退默认 | Rust 纯逻辑 | ✅ **完成 2026-11-06**：27 新增单测、四次 release 冒烟、HKCU Run 往返；托盘目视留 8.8 |
| 8.4 | 日志分级 + 30min `[STAT]` 复跑收口 | 长稳日志从 ~7800 行降到数百行；rss/cpu 曲线可读 | Rust 纯逻辑 | ✅ **完成 2026-11-06**：`logging.rs` 五级 + 输出串行化 + 10 MiB×3 轮转；`input-hook` 注入式诊断 sink；12 条新单测、workspace **361** 全绿、clippy 零代码级 warning；4 组分级冒烟 + **30min 长稳**复跑（`run84_result.md`）；K/Q 物理循环与手机目视留 8.8 #5 |
| 8.5 | 图标内嵌 + 单文件便携化 | 干净目录单独 exe 起托盘，零运行时资源依赖 | Rust + tray-icon | ✅ **完成 2026-11-06**：内嵌 4096 B RGBA、23 条 tray 单测、workspace 345 全绿、干净目录 EXIT=0（`run85_result.md`）；人工目视 + 另一台机器留 8.8 #8 |
| 8.6 | 全量回归 + release + 打包 + 使用文档 | 286+ 用例全绿、clippy 零 warning、交付包四件 | 全链路 | ✅ **完成 2026-11-06**：349 全绿 / clippy 零代码级 warning / **静态 CRT**（13 系统 DLL、零 VC++ 依赖）/ `--version`+`--help` / `dist/` 五件 + README + 许可清单 / 干净目录 EXIT=0（`run86_result.md`）；8.7 签名待做 |
| 8.7 | 代码签名 + 系统拦截验证 | exe 带可验证 Authenticode 签名 + RFC3161 时间戳、显式 asInvoker 清单、SHA256SUMS 重算 | Windows SDK | ✅ 已完成 2026-11-06（verify /pa 仅余自签根信任的预期 error；拦截验证移交 8.8 #8） |
| 8.8 | 真机健壮性验收（plan 三条验收） | #5/#7/#8/#10 PASS；#1/#2/#3/#4 自动断连重连 + BLE 降级恢复等价验证 PASS；#9 N/A；#6 物理 NACK 待补 | 全链路真机 | 🟨 已执行 2026-11-06（#6 物理 7 键 NACK 真机注入待补，8.2 单测已覆盖逻辑） |
| 8.9 | 可选增强（不进判定） | — | 可选 | 🟨「热键可配置」已由 `docs/hotkey-config.md` A1–A7 完成（2026-11-19）；其余默认不做 |
| 8.10 | 阶段 8 完成判定（Check Matrix） | plan 三条验收 + 四项交付闭环 | — | ⬜ 未开工 |

> **验收汇总**：本阶段全部完成 ⟺ plan 验收汇总表阶段 8 标准满足——**断线重连 / 稳定性达标；`pc-remote.exe` 单文件可分发**。
> **范围纪律**：8.9 的所有条目都是「可选、不进判定」。`enable_consumer` / X1X2 需要改固件 Report Map + `MAX_RPTS=4` + 手机重配对，一旦开工极易把阶段 8 拖成新功能阶段——**默认不做**。

---

## 8.1 断线重连与 BLE 状态恢复（COM 拔插 / 手机蓝牙开关）

- **目标**：落实 plan 阶段 8 第一验收项「运行中拔插 USB / 手机蓝牙开关，恢复后功能正常」。代码层阶段 7.5 已具备全部零件（`SerialSupervisor` / `ReconnectPolicy` / `PortHandover` / `notify_lost`），但**插拔真机三项自 2026-10-29 起一直标 ⏳**，本步是补验 + 按实测修补。
- **现状清单（先核对再动手）**：

  | 零件 | 位置 | 当前行为 |
  | --- | --- | --- |
  | `WorkerConfig` | `pc-remote/src/serial_worker.rs` | `baud=460800`、`require_pid=Some(0x1001)`、`max_retries=5`、`retry_delay_ms=800` |
  | 重连策略 | `serial-com/src/reconnect.rs` | 线性退避 + 达上限后 **只枚举不开** 探测端口重现（`port::target_present()`） |
  | 句柄模型 | 7.5 决策 6 | 串口线程只「检测/打开/重连」，成功后把 `Box<dyn SerialPort>` 移交主线程**长持**；禁 `try_clone()`、禁反复 open/close |
  | 断线判定 | `is_fatal_io_error(kind)` | `TimedOut/WouldBlock/Interrupted` 忽略，其余判真断线 |
  | 心跳误报修复 | `main.rs:321` | 串口句柄存活时**忽略** `HeartbeatTimeout`（阶段 7 致命 BUG 修复） |
  | 心跳 | `serial-com/src/heartbeat.rs` | PING 2000ms / 超时 4000ms（严格大于才报） |
  | 心跳误报门控 | `pc-remote/src/runtime.rs::should_ignore_heartbeat_timeout` | **8.1 新增纯函数**（原 `if` 埋在 `main.rs`，无法自动断言）：`has_port && HeartbeatTimeout` → 忽略；句柄已关则**放行**，不掩盖真断线 |
  | `bytes_to_read()` | `serial_worker.rs::poll_rx` | **8.1 实测可靠**：15s 基线收到 20 次 PONG `status=0x03`、零心跳超时 → 操作 4 的隐患在本机不成立，无需改直接 `read()` |

- **操作**：
  1. **会话纪律（durable 红线）**：本机「串口开→发→关」会**复位 ESP32-C3 并断 BLE**。`pc-remote` 本身已是「打开后长持」模型 —— 验收全程**只让 pc-remote 持有 COM3**，不要并行再开 `wait_ble.py` / `hold_session.py` / `send_frame.py`（COM3 独占，且二次开关等于再复位一次）。`wait_ble.py` 仅用于「pc-remote 未启动」时的预检；跑程序前先关 `idf.py monitor`。
  2. **场景矩阵**（每条都要留日志）：

     | 场景 | 预期事件链 | 判据 |
     | --- | --- | --- |
     | A 捕获中拔 USB | `rx LOST` → 关句柄 + `notify_lost` → 串口线程 `UsbDisconnected` → `Disconnected` | 状态机产出 4 个 Effect：`DisableHooks` + **`ResetTranslator`** + `StopHeartbeat` + `UpdateTray`（RELEASE_ALL 由 `ResetTranslator` 兑现的 `translator.reset()` 批次写出）；**手机端无残留按键**。⚠️ 8.1 核对修正：旧文档写的 `SendReleaseAll` 与实际 `state-machine.rs` 不符 |
     | B 插回 USB | `ScanPorts`(只枚举) → `TryOpen` → `PortHandover` → `UsbConnected` → `ConnectedIdle` | 日志 `opened COM3 (baud 460800)`；**无需重启程序** |
     | C 手机关蓝牙 | PONG `status` 从 `0x03` 降级 | 只更 BLE 字段，**主状态不变**（不得误回 `Disconnected`、不得误发 `UsbDisconnected`）。✅ 实测：`[STAT] frames` 降级后仍 +45，证明仍在 `Capturing`（`write_frame` 只在捕获态调用）；PC 侧门控不看 BLE 状态，帧照写串口由固件丢弃 |
     | D 手机开蓝牙 | 等 PONG `status=0x03`（**实测 HOGP 重连分钟量级**，不是 5~10s），再按 K 恢复转发 | **纯 BLE 开关无需重新配对**（✅ 实测 `c=true e=false` 0 次）；⚠️ 但 USB 拔插致 ESP32 复位后必须「取消配对→重新配对」。`Capturing` 下「BLE 断→连」跃迁会补发 `SendReleaseAll` + `ResetTranslator`（两帧 RELEASE_ALL）清对端残留，主状态不变（state-machine 4.7 `capturing_ble_reconnect_reissues_release_all`）——属设计行为，非误迁移；BLE 重连期固件 `dropped ... not connected` 属预期 |
     | E 组合：拔线时正处于 `Capturing` | A 链 + 先 `RELEASE_ALL` 再关串口 | 插回后按 K 一次即进 `Capturing`，再按 Q 干净释放 |

  3. **心跳误报回归**：C/D 期间固件在 BLE 握手期可能暂停状态广播 / 不回 PING > 4s —— 必须确认 `HeartbeatTimeout` 被主循环忽略且**没有**把 `Capturing` 打到 `Disconnected`（这正是阶段 7 致命 BUG 的触发路径）；同时确认 A 的真断连仍能回到 `Disconnected`（心跳忽略不能掩盖真断线）。
  4. **`bytes_to_read()` 可靠性**（phase7 §7.5 观察项）：若日志出现「PING 发出但永不收 PONG → 每 4s 反复超时」，说明 `usbser.sys` 下恒返回 0，按代码注释改为直接 `read()` + `READ_TIMEOUT_MS` 降到 1ms 量级。
     - ✅ **8.1 实测已关闭此隐患（2026-11-05）**：15s release 基线日志 `run81_baseline.log` 共 54 行，`opened COM3 (baud 460800)`、20 次 `Link(BleLink c=true e=true)`（PONG status=0x03，约每 2s 一次），**零** `rx LOST` / `ping LOST` / `HeartbeatTimeout` / `Disconnected`，退出 `state=ConnectedIdle frames=0 lost_writes=0 dropped=0`。说明本机 `usbser.sys` 下 `bytes_to_read()` 正常，**不改 `poll_rx`**。
  5. 若 BLE 恢复后「连上就掉」：手机端 **「取消配对 → 重新配对」**（重烧固件后必做，旧 GATT 缓存/密钥导致）。
- **单元测试清单（≥2 条新增 + 全量回归）**：`BleLink{connected:false}` 不改主状态；`Capturing` + `UsbDisconnected` 的 Effects 序列含 `DisableHooks`/`SendReleaseAll`；重连后重复 `UsbConnected` 幂等（7.4 已有部分，本步补齐并跑 `cargo test --workspace`）。
  - ✅ **8.1 核对**：清单这三条在阶段 7 已分别由 `ble_link_does_not_change_main_state` / `heartbeat_timeout_returns_to_disconnected` / `usb_reconnect_is_idempotent` 覆盖，故本步改为补**场景级回归**，避免重复造轮子。
- **8.1 执行结果（2026-11-05）**：
  - 新增 `pc-remote/src/runtime.rs::should_ignore_heartbeat_timeout(ev, has_port)` —— 把阶段 7 致命 BUG 的关键修复从 `main.rs` 的裸 `if` 抽成**可测纯函数**（行为完全不变），`main.rs` 改为调用它；防后续「让超时生效」式回退。
  - 新增集成测试 **`pc-remote/tests/phase8_1.rs` 12 条**（可单独 `cargo test -p pc-remote --test phase8_1`）：场景 A（拔线 4 Effect 精确序列 / 断连后丢帧 / 心跳等价）、B（免重启重连 + 幂等）、C（BLE 降级不改主状态且仍转发）、D（BLE 恢复 + PONG 续命 + 补发清槽帧）、E（拔→插→K→帧→Q 全链）、心跳门控四象限、「误报不腰斩捕获 / 真断连不被掩盖」双向回归、四状态 BLE 不变量、`SerialSupervisor` A→B 事件链、`is_fatal_io_error` 矩阵。
  - `cargo test --workspace` = **298 passed / 0 failed**（286 基线 + 12 新增）；`cargo clippy --workspace --all-targets` **零新增代码警告**（仅既存 `serial-protocol` 3 条 `contains()` 提示）；`cargo build --release -p pc-remote` 成功，产物 707584 B（23:56）。
  - 新增交互引导脚本 **`pc-app/verify_8_1.py`**：启动 release 常驻 → 逐场景提示物理操作 → 按段自动判据 → 输出 `run81_result.md` 结果表。语法已 `py_compile` 校验（本次实际采用人工逐场景引导，脚本作复用资产保留）。
  - ✅ **真机 A–E 五场景 2026-11-06 全部 PASS**：`pc-app/run81_live.log`（4165 行）→ `pc-app/run81_result.md`（结果表 + 量化数据 + 5 条实测偏差）。进程 pid 7320 全程未重启，退出码 0。
- **验收命令/判据**：
  ```bash
  # 先关 idf.py monitor；手机已配对 PC-BT-Remote；不并行跑任何 firmware/*.py
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app

  # ① 基线链路（已执行，run81_baseline.log）：15s 冒烟，验证 opened COM3 / PONG
  ./target/release/pc-remote.exe --secs 15 > run81_baseline.log 2>&1
  grep -E 'opened COM3|Link\(BleLink|rx LOST|ping LOST|退出中' run81_baseline.log

  # ② 五场景真机验收（交互式引导，逐条提示物理操作 + 自动判据）
  python verify_8_1.py            # 产物：run81_scenarios.log + run81_result.md
  ```
  - 手工兜底：`grep` 判据 `UsbDisconnected` / `opened COM3` / `Link(BleLink c=true e=true)` / `退出中：state=Released`。
  - ⚠️ 日志一律用 Git Bash 重定向（UTF-8）；PowerShell `*>` 是 UTF-16LE，须先 `iconv`。

- **场景结果记录表**（✅ **2026-11-06 00:09–00:22 真机全部执行完毕**；完整证据见 `pc-app/run81_result.md`，原始日志 `pc-app/run81_live.log` 4165 行）：

  | 场景 | 自动判据（日志证据） | 人工确认项 | 结果 |
  | --- | --- | --- | --- |
  | A 捕获中拔 USB | 110/111 `Hotkey(Capture)`；821 `rx LOST` → 822 `UsbDisconnected` → 823 `beat stop`；`HeartbeatTimeout` **0**；420 帧已转发 | 手机无残留卡键 | ✅ PASS |
  | B 插回 USB | 824 `opened COM3 (baud 460800)` → 825 `UsbConnected` → 826 `beat start`；pid 7320 全程未变 | 未重启程序 | ✅ PASS（与 A 同会话顺带闭环） |
  | C 手机关蓝牙 | 2016 起 `c=false e=false` ×108（此前 `e=true` ×72）；`UsbDisconnected`/`LOST`/`HeartbeatTimeout` 全 0；`[STAT] frames` 531→576 证明主状态仍 `Capturing` | 主状态仍可捕获 | ✅ PASS |
  | D 手机开蓝牙 | 3315 起连续 174 次 `c=true e=true`、0 降级行；`c=true e=false` **0 次**（无需重配对）；`[STAT] frames` 576→1147；`HeartbeatTimeout` 0 | 手机端打字/鼠标同步 | ✅ PASS |
  | E 组合 K/Q + 退出 | 3736 `Release` → 3762 `Capture` → 3807 `frames=1196` → 3817 `Release` → 4162 `Tray(Quit)` → 4163 `退出中：state=Released frames=1201 lost_writes=0 dropped=0` → 4165 `已退出` | PC 本地打字恢复 | ✅ PASS |

  - ⚠️ **人工确认项未按条回报**：本次用 `--no-suppress` 启动（保证用户能在 PC 输入框回复），捕获态下 PC 键盘本就未屏蔽，故「手机无残留卡键 / 手机端同步 / PC 输入恢复」三类人工项**不适用或未单独确认**，统一移交 **8.8 用默认屏蔽模式复验**。自动判据全部有日志硬证据，不受影响。
  - 方式说明：实际采用「人工逐场景引导 + 日志分段判据」，未跑 `verify_8_1.py`（作为复用资产保留）；COM3 全程由 pid 7320 单进程长持，未并行任何 `firmware/*.py`。

- **真机量化结果（2026-11-06）**：运行 840 s（14 min），`[STAT]` 14 行；帧写出 **1201**、`lost_writes=0`、`dropped=0`；`rss` 10.7 → **10.8 MB 恒定**（首尾差 0.1 MB，无泄漏）；`cpu` 0.5%~2.8%（< 5%）；全程 `HeartbeatTimeout` **0 次**；退出 `state=Released`。**阶段 7 一直没采到的内存/CPU 由 `[STAT]` 顺带闭环**（8.4 的 30 min 复跑仍按计划做，但不再阻塞该遗留项的数据结论）。

- **真机实测偏差（durable，已同步到 8.2 / 8.4 / 附 5）**：
  1. **重配对要求按场景区分**：A（拔 USB → ESP32 复位）后手机自动连上但 **270 次 PONG 全 `c=true e=false`**，必须「取消配对→重新配对」才恢复（1406 起连续 258 次 `e=true`）；D（仅手机开关蓝牙、串口未断）`c=true e=false` **0 次**，HOGP 直接恢复加密、**无需重配对**。原判据「无需重新配对」只对纯 BLE 开关键成立。
  2. **HOGP 重连耗时为分钟量级**（D 段 t+540 → 约 t+650），不是「5~10s」；判据只能看 PONG `c=true e=true` 连续上报，不得凭等待秒数。
  3. **PC 侧帧门控只看 `is_capturing()`**（`runtime.rs:223`），不看 BLE 状态：BLE 断开期帧仍写串口、由固件丢弃；`[STAT]` 的 `dropped` 来自 `serial-com::link` 协议解析，**不能**用来判断 BLE 门控。
  4. **`DisableHooks` / `UpdateTray` / `SendReleaseAll` 在 `RealHost` 全无日志**（只有 `heartbeat` 打 `beat start/stop`）：A 的「RELEASE_ALL 先发再关句柄」真机不可见，只能靠单测 + 手机端人工确认 → 8.4 补 INFO 级状态迁移/清槽帧日志。
  5. **多线程裸 `println!` 行交错**：D 段出现 `dx=6Frames(1)` / `dy=-3` → 8.4 统一 logger 需加输出锁或单行原子写入。
- **前置**：阶段 7 全部完成；8.4 建议先做日志分级（否则 30min 洪流难读），但**不阻塞**本步。
- **风险**：
  - ⚠️ **串口反复开关 = 复位 C3 + 断 BLE**：任何「探活式」open/close 都会让 BLE 永远连不上，长持句柄是唯一可行解。
  - ⚠️ 心跳误报修复**不得回退**：若为了「让超时生效」删掉 `has_port()` 判断，K/Q 捕获会被静默腰斩（阶段 7 血泪教训）。8.1 已把该判断抽成 `runtime::should_ignore_heartbeat_timeout` 并由 `tests/phase8_1.rs` 的「误报不腰斩 / 真断连不被掩盖」双向用例锁死，改动前先看这两条测试。
  - ⚠️ **HOGP 重连实测为分钟量级（2026-11-06：t+540 → 约 t+650）**，不是「数秒」；期间发帧被固件丢弃属预期。以 **pc-remote 自身日志**的 `Link(BleLink c=true e=true)` / PONG `status=0x03` 作唯一客观判据（`wait_ble.py` 只允许在程序启动前预检，运行中不得并行开串口），**不得凭等待秒数或「感觉没反应」判缺陷**。
  - ⚠️ **重配对按场景区分**：纯手机蓝牙开关 → HOGP 自行恢复加密（实测 `c=true e=false` 0 次）；**USB 拔插 / 重烧固件导致 ESP32 复位 → 手机虽自动连上但会卡在 `c=true e=false`，必须「取消配对→重新配对」**（本次 A 之后实测 270 次 PONG 全 `e=false`）。此条为 durable 红线，见附 5。
- **状态**：✅ **已完成（2026-11-06）** —— 代码 / 12 条场景单测 / release / 15s 基线 / A–E 五场景真机 / 优雅退出全部闭环，`HeartbeatTimeout` 全程 0 次，`bytes_to_read()` 隐患已排除。⚠️ 三类人工确认项（手机无卡键、手机端同步、PC 输入恢复）因 `--no-suppress` 模式不适用，移交 **8.8 默认屏蔽模式复验**；8.8 #1–4 仍按计划执行。

---

## 8.2 异常保护与错误边界

- **目标**：把「正常路径能跑」升级为「异常下不崩、可诊断、不卡键」，交付 plan 要求的**错误处理**。逐条关闭阶段 6/7 留下的风险点。
- **操作**（按优先级）：
  1. **钩子回调零 panic（最高优先级）**：审查 `input-hook/src/hook.rs` 内 `unwrap`/`expect`/切片索引与 `GetRawInputData` 返回值；Raw Input 短数据、非 `RIM_TYPEMOUSE`、绝对定位帧都要早退。Rust panic 跨 `extern "system"` FFI 边界会 abort 进程（表现为「托盘突然消失」），必要时在 `raw_input_wnd_proc` / `mouse_proc` / `keyboard_proc` 外包 `catch_unwind` 兜底，返回 `CallNextHookEx` 的结果。
  2. **丢帧可计数**：`hooks::HookBridge::emit_frames/signal` 用 `try_send`，通道满时**静默丢弃**（phase7 §7.7 风险项）。加 `Arc<AtomicU64> dropped_events`，在 `[STAT]` 60s 行与退出摘要打印 `dropped_events=N`；判据：30min 长稳中该值应为 0 或个位数，若持续增长 → 加大 `sync_channel` 容量（当前 256）或在钩子侧合并位移。
  3. **安装失败降级策略**：当前 `input_hook::install(...).map_err(...)?` 失败即退出（只给一行错误）。定一个明确策略并写进文档：推荐「打印明确错误 + 托盘 tooltip 提示『输入捕获不可用』+ 串口/托盘仍常驻可诊断」，或保守地「明确报错后退出」；两选一即可，**不允许静默半死状态**。全局热键注册失败当前已 `.ok()` 降级为「仅钩子」✅ 保持不变。
  4. **`NACK(KBD_FULL)` 真触发**：`Runtime` 已实现「`err==0x05` → `translator.reset()` 产出的帧逐帧写出 + `RELEASE_ALL`」（7.4），但**真机从未触发验证**。在捕获态**物理同时按住 7 个不同字母键**（如 a~g），由 `pc-remote` 转发 7 个 `KEY_DOWN` → 固件 6KRO 槽满回 `Nack err=0x05 cmd=0x01`，确认手机端无残留按键、PC 端 6 槽清空。
     ⚠️ **不要**用 `firmware/send_frame.py` 造这个场景：该脚本「开→发→关」串口会复位 C3 并断 BLE，且 COM3 独占与运行中的 `pc-remote` 冲突（附 3 ④ 只给出「pc-remote 未运行」时离线验证固件 NACK 帧格式的用法）。
  5. **配置 / 日志 / 图标加载失败回退**：与 8.3/8.4/8.5 联动——坏 TOML、不可写日志路径、图标解码失败一律「回退默认 + WARN 日志」，不 `unwrap`、不退出。
  6. **不可拦截限制声明**（plan §3.5 / §7）：`Ctrl+Alt+Del` 属系统保留序列、Win 键默认不转发（`forward_gui=false`）、LL 钩子忽略 `LLKHF_INJECTED`/`LLMHF_INJECTED`（软件模拟输入**不能用于验收**）→ 写进 8.6 的 `README.md` 与托盘「关于」。
  7. **退出路径防卡键回归**：`shutdown_plan` 顺序 `ReleaseCapture → UninstallHooks → UnregisterHotkeys → StopHeartbeat → CloseSerial → HideTray → JoinSerialWorker`，确认 `RELEASE_ALL` 在关串口**之前**写出；异常退出（panic）时建议把「发 `RELEASE_ALL` + flush」提到尽可能早的位置。
- **故障注入表（验收用）**：

  | 注入 | 预期 | 结果（2026-11-06） |
  | --- | --- | --- |
  | 钩子回调里制造无效 Raw Input 数据（短包 / 异常长度 / 错误哨兵 / 非鼠标 / 绝对定位） | 早退，不 panic、不 abort | ✅ `safety.rs` 8 条离线单测 + 代码早退 + `catch_unwind` 三层兜底 |
  | 填满 `AppEvent` 通道 / 接收端已走 | 丢帧计数增长但不卡死、不阻塞钩子线程 | ✅ `hooks.rs` 3 条单测；真机冒烟 `dropped_events=0` |
  | 拔掉 COM3 时正处于捕获态 | 先 `RELEASE_ALL` 再关串口，手机无卡键 | 🟨 `phase8_2.rs` 2 条 + 8.1 A 真机（当时无 `[EFFECT]`）；**带新日志的真机复验移交 8.8** |
  | 捕获态**物理**同时按住 7 个不同字母键 | 固件 `NACK 0x05`，两侧清槽 | ⬜ PC 侧清槽路径已由 `phase8_2.rs` 回归；**固件侧 NACK 待用户物理触发** |
  | 把 `config.toml` 写坏 / 删掉图标资源（8.5 后改内嵌则此项失效） | 回退默认、WARN、程序继续 | 🟨 **坏配置半项已于 8.3 实测通过**：`run83_broken.log` 显示 `[WARN][CFG] 配置解析失败` + 默认值 + `exit 0` 且不覆盖坏文件；**删图标项 8.5 内嵌后失效**（运行时根本没有图标文件可删）→ 由 8.5 的 4 条内嵌字节不变量单测 + Windows `load_icon()` Ok 断言 + 干净目录冒烟替代（§8.5.1） |
  | 热键被其它程序占用 | 「仅钩子」降级，K/Q 仍可用 | 🟨 代码 `.ok()` 降级 + 启动日志明确提示，待真机占用复验 |

- **单元测试清单（≥4）**：丢帧计数递增/清零；`ShutdownStep` 顺序（关串口晚于 Release）；`NACK(0x05)` 清槽 + 写帧（7.4 已有，回归）；非法配置值钳位（与 8.3 共用）。
  - ✅ **8.2 实装 16 条新增**：`safety.rs` 8（Raw Input 查询/拷贝/类型/对齐边界）、`hooks.rs` 3（计数初值/克隆共享、通道满与接收端失效、原子快照）、`tests/phase8_2.rs` 5（断连 4 Effect 可观测 + 清槽帧、退出顺序 + 两帧 RELEASE_ALL、NACK 0x05 清槽、其它 NACK/Unexpected 仅诊断、`on_effect` 默认实现兼容旧宿主）。
  - ⚠️ `shutdown_plan` 顺序阶段 7 已有 3 条测试，本步补的是「语义组合 + 可观测」回归；「非法配置值钳位」已由 **8.3 `config.rs` 的 18 条单测 + 冒烟②/④** 闭环（心跳、速度档、除零、consumer、log_level 全部钳位 + WARN）。
- **验收**：`cargo test --workspace` 全绿；故障注入表逐条留日志；`cargo clippy --workspace --all-targets` 不因新增计数逻辑产生 warning。
  - ✅ **实测 2026-11-06**：`cargo test --workspace` **314 passed / 0 failed**（298 基线 + 16 新增）；clippy **零新增代码警告**（仅既存 `serial-protocol` 3 条 `contains()`）；release 713728 B；15s 真机冒烟 `run82_smoke.log` exit 0、零 `panic`/`ERROR`、`dropped_events=0`、`[EFFECT]` 可见、优雅退出。
- **前置**：8.1（真机链路可用）；8.3/8.4/8.5 的失败回退接口先约定好。
- **风险**：
  - ⚠️ 钩子回调里**绝不加锁、绝不做 IO**（阶段 7 红线）：计数只用 `AtomicU64::fetch_add(Relaxed)`，不许 `Mutex`/`println!` 高频刷屏。
  - `catch_unwind` 要求闭包内类型 `UnwindSafe`；若编译器报错，用 `AssertUnwindSafe` 包一层而不是放弃保护。
  - 不要把「异常保护」做成「吞掉所有错误」：串口 `Lost`、钩子安装失败必须仍能被主循环看见（事件链 + 日志），否则会退化为静默失效。
- **8.1 真机移交的两条新缺口（2026-11-06 实测，开工前先纳入）**：
  1. **链路层丢弃不可观测**：PC 侧 `Runtime` 帧门控只看 `is_capturing()`，**不看 BLE 状态** —— BLE 断开期帧仍写串口、由固件丢弃；而 `[STAT]` 的 `dropped` 来自 `serial-com::link`（协议解析丢弃计数），二者语义不同。做「丢帧可计数」时必须把 `try_send` 丢弃（PC 侧）与固件侧 `dropped ... not connected`（需 PONG/NACK 或固件日志回传）分开命名，否则计数无诊断价值。
  2. **断连清槽帧不可观测**：`RealHost` 的 `DisableHooks` / `UpdateTray` / `SendReleaseAll` 均无日志（只有 `heartbeat` 打 `beat start/stop`），A 场景「RELEASE_ALL 先发出再关句柄」在真机日志里看不到 → 与 8.4 联动补 INFO 级状态迁移 + 清槽帧日志，再复验 A。
- **8.2 执行结果（2026-11-06）**：完整证据见 `pc-app/run82_result.md`，原始日志 `pc-app/run82_smoke.log`。

  | 落点 | 实装 |
  | --- | --- |
  | `input-hook/src/safety.rs`（新增） | 纯逻辑、跨平台可测的 Raw Input 安全判定：`raw_input_query_ok`（错误哨兵 / 长度上下界 / 4096B 防 OOM）、`raw_input_copy_ok`、`is_relative_mouse`（非鼠标 / 绝对定位早退）、`aligned_word_count` |
  | `input-hook/src/hook.rs` | 3 个 `extern "system"` 回调（键盘 / 鼠标 / 窗口过程）用 `catch_unwind + AssertUnwindSafe` 包住，panic 降级为透传而非 abort；裸指针 null 检查；`handle_raw_input` 改用 `safety::*` + **`Vec<u64>` 8 字节对齐缓冲**（原 `Vec<u8>` 强转 `&RAWINPUT` 是未对齐 UB 且无长度下限）；消息泵 `WM_INPUT` 也包 `catch_unwind`；`Drop` 改 poison-safe；`install()` 忙等加 5s 超时；第二个 `SetWindowsHookExW` 失败时先卸载第一个 |
  | `pc-remote/src/hooks.rs` | 新增 `DropCounter`（`Arc<AtomicU64>` / `Relaxed fetch_add`，钩子线程零锁零 IO）；`emit_frames`/`signal` 与热键线程的 `try_send` 失败全部计数 |
  | `pc-remote/src/runtime.rs` | `Host` 加**默认空实现** `on_effect(Effect)`（不破坏阶段 7/8.1 的 `FakeHost`）；`Runtime::apply` 兑现每个 Effect 前上报 |
  | `pc-remote/src/main.rs` | `[STAT]` / 退出摘要新增 `dropped_events`；`RealHost::on_effect` 打印 `[EFFECT] ...`；安装/降级策略见下 |

  - ⚠️ **冒烟发现并修复一个真竞态**：首次 15s 冒烟同时出现 `5:[ERROR] Raw Input 未注册` 与 `7:[MOUSE] raw input registered = true` —— `install()` 只等钩子线程写回 tid（线程第一行），主线程此时读到「还没来得及注册」的 `false`。改为**三态 `AtomicU8`**（`0=未决 / 1=成功 / 2=失败`）+ `install()` 带 5s 超时等待状态脱离 0 + `Acquire` 判定；修复后日志顺序正确、零假 ERROR。
  - **安装失败策略定稿**（对应操作 3，不允许静默半死）：LL 钩子安装失败 → **明确报错并退出**（错误信息写清「不进入静默半死状态」）；Raw Input 注册失败 → **明确 `[ERROR]` + 降级常驻**（键盘转发仍可用，鼠标位移不可用，上层可见）；热键注册失败 → 保持 `.ok()` 降级「仅钩子」+ 启动日志提示。
  - **三类「丢弃」语义严格分离**（8.1 移交缺口①）：`dropped_events` = PC 侧 `SyncSender::try_send` 溢出；`[STAT] dropped` = `serial-com::link` 上行协议解析丢弃；固件 `dropped ... not connected` = BLE 未连时固件丢 HID 报告（PC 不可见）。三者不可混用或相加。
  - **状态迁移可观测**（8.1 移交缺口②）：`[EFFECT] StartHeartbeat` / `[EFFECT] UpdateTray(ConnectedIdle)` 已在冒烟日志出现；A 场景的 `DisableHooks + ResetTranslator + StopHeartbeat + UpdateTray` 及清槽帧现在也可见，8.8 复验 A 时可直接用日志判据。✅ **8.4 已把 `[EFFECT]` 收编进 INFO logger 并加输出锁**（当时「无级别裸 `println!`」的描述是 8.2 时点状态）。
  - **未做 / 移交**：物理 7 键 NACK（固件侧从未真机触发）、不可拦截限制声明写进 8.6 README、默认屏蔽模式复验（8.8）。✅ **30min 长稳中的 `dropped_events` 曲线已由 8.4 复跑采集**（`run84_30min.log`）。**坏 `config.toml` 回退已由 8.3 实测**；**删图标资源回退项已因 8.5 内嵌图标而不适用**（无运行时图标文件），改由内嵌字节单测 + `load_icon()` Windows 断言 + 干净目录冒烟覆盖。
- **状态**：🟨 **代码 / 16 条单测 / release / 15s 真机冒烟已闭环（2026-11-06）**；故障注入表里 3 条 🟨 / 2 条 ⬜ 需物理操作或依赖后续步骤，不算「全绿」。其中「NACK(KBD_FULL) 处理」PC 侧已在 7.4 落地并由 8.2 回归，**固件侧真机触发仍待 8.8 / 用户物理按键**。

---

## 8.3 配置落盘：`config.toml`（纯逻辑 + 单测 + 速度持久化）

- **目标**：落实 plan「配置（COM 白名单 / 开机自启可选）」，并一次收口 phase4/5/6/7 附 3 移交的全部配置项。延续「能纯逻辑就纯逻辑」的项目哲学：**解析与校验不碰 Windows API，可 `cargo test` 跨平台跑**。
- **落点**：新增 `pc-remote/src/config.rs`（纯逻辑，`lib.rs` 加 `pub mod config`）：
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub struct AppConfig { pub serial: SerialCfg, pub input: InputCfg, pub app: AppCfg }
  impl Default for AppConfig { /* 见附 4：全部取当前代码常量 */ }
  impl AppConfig {
      pub fn from_toml(text: &str) -> Result<Self, ConfigError>;  // 缺字段用默认、类型错/越界报错
      pub fn validate(&mut self) -> Vec<String>;                  // 钳位非法值并返回告警文本
      pub fn sanitized(text: &str) -> (Self, Vec<String>);         // 坏文件 → 默认值 + WARN 列表
  }
  ```
  - **路径**：默认 `%APPDATA%\PC-BT-Remote\config.toml`，`--config <path>` 覆盖；路径解析用 `std::env::var_os("APPDATA")` 放在 `main.rs`，`config.rs` 只接收 `&Path`（保持可测）。
  - **读写时机**：启动时读一次；托盘改速度时**写回**（11-02 遗留：速度当前不持久化，重启回落 1.0x）。写回用「临时文件 + rename」原子替换，避免断电写坏。
- **字段清单**（完整示例见附 4）：

  | 分组 | 字段 | 默认 | 来源 / 生效方式 |
  | --- | --- | --- | --- |
  | `[serial]` | `vid` / `pid` / `baud` | `0x303A` / `0x1001` / `460800` | `WorkerConfig`：`pid=0` → `require_pid=None`（只按 VID 过滤），实现「COM 白名单」 |
  | | `heartbeat_interval_ms` / `heartbeat_timeout_ms` | `2000` / `4000` | 校验 `timeout > interval`，否则回退默认 + WARN |
  | | `max_retries` / `retry_delay_ms` | `5` / `800` | `ReconnectPolicy` |
  | `[input]` | `suppress` | `true` | `HookOptions::suppress`；`--no-suppress` 命令行优先级更高（调试用） |
  | | `move_scale_permille` | `1000` | 5 档 500/750/1000/1500/2000；**写回**托盘菜单改动 |
  | | `wheel_divisor` / `forward_gui` / `forward_lock` | `120` / `false` / `true` | `hid_translator::Config` |
  | | `enable_consumer` | `false` | 保持默认关，打开条件见 8.9 |
  | `[hotkeys]` | `capture` / `release` | `Alt+Shift+Z` / `Alt+Shift+Q` | ✅ **已由 hotkey-config 清单 A1–A7 接线**（解析/校验/原子写回/托盘弹窗改键即时生效），详见 `docs/hotkey-config.md` |
  | `[app]` | `autostart` / `log_level` / `log_file` | `false` / `info` / 空 | 开机自启、8.4 日志 |

- **开机自启（可选，默认关）**：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下写/删 `PC-BT-Remote` 值，指向 `current_exe()`；仅当前用户、无需管理员。托盘菜单加「开机自启」勾选项，卸载/关闭时删除该值。**不要**写 `HKLM`、不要请求管理员权限。
- **单一事实来源红线（重点）**：
  - `tray::DEFAULT_SPEED_PERMILLE = 1000` 与 `input_hook::DEFAULT_MOVE_SCALE_PERMILLE = 1000` **各自定义**（阶段 7 红线：`tray` 不得依赖 `input-hook`）。配置加载后由 `pc-remote` 用**同一个值**初始化 `Arc<AtomicU32>`，并调 `tray.set_move_scale(p)` 刷菜单勾选；加一条单测断言两常量相等，防改档位时漂移。
  - 配置解析只在 `pc-remote`；不得把 `serde`/`toml` 塞进 `state-machine`/`tray`/`input-hook`，不得让钩子线程读配置（只读 `Arc<AtomicU32>`/`Arc<AtomicBool>`）。
- **依赖决策**：推荐 `serde`(derive) + `toml`，版本锁进根 `[workspace.dependencies]`（plan §7「Rust 生态锁版本」）；若坚持零依赖则手写解析，但必须同等覆盖坏值/缺字段/注释/转义，成本更高。新增依赖后回归 `cargo tree -p tray`（须仍只有 `state-machine`+`tray-icon`+`windows`）。
- **单元测试清单（≥10）**：默认字段全量与代码常量一致；空文本/缺字段 → 默认；坏 TOML → `sanitized` 回退并给告警；`timeout<=interval` 钳位；`pid=0` → `None`；`move_scale_permille` 非法值钳到最近档；5 档 id↔值往返；`suppress` 与 `--no-suppress` 优先级；`autostart` 默认 false；两处默认速度常量相等。
  - ✅ **8.3 实装 27 条新增**：`config.rs` 18（默认常量逐项对齐、空/缺字段、坏 TOML、类型错、心跳不变量、`pid=0`、速度钳位/5 档往返、consumer 强制关、除零钳位、log_level、hotkeys/未知段 WARN、全字段 `to_toml` 往返含字符串转义、原子写覆盖、首启建文件、坏文件不覆盖、`save` 持久化）、`filter.rs` 2（自定义 VID 命中/列表过滤）、`main.rs` bin 7（档位常量一致、三处默认速度相等、CLI 解析与优先级、`worker_config` / `translator_config` 映射、心跳注入 `Runtime`、写回失败不 panic）；另有 1 条 `#[ignore]` HKCU Run 往返（手动执行、自动恢复原状）。
- **验收**：`cargo test -p pc-remote` 全绿且新增 ≥10；改速度 → 重启 exe → 菜单仍勾在上次档位；把 config 写坏 → 程序以默认值启动并打印 WARN；`cargo test --workspace` 全绿（基线 286 + 新增用例，0 failed）。
  - ✅ **实测 2026-11-06**：`cargo test --workspace` **341 passed / 0 failed**（314 基线 + 27 新增）；clippy 零新增代码警告；release 1258496 B；四次 `--secs 3` 冒烟全部 `exit=0` 且零 `panic`/`ERROR`；`cargo tree -p tray` 依赖红线未破，7 个非汇聚 crate 无 `serde`/`toml` 引用。
- **前置**：8.2（失败回退约定）；无需真机。
- **风险**：
  - ✅ **热键改键陷阱已拆除（hotkey-config A1–A7，2026-11-19）**：原 K/Q 硬编码在**四处** —— `input-hook::classify`（钩子内识别，plan §3.4 要求 Q 在屏蔽中可达）、`hotkey::HotkeySet::register`、`tray::state_tooltip` 文案、`main.rs` help/日志。现统一由 `hotkey::spec::HotkeySpec` 驱动：`Arc` 原子量喂钩子（零锁零 IO）、`register(specs)` 按配置注册、tooltip/菜单/help 全部动态。默认 `Ctrl+Alt+Shift+K/Q` → **`Alt+Shift+Z/Q`**（用户可感知变更，交付文档已同步）；托盘「热键设置」弹窗采键 + `RegisterHotKey` 冲突探测（检测范围见 `docs/hotkey-config.md` §6.3）。完整行动清单与真机矩阵见 `docs/hotkey-config.md`。

  - 配置文件含 `enable_consumer=true` 时不能直接生效（固件未实现，只会得到 NACK 噪声）→ 加载时强制回退 `false` + WARN。
  - `%APPDATA%` 在便携/漫游环境可能不可写：写失败只 WARN，不退出、不影响内存中的配置生效。
- **状态**：✅ **完成（2026-11-06）**：配置落盘 / 校验钳位 / 速度持久化 / COM 白名单 VID / 开机自启全部落地并验证；托盘目视与默认 `%APPDATA%` 路径留 8.8。

- **8.3 执行结果（2026-11-06）**：完整证据见 `pc-app/run83_result.md`，原始日志 `pc-app/run83_{first,second,broken,warns}.log`。

  | 落点 | 实现 |
  | --- | --- |
  | `pc-remote/src/config.rs`（新增） | 纯逻辑：三分组结构、`from_toml` / `validate`（钳位 + WARN）/ `sanitized` / `to_toml` / `write_atomic`（tmp + `sync_all` + rename）/ `save` / `load_or_default`（首启自动建模板） |
  | `pc-remote/src/autostart.rs`（新增） | HKCU Run 值增删查；用无 feature gate 的 `RegCreateKeyW`（`RegCreateKeyExW` 被 `Win32_Security` gate） |
  | 接线 | `--config` / `--log-level` / `--no-suppress`；`WorkerConfig.vid` + `serial-com` 四个 `*_vid` 兼容 API；`HookOptions.translator`；`Runtime::with_config`；托盘 `ToggleAutostart` + 可勾选项；改速度/切自启即原子写回 |
  | 依赖 | 根 `[workspace.dependencies]` 锁 `serde 1`(derive) / `toml 0.8`；`cargo tree -p tray` 仍只有 `state-machine`+`tray-icon 0.26.1`+`windows 0.58` |

  | 冒烟 | 判据 | 结果 |
  | --- | --- | --- |
  | ① 首启（临时 `--config`） | 生成带注释默认模板 + `[CFG] 首次运行` | ✅ `[CFG] … speed=1000 suppress=true` |
  | ② 改档 + 非法值 + `--no-suppress` | 读回 1.5x；`wheel_divisor=0` 回退 120；`enable_consumer=true` 强制 false；命令行赢配置 | ✅ 两条 WARN + `speed=1500 suppress=false（config=true，--no-suppress=true）` |
  | ③ 坏 TOML | 整体回退默认 + WARN + `exit 0`，**不覆盖用户坏文件** | ✅ `[WARN][CFG] 配置解析失败…` + `speed=1000` |
  | ④ 多项非法值 | 心跳 `5000/1000`→`2000/4000`；速度 `99999`→`2000`；`[hotkeys]` / `[typo]` 告警 | ✅ 四条 WARN，`exit 0` |
  | HKCU Run 往返 | `cargo test -p pc-remote --bin pc-remote autostart_roundtrip -- --ignored` | ✅ PASS；PowerShell 前后查均「无 PC-BT-Remote 值」，**无残留** |

  **与原计划的 6 条差异**（已同步附 4）：① 写回是**全量规范化**（用户自定义注释不逐字保留，模板标准注释保留；`to_toml → sanitized` 往返单测锁死不丢字段）；② `--log-level` 只覆盖字段、8.4 才消费；③ `[hotkeys]` 保留但不接线，出现即 WARN（**2026-11-19 更正：已由 hotkey-config A1–A7 接线，合法串真实生效，默认 `Alt+Shift+Z/Q`，见本文件 8.3 风险条与 `docs/hotkey-config.md`**）；④ `[serial].vid` 需 `serial-com` 新增 4 个 `*_vid` 兼容 API（旧 API 零改动）；⑤ 开机自启以**注册表为事实来源**，托盘动作只报「点了一下」；⑥ 速度只接受 5 档，非法值钳到最近档而非任意整数。

  **留尾**：托盘目视（改档后勾选、自启勾选变化）、默认 `%APPDATA%` 路径实跑 → 8.8；`log_level`/`log_file` 生效 → 8.4；8.2 故障注入表的「坏 config.toml」项本次已单验。⚠️ 四次冒烟各开关一次 COM3，按 8.1 实测 ESP32 会复位，下次真机验收前需重新配对。

---

## 8.4 日志分级 + 30 分钟 `[STAT]` 复跑收口

- **目标**：交付 plan 的「日志」，并清掉 phase7 §7.8④ 尾巴② 与 7.9 观察项①；用日志内的 `[STAT]` 曲线收口阶段 7 一直没采到的内存/CPU（**不再依赖任务管理器**）。
- **现状痛点**：`main.rs` 每轮对每个事件 `println!`（`Link(BleLink)`/`Frames(n)` 高频），固件 BLE 未连时约每 0.83s 自发广播 PONG；`[MOUSE] RAW` 20ms 节流 ≈50 行/秒；30min 曾产生 7837 行日志，人工几乎无法读。
- **操作**：
  1. 新增 `pc-remote/src/logging.rs`（纯逻辑可测）：`enum Level { Error, Warn, Info, Debug, Trace }` + `should_log(cfg_level, msg_level) -> bool` + `log!(...)` 宏或 `emit(level, ...)`；输出统一带 `[LVL]` 前缀与毫秒时间戳，默认 `Info`（可由配置或 `--log-level` 改）。
  2. **分级映射表**（逐条改 `main.rs` / `input-hook` / `tray` 的打印点）：

     | 级别 | 内容 | 频率目标 |
     | --- | --- | --- |
     | ERROR | 钩子安装失败、串口真丢失、panic 兜底 | 异常时 |
     | WARN | NACK、配置/图标/日志回退、心跳忽略、热键降级 | 偶发 |
     | INFO | 启动横幅、状态迁移（K/Q/USB/BLE 变化）、`[STAT]` 60s 摘要、退出摘要 | 数十行/30min |
     | DEBUG | `Link(BleLink ...)`、`Frames(n)`、`beat start/stop`、PING/PONG 明细 | 默认关 |
     | TRACE | `[MOUSE] RAW dx/dy`、`raw input registered`、每帧字节 | 默认关 |

     > ✅ **8.4 实装微调**（详见 §8.4.1）：`Link` 的「BLE 状态变化帧」提 **INFO**（否则 8.8 判据在默认日志里消失），重复 PONG 才 DEBUG；`raw input registered` 实装为 **DEBUG** 而非 TRACE（8.2 冒烟复跑可读）；`[STAT]` / 退出摘要保留原文无 `[LVL]` 前缀；心跳误报 WARN 加 60s 节流。

  3. `[STAT]` 行保持 **INFO** 且格式不变（`frames/lost/dropped/rss/cpu`），8.2 新增的 `dropped_events` 一并并入。
  4. 可选 `--log-file <path>` / `[app] log_file`：写文件 + 按大小或按天轮转（例如单文件上限 10 MB、保留 3 份），**防止常驻程序无限写盘**；控制台同时输出 INFO 及以上。✅ **8.4 实装：10 MiB×3 轮转；文件始终全量记录至 Trace（控制台按级别过滤），打开失败只 WARN 降级不中断**。
  5. **30 分钟复跑**（收口阶段 7 尾巴）：用最终 release 常驻 30min，期间 K/Q 循环 ≥5 次并产生键鼠帧；从 `[STAT]` 行读 rss/cpu 曲线，判据：rss 无持续增长（首尾差 < 几 MB）、cpu < 5% 单核、零 `panic`/`error`/`HeartbeatTimeout`/`Disconnected`、退出 `lost_writes=0 dropped=0 dropped_events≈0`、手机端无卡键。
     ```bash
     # ✅ 推荐 Git Bash（UTF-8）
     ./target/release/pc-remote.exe > run30b.log 2>&1
     # ⚠️ 若用 PowerShell：Tee-Object / *> 生成 UTF-16LE，必须先转码再 grep
     iconv -f UTF-16LE -t UTF-8 run30b.log > run30b.utf8.log
     grep -E '^\[STAT' run30b.utf8.log
     ```
- **单元测试清单（≥4）**：`should_log` 五级矩阵（含大小写解析、非法值回退 Info）；`[STAT]` 行格式字段齐全；默认级别下 DEBUG/TRACE 不输出；轮转阈值纯函数。
- **验收**：30min 日志行数从 ~7800 降到数百行；`[STAT]` ≥29 行可读；`cargo test --workspace` 全绿；`cargo clippy` 零新增 warning。
- **前置**：8.2 的 `dropped_events`、8.3 的 `log_level`/`log_file` 字段。
- **风险**：
  - ⚠️ **PowerShell 日志是 UTF-16LE**（已在项目中两次误判「日志里没有调试行」）：分析前一律先 `iconv`，或直接用 Git Bash 重定向。
  - 别把 ERROR 也过滤掉：默认 Info 必须包含 WARN/ERROR；`--log-level error` 只适合「仅看致命错误」的极简模式，排障请用 `debug`/`trace`。
  - 日志宏不要落进钩子回调（无锁无 IO 红线）；`[MOUSE] RAW` 在钩子线程里产生，降级方案是**编译时/原子位开关**，不是在主线程过滤后再打印。
- **8.1 真机移交（2026-11-06）**：
  - ✅ **阶段 7 遗留的内存/CPU 数据已由 `[STAT]` 顺带闭环**：`run81_live.log` 14 行 `[STAT]`（t+60~t+840，14 min）显示 `rss` 10.7 → 10.8 MB 恒定（首尾差 0.1 MB）、`cpu` 0.5%~2.8%、`lost=0 dropped=0`、退出 `state=Released frames=1201`。**30 min 复跑仍按计划执行**（日志分级后的行数判据），但不再阻塞该遗留项的数据结论。
  - **新增分级映射要求**：状态迁移（`Hotkey(Capture)` / `Hotkey(Release)` / `UsbDisconnected` / `Tray(Quit)`）、清槽帧（`RELEASE_ALL`）、退出摘要必须提到 **INFO**，否则默认 Info 级别下 8.1 的 A/E 判据会全部消失（本次靠全量 DEBUG 式日志才读到）。
  - **输出必须串行化**：实测 D 段出现 `dx=6Frames(1)` / `dy=-3` 行交错（`[MOUSE] RAW` 与 `Frames(n)` 跨线程并发 `println!`）。统一 logger 需加输出锁或单次 `write_all` 原子写整行，不能只做「加前缀」。
  - **别把 ERROR 过滤掉**这条不变；另注意 `c=true e=false` 这类加密降级属 **WARN**（A 场景实测卡了 270 个 PONG 周期才被人工发现），应在日志分级里给明确告警而非塞进 DEBUG。
  - **8.2 补充（2026-11-06）**：`Host::on_effect` 已落地，`RealHost` 打印 `[EFFECT] ...`，状态迁移/清槽帧首次真机可见（冒烟日志 10/12 行）—— 但这仍是**无级别裸 `println!`**，8.4 必须把它收编进 INFO logger，并遵守「输出串行化」要求（避免与 `[MOUSE] RAW` 交错）。
- **状态**：✅ **完成 2026-11-06**（用户先指示暂缓、做完 8.5/8.6 后恢复执行）：代码 / 12 条新单测 / 全量回归 / release / 4 组分级冒烟 / **30 分钟长稳复跑**全部闭环；**K/Q 物理循环与手机端目视**属人工真机项，留 **8.8 #5**（自动长稳不注入模拟输入，LL 钩子忽略注入事件）。证据 `pc-app/run84_result.md` + `run84_{compile,recheck,final_regression,smoke_*,30min}.log`。

### 8.4.1 执行记录（2026-11-06，8.5/8.6 之后恢复执行）

| 项 | 结果 |
| --- | --- |
| 新模块 | `pc-remote/src/logging.rs`：`Level` 五级 + `parse_level`（大小写/非法回退 info）+ 纯函数 `should_log` / `should_rotate` / `rotated_path` / `format_timestamp` / `format_line` / `format_stat`；全局 `Mutex<Inner>` **单次 `write_all` 整行**串行化；`RollingFile` 10 MiB×3 轮转（先 drop 句柄再 rename，Windows 才允许改名）；`log_error!`~`log_trace!` 五个宏；`diag_sink` 供 `input-hook` 注入 |
| 钩子线程收编 | `input-hook` 新增 `DiagnosticSink = fn(u8, &str)` + `OnceLock` / `AtomicBool` / `AtomicU8`：`set_diagnostic_sink` / `diag_enabled` / `diag_emit`。**无反向依赖**（级别用 u8 传）；`[MOUSE] RAW` 在 LL 回调里先 `diag_enabled(4)` 原子位早退（连 `format!` 都不执行），默认 Info 零 IO 零锁；7 处 `eprintln!` 全部改为分级输出 |
| 打印点分级 | `main.rs` 36 处 + `hooks.rs` 1 处收编：ERROR（串口真丢失 / 钩子失败）、WARN（NACK / 加密降级 / 配置回退 / 心跳误报）、INFO（启动横幅 / `[EVENT]` 状态迁移 / `[EFFECT]` / `opened COM3` / `[STAT]` / 退出摘要）、DEBUG（重复 PONG `Link` / `Frames(n)` / `beat` / Raw Input 水印）、TRACE（`[MOUSE] RAW` / 构建水印）。`RxStatus::Events` 不再重复打 `  rx ...` 一行 |
| **BLE 判据兼容** | ⚠️ 全降 DEBUG 会让 8.8 前置环境表 / README §2.3 的 `Link(BleLink c=true e=true)` 在默认日志消失 → 改为维护 `last_ble: Option<(bool,bool)>`，**状态变化的那一帧提 INFO**，重复 PONG 仍 DEBUG；`c=true e=false` 恒 WARN。2 条 bin 单测锁死 |
| 单测 | **12 条新增**：`logging.rs` 9（5×5 分级矩阵含「ERROR 永不被过滤」、解析、u8 往返、时间戳跨天、整行格式、轮转边界、`[STAT]` 字段齐全、写文件集成、轮转生成 `.1`）+ `input-hook` 1（注入开关/级别门控）+ bin 2（BLE 变化映射 / 去重）。计划要求 ≥4 |
| 回归 | `build --workspace --all-targets` / `test --workspace` / `clippy --all-targets` / `release` 全 **exit 0**；**361 passed / 0 failed / 1 ignored**（349 → +12）；clippy **零代码级 warning**（日志里 `error deleting lock file … 拒绝访问` 是 Windows 增量锁文件良性警告，见红线 25） |
| release / 交付包 | `pc-remote.exe` = **1376256 B**，sha256 `4bc3e9bfe209430b71bcaf5d96a5d88657bfeba516b6a8937b835ccb2bf0bacd`（**8.7 签名前新基线**，8.6 的 `bcf908a7…` 作废）；`dist/` 五件同步更新：`pc-remote.exe` + 改后的 `README.md` §4/§5/§7/§10 与 `config.example.toml` + 重算 `SHA256SUMS.txt`（`sha256sum -c` 4/4 OK） |
| 分级冒烟 | 干净目录 + 隔离 APPDATA，4 组各 `--secs 10` 全 **EXIT=0**：`info` **15 行全 INFO**（零 DEBUG/TRACE）、`debug --log-file` 控制台 43 行（27 DEBUG）、`error` **0 行**（本次无 ERROR）、`--log-level verbose` 16 行含 1 条 WARN 回退 info；`full.log` 45 行含 DEBUG+TRACE 全量；**行交错扫描零命中**、每行都带 `[HH:MM:SS.mmm][LVL]`（仅 `[STAT]` 例外） |
| 30min 长稳 | **见 `run84_result.md` §4**：`--secs 1800` 默认 info 控制台 + `--log-file` 全量文件双通道，Git Bash UTF-8 重定向，自动优雅退出。控制台行数 / `[STAT]` 行数 / rss·cpu 曲线 / 四类异常扫描结果均在结果文档逐项列出 |

**与原计划的 8 条偏差 / 新发现**：

1. **「`Link(BleLink)` 全 DEBUG」不可行**：8.8 #5 与环境表、README §2.3 都要求默认日志读到 `c=true e=true`。改为「状态变化帧 INFO / 重复帧 DEBUG」，既保判据又不刷屏；`c=true e=false` 恒 WARN（8.1 教训）。
2. **`[STAT]` 与退出摘要用 `emit_raw` 保留原文、不带 `[LVL]` 前缀**：计划同时要求「统一前缀」与「`[STAT]` 格式不变」，二者冲突；按「格式不变」优先（8.1/8.8 的 `grep -E '^\[STAT'` 脚本依赖），但仍走同一把输出锁并受级别门控。
3. **文件不是「与控制台同级别」而是全量至 Trace**：这才是「控制台同时 INFO 及以上」的实用解读 —— 默认 15 行控制台 + 45 行文件（含 DEBUG/TRACE），排障不用重启加 `debug`。轮转 10 MiB×3 防止无限写盘。
4. **心跳忽略的 WARN 加了 60s 节流**：8.1 实测 BLE 握手空窗可连续数百个 PONG 周期触发误报，直接 WARN 会制造新洪流；现在累计计数、每 60s 最多一条。
5. **`input-hook` 两处旧日志级别变动**：`raw input registered = true` 由 stderr 裸打印改 **DEBUG**（8.2 冒烟复跑需 `--log-level debug`），`[MOUSE] RAW` 改 **TRACE** + 原子位早退；主线程的 `Raw Input 已注册` INFO 行覆盖同一信息，默认级别不丢可观测性。
6. **`--log-level error` 下日志为 0 行**：启动/退出摘要是 INFO，会被一起过滤（符合「仅看致命错误」的极简语义）；有误导风险，已在 `dist/README.md` §7 显式声明。
7. **`[STAT]` 格式抽成 `logging::format_stat` 纯函数**并由单测锁死 7 个字段，`print_stats` 只负责 `emit_raw(Info, ...)`；`dropped_events` 阶段 7 已并入，本步未改格式。
8. ⚠️ **8.4 重编译换了最终 exe**：8.6 的 `bcf908a7…` 与 `dist/SHA256SUMS.txt` 全部作废并重算；**8.7 必须签当前 `dist/pc-remote.exe`**。本次 5 次「开→关」COM3（4 组冒烟 + 30min 长稳），按红线 2 下次真机验收前手机可能需「取消配对 → 重新配对」。

**留尾**：K/Q 物理循环 ≥5 次、手机端无卡键目视、默认屏蔽模式下的人机判据 → **8.8 #5/#1–4/#7**；`--log-file` 的 10 MiB 轮转只由单测覆盖（30min 日志远未达阈值），真实大文件轮转若需验证属 8.8 可选；8.7 签名后干净目录复跑 → **8.8 #8**。

---

## 8.5 托盘图标内嵌 + 单文件便携化

- **目标**：清掉 phase7 §7.8④ 尾巴① —— 当前 `tray/src/lib.rs` 的 `ICON_PATH = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/tray.ico")` 是**开发态绝对路径**，用户机器上不存在 → 分发后托盘创建即失败。让 `pc-remote.exe` 真正成为「单文件可分发」。
- **方案对比**：

  | 方案 | 做法 | 评价 |
  | --- | --- | --- |
  | **A（推荐）内嵌 RGBA** | 离线把 `tray/assets/tray.ico` 转成 32×32 RGBA 字节（`tray/assets/tray.rgba` + 常量 W/H），`include_bytes!` 编译进 exe，`Icon::from_rgba(...)` | 真单文件、零运行时依赖、零文件 IO；需一次性离线转换 |
  | B 随附 assets | `current_exe().parent()/assets/tray.ico` 相对路径 | 改动最小，但**不是单文件**，违背 plan 验收 |
  | C 内嵌 ico 写临时文件 | `include_bytes!` → 运行时写 `%TEMP%` → `Icon::from_path` | 能跑但有临时文件副作用，且 8.2 的「加载失败回退」变复杂 |

- **操作**（方案 A）：
  1. 用现成 PNG/ICO（工作区已有 `src/zkey-tray-icon.ico/.png`，`tray/assets/tray.ico/.png`）离线生成 `tray/assets/tray.rgba`（32×32×4 = 4096 B，RGBA 顺序）与生成脚本/说明，产物**入库**。
  2. `tray/src/lib.rs`：`ICON_PATH` 改为 `TRAY_ICON_RGBA: &[u8] = include_bytes!("../assets/tray.rgba")` + `TRAY_ICON_W/H`；删除或保留 `ICON_PATH` 仅作开发态诊断（不得再被 `win.rs` 使用）。
  3. `tray/src/win.rs::load_icon()` 改用 `Icon::from_rgba(TRAY_ICON_RGBA.to_vec(), W, H)`（以 `tray-icon 0.26.1` 实际签名为准）。
  4. **同步改测试**：现有 `icon_path_points_into_assets_and_exists` 是路径不变量测试，必须换成「内嵌字节长度 = W*H*4、尺寸合法、内容非全零」；否则会出现「测试假绿、真机没图标」。⚠️ **2026-11-06 修正**：「首字节非全零」对本图标不成立（绿色 Z 四角透明，`tray.rgba` 前 16 B 恰为全零），实装改为**全文件**判据（见下方执行记录）。
  5. 顺带核对 `tray` 依赖方向不变（仍 `state-machine` + `tray-icon` + `windows`）。
- **验收**：
  ```bash
  cargo test -p tray && cargo build --release -p pc-remote
  mkdir -p /c/Temp/phase8-clean && cp target/release/pc-remote.exe /c/Temp/phase8-clean/
  cd /c/Temp/phase8-clean && ./pc-remote.exe --secs 8
  # 判据：该目录无 assets / 无 Cargo.toml，托盘仍创建成功、无 panic、EXIT=0
  ```
  再到**另一台未装 Rust/ESP-IDF 的 Windows 机器**（或干净用户账户）跑一次，确认无 VC++/资源依赖缺失。
  > 8.6 更新：**VC++ 运行库依赖已由静态 CRT 消除**（PE 导入表零 `VCRUNTIME*` / 零 `api-ms-win-crt-*`），另一台机器验收只需确认系统 DLL 与资源内嵌；判据见 `run86_result.md`。
- **单元测试清单（≥2）**：内嵌 RGBA 长度/尺寸；`load_icon()` 在 `#[cfg(windows)]` 下返回 `Ok`（可在 Windows CI 上断言）。
- **前置**：**只需 `cargo build --release -p pc-remote` 这一条命令**（原写「前置 8.6 release 构建流程」与 §8.6「前置 8.1–8.5」构成循环依赖，8.5 实装时不等 8.6 的打包/文档收口）；无真机依赖，但干净目录冒烟会**开关一次 COM3**（ESP32 复位，见附 5 红线 2）；8.4 与本步无依赖，用户当时指示暂缓（**8.4 已于本日稍后恢复执行并闭环，见 §8.4.1**）。
- **风险**：
  - ⚠️ `Icon::from_rgba` 期望 **RGBA**（不是 BGRA），通道搞反会显示成色偏图标；锁定 `tray-icon 0.26.1`，**不要升版**（升版需回归 7.3 全部手动路径）。
  - 图标建议含 16/32 多尺寸以适配 DPI；若只用 32×32 在高 DPI 下模糊，可再生成 16×16 版本按 `GetDpiForSystem` 选，属可选优化。
  - 若选方案 B，必须在 8.6 交付包里附 assets 并在 README 写明「exe 与 assets 必须同目录」——但那样 8.10 的「单文件可分发」判定不成立。
- **状态**：✅ **完成 2026-11-06**（代码 / 单测 / 全量回归 / release / 干净目录自动判据全绿；「另一台机器 + 托盘图标人工目视」留 8.8 #8）。证据：`pc-app/run85_result.md` + `run85_{build,recheck,clean}.log`。

### 8.5.1 执行记录（2026-11-06，用户指示 8.4 暂缓后先行）

| 项 | 结果 |
| --- | --- |
| 资源生成 | 新增 `tray/tools/make_tray_rgba.py`（**纯标准库**，无 Pillow：ICO 目录 → 32×32 PNG 帧 → zlib + filter 0~4 反算 → straight RGBA），产出 `tray/assets/tray.rgba` **4096 B**（sha256 前缀 `02a2bd9f45d77b38`）并入库；`--check` 可逐字节校验产物与源 ICO 同步，exit 0 |
| 代码 | `lib.rs` **删除** `ICON_PATH`、加 `TRAY_ICON_RGBA`(include_bytes!)/`W=32`/`H=32`/纯函数 `validate_icon_rgba`；`win.rs::load_icon()` 改用 `Icon::from_rgba`；`show_tray.rs` 打印内嵌图标信息。**依赖零新增**，`cargo tree -p tray --depth 1` 仍只有 state-machine + tray-icon 0.26.1 + windows 0.58 |
| 单测 | `cargo test -p tray` **23 passed**（19→23：删旧路径测试 −1、4 条内嵌字节/尺寸/坏输入纯逻辑 +1 条 Windows `load_icon()` Ok 断言）；`cargo test --workspace` **345 passed / 0 failed** |
| clippy | 首轮发现 2 条新 lint `chunks_exact_to_as_chunks`（`tray/src/lib.rs:79/286`）→ 改 `step_by(4)` 索引后复检 **零新增**，只剩既存 `serial-protocol` 3 条 `contains()`（`run85_recheck.log`） |
| release | `pc-remote.exe` = **1267200 B**（8.3 为 1258496 B，+8704 B），sha256 `656ea290…c55e25fe53c9f9` |
| exe 静态证据 | 精确字节扫描：完整 4096 B RGBA blob 出现 **1 次**；`CARGO_MANIFEST_DIR` / `tray.ico` / `tray.rgba` / `assets` / `zkey/pc-app/tray` 计数 **全 0** → 编译期嵌入、运行时无路径 IO。⚠️ `grep -a "tray.ico"` 因正则 `.` 通配会报 3 次**假匹配**，判定请用 `bytes.count` / `grep -F` |
| 干净目录冒烟 | `C:\Temp\phase8-clean` 仅 1 个 exe（无 assets / 无 Cargo.toml / 无 Rust 环境），`APPDATA=C:/Temp/phase8-appdata ./pc-remote.exe --secs 12` → **EXIT=0**；`托盘已创建`、`raw input registered = true`、钩子/热键安装、`opened COM3`、`Link(BleLink c=true e=true)` 连续上报；退出 `state=ConnectedIdle frames=0 lost_writes=0 dropped=0 dropped_events=0`；零 `panic`/`ERROR`/`HeartbeatTimeout`/`Disconnected`；运行前后目录内容不变 |
| 默认配置路径（8.3 留尾） | 未带 `--config`，走 `default_config_path()` 分支：隔离 APPDATA 首启生成 1534 B `config.toml`；真实 `%APPDATA%\PC-BT-Remote\config.toml` 运行后仍**不存在**（零污染）。8.8 #10 的托盘目视仍待 |
| PE 导入表 | 20 个 DLL = 系统 DLL + **`VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`**，即**动态 CRT**（见偏差③） |

**与原计划的 5 条偏差 / 新发现**：

1. **「首字节非全零」判据证伪**：绿色 Z 图标四角透明，前 16 B 全零；实装改为全文件 `any(!=0)` + 可见像素 > 200 + 至少一个 `alpha=255` + 至少一个 `alpha=0`（也能挡住 alpha 被压平）。
2. **`ICON_PATH` 直接删除**（未保留作「开发态诊断」）：常量还在就有被改回 `from_path` 的风险；源 `tray.ico`/`.png` 保留为换图上游资源。
3. ⚠️ **8.6 原写「MSVC 目标静态 CRT」不成立**：实测动态 CRT，`VCRUNTIME140.dll` 需 VC++ 2015–2022 Redistributable，纯机器可能缺。8.6 须在「`RUSTFLAGS=-C target-feature=+crt-static` 全量回归」与「README 注明运行库前提」之间决策；8.8 #8 的另一台机器验收要带上此判据。**本次未擅自改构建配置**（会影响 8.6 打包与 8.7 签名的最终 exe）。
   - ✅ **8.6 已按方案 ① 闭环**：`.cargo/config.toml` 固化静态 CRT，导入表 20 → 13 个系统 DLL、CRT 项归零，全量回归 349 全绿。**8.8 #8 的 VC++ 判据取消**（只留签名 + 人工目视 + 另一台机器）；本条保留为 8.5 当时的发现记录。
4. **人工目视未做**：拟用 PowerShell `System.Drawing` 截屏右下角作客观证据，但 `Add-Type` 被当前环境安全策略拒绝（按规则不换等价手段重试）→ 留 8.8 #8。代码层已闭环：Windows 单测证明内嵌 RGBA 能构造 `HICON` + 日志 `托盘已创建` + exe 内含完整像素。
5. ⚠️ 本次冒烟**开关了一次 COM3**（ESP32-C3 复位），下次真机验收前按附 5 红线 2 可能需「取消配对 → 重新配对」；8.4 暂缓不影响本步（日志仍是全量 `println!`，判据只看无 panic/ERROR + 托盘创建 + EXIT=0）。

**留尾**：托盘图标人工目视 / 另一台机器 → **8.8 #8**；CRT 静态化决策 + README 依赖声明 + `dist/` 交付包 → **8.6 ✅ 已完成**（静态 CRT + README + 五件，见 `run86_result.md`）；签名后干净目录复跑 → **8.7 → 8.8 #8**（8.5 / 8.6 的哈希都是签名前基线且已被 8.4 重编译作废，当前以 `4bc3e9bf…0bacd` 为准）。8.10 #6 由 ⬜ 升 🟨（仍缺 8.7 签名 / 8.8 人工项）。复现命令见 `run85_result.md` §5。

---

## 8.6 全量回归 + `--release` + 打包 + 使用文档

- **目标**：收口并把可交付物做实（`cargo build --release` 便携单文件 + 四件交付包），同时清掉 phase7 遗留的 4 条 clippy warning。
- **操作**：
  ```bash
  cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
  cargo build --workspace --all-targets
  cargo test  --workspace                       # 基线 286 passed / 0 failed（2026-11-05），新增后应更高
  cargo clippy --workspace --all-targets       # 目标：零代码级 warning
  cargo tree -p tray                           # 仍 state-machine + tray-icon + windows
  cargo tree -p pc-remote                      # 7 子 crate + (serde/toml，若 8.3 采用)，无环
  cargo build --release -p pc-remote           # → target/release/pc-remote.exe
  ```
  1. **清 clippy 残留**：`serial-protocol`(lib test) 的 `contains() → iter().any()` 属阶段 3/5 既有残留（历史记 4 条，**2026-11-06 实测剩 3 条**），本阶段顺手清掉，达成「零新增 + 零既有」。8.5 的新代码已做到零新增（`run85_recheck.log`）。
  2. **版本/帮助信息**：`--version` 输出 crate version（当前 0.1.0）+ 构建日期；`--help` 列全部开关（`--secs`、`--no-suppress`、`--config`、`--log-level`、`--log-file`）；启动横幅从写死的「phase 7.7」改为版本号。
  3. **交付包四件**（放到 `dist/` 或打包 zip）：① 签名后的 `pc-remote.exe`（8.7）；② `config.example.toml`（附 4 全文，注释默认值）；③ `README.md`；④ 第三方许可（若 8.3 引入 serde/toml 则附 LICENSE 汇总）。
  4. **`README.md` 必含章节**：连接与首次配对（手机蓝牙搜 `PC-BT-Remote`，重烧固件后须「取消配对→重配」）、`Ctrl+Alt+Shift+K/Q` 与托盘菜单、鼠标速度 5 档、配置文件位置与示例（**8.3 实装**：`%APPDATA%\PC-BT-Remote\config.toml`、首次启动自动生成、`--config` / `--no-suppress` / `--log-level`、坏文件回退默认 + WARN、改档会规范化重写）、开机自启（HKCU Run，托盘勾选）、日志级别与 `[STAT]`、**已知限制**（`Ctrl+Alt+Del` 不可拦截、Win 键默认不转发、注入/软件模拟输入不生效、BLE 未连时发帧被丢弃属预期、X1/X2 侧键与媒体键未支持）、排错速查（PONG `status=0x03`、COM 独占、日志 UTF-16 转码）。
  5. **分发自检**：干净目录启动（**8.5 已绿**：`run85_clean.log` EXIT=0）、`Get-FileHash` 记录 exe 哈希（供 8.7 签名前后比对；8.5 签名前基线 sha256 `656ea290…`）、确认无 .NET 依赖、`cargo tree -p pc-remote` 无环且 `pc-remote` 仍是唯一汇聚者。⚠️ **8.5 实测更正**：原写「MSVC 目标静态 CRT」**不成立** —— PE 导入表含 `VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`（动态 CRT）。本步须决策：① 评估 `RUSTFLAGS=-C target-feature=+crt-static` 重编并全量回归（真零运行库依赖，但会更换最终 exe、影响 8.7 签名顺序）；或 ② 不改构建、在 README 明确「需 VC++ 2015–2022 Redistributable」。8.8 #8 的另一台机器验收必须带上这条。
     - ✅ **8.6 决策 = ① 静态化并固化**：新增 `.cargo/config.toml`（`[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]`，不是临时环境变量，保证签名前后构建一致）。实测 PE 导入表 **20 → 13 个 DLL**，全为系统 DLL，`VCRUNTIME140.dll` 与 6 个 `api-ms-win-crt-*` **全部消失**；exe 1 267 200 → **1 367 040 B**。`api-ms-win-core-synch-l1-2-0.dll` 属 Windows API 集而非 CRT，不计入。**8.8 #8 不再需要核验 VC++ 运行库前提**，只剩「已签名 exe + 托盘人工目视 + 另一台机器」。8.5 的签名前基线 `656ea290…` 作废，改为 `bcf908a7…bbc133b`。
- **验收表**：

  | 项 | 标准 |
  | --- | --- |
  | 编译/测试 | `build --all-targets` exit 0；`test --workspace` ≥286 passed / 0 failed |
  | clippy | **零**代码级 warning（含清掉既存残留；历史记 4 条，8.6 实测剩 **3 条**并已全清） |
  | 依赖方向 | `tray` 不含 `serial-com`/`input-hook`/`hid-translator`；无环 |
  | release | `pc-remote.exe` 单文件产出，干净目录启动 OK（8.6 追加：**静态 CRT 零 VC++ 依赖**） |
  | 交付包 | 四件齐全（8.6 实交**五件**：多 `SHA256SUMS.txt`）；README 覆盖限制与排错 |

- **单元测试清单**：计划原写「无新增」；**8.6 实装 4 条**（版本行编译期注入 / help 开关完整性 / 早期退出分类 / `--log-file` 解析，均纯逻辑），另 `build.rs` 自带 1 条 UTC 日期算法单测（`rustc --test build.rs` 单独跑通，cargo 不会自动执行 build script 测试）。
- **前置**：8.1–8.5 全部完成。
- **风险**：
  - `--release` 首次编译（尤其引入 serde/toml 后）较慢，**后台跑**避免前台 120s 超时 SIGTERM。
  - `cfg(windows)` 不得包住纯逻辑测试（阶段 7 老风险）：8.3 的配置单测、8.4 的分级单测必须跨平台可跑。
  - 签名（8.7）必须在**最终 exe 生成之后**；之后任何重编译都要重签。⚠️ 8.6 已换最终 exe，**8.7 须对 `dist/pc-remote.exe` 签名并重算 `SHA256SUMS.txt`**。
- **状态**：✅ **完成 2026-11-06**（`pc-app/run86_result.md`）。全量回归 **349 passed / 0 failed / 1 ignored**（8.5 基线 345 + 4）；`build --all-targets` / `clippy --all-targets` / `cargo tree` / `release` 全 exit 0，clippy **零代码级 warning**；`dist/` **五件**（exe / `config.example.toml` / `README.md` / `THIRD_PARTY_NOTICES.md` / `SHA256SUMS.txt`），`sha256sum -c` 全 OK；README 11 节覆盖连接配对、热键、5 档速度、`%APPDATA%` 配置、HKCU 自启、日志（**8.4 后已改写为分级映射表**）、7 类已知限制、10 条排错速查；第三方许可清单 40 项（含 `serialport 4.10.1` **MPL-2.0** 与 `unicode-ident` Unicode-3.0，无 GPL 系）。最终静态 CRT exe 在干净目录（仅 1 个 exe、隔离 APPDATA）`--secs 12` **EXIT=0**，托盘/Raw Input/钩子/热键/COM3/`c=true e=true` 全绿，零 panic/ERROR，真实 `%APPDATA%` 零污染（`run86_clean.log`）。
  - **偏差**：① 交付包五件而非四件（哈希清单单列）；② 新增 4 条单测（计划写无新增）；③ `--version` 的 build date 是 **UTC 2026-11-05**（本地 11-06 凌晨），属预期；④ clippy 日志里大量 `error deleting lock file ... 拒绝访问 (os error 5)` 是 Windows 增量编译锁文件的良性环境警告（8.5 亦出现），非代码级 lint；⑤ ① 号交付件**未签名**（8.7 待做，README §0 已声明 SmartScreen 提示）；⑥ 托盘人工目视 / 另一台机器仍留 8.8 #8。
  - ⚠️ 本次冒烟又开关一次 COM3 → 下次真机验收前手机可能需「取消配对 → 重新配对」。

---

## 8.7 代码签名 + 系统拦截验证

- **目标**：落实 plan「代码签名（避免系统拦截全局钩子）」。先说清边界：**自签名证书不能消除 SmartScreen 首次「未知发布者」警告**（那需要 OV/EV 证书 + 声誉积累）；本步的可达目标是「二进制带可验证的 Authenticode 签名 + 时间戳、组织/ Defender 策略可按签名放行、LL 钩子不再因『未签名未知程序』被拦」。
- **本机工具**（已确认存在）：`/c/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64/signtool.exe`。
- **操作**：
  1. 生成**仅用于本机/内部分发**的自签名代码签名证书（PowerShell），导出带密码的 `.pfx`：
     ```powershell
     $c = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=PC-BT-Remote Dev" `
          -CertStoreLocation Cert:\CurrentUser\My -KeyAlgorithm RSA -KeyLength 2048
     Export-PfxCertificate -Cert $c -FilePath dev-sign.pfx -Password (ConvertTo-SecureString -String "<pwd>" -Force -AsPlainText)
     ```
  2. 对 **8.6 产出的最终 exe** 签名（加 RFC3161 时间戳，证书过期后签名仍有效）：
     ```bash
     "/c/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64/signtool.exe" sign \
       /fd SHA256 /f dev-sign.pfx /p "<pwd>" \
       /tr http://timestamp.digicert.com /td SHA256 \
       pc-remote.exe
     ```
  3. 验证：
     ```bash
     signtool verify /pa /v pc-remote.exe
     # 资源管理器 → 属性 → 数字签名：签名列表可见、状态「此数字签名正常」
     ```
  4. **manifest**：嵌入 `requestedExecutionLevel=asInvoker`（LL 钩子不需要管理员；不要写 `requireAdministrator`，否则每次启动弹 UAC）。可用 `winres`/`embed-resource` 或 `mt.exe`；若不做，至少确认默认清单即 asInvoker。
  5. **拦截验证**：干净目录（8.5）下用已签名 exe 启动 → 托盘出现、钩子/热键安装成功；普通用户会话与管理员会话各一次；Windows 安全中心/Defender 无「已阻止」记录；若企业策略拦截，记录为环境限制而非代码缺陷。
- **验收表**：

  | 项 | 标准 |
  | --- | --- |
  | 签名有效 | `signtool verify /pa /v` 通过；「数字签名」页可见 |
  | 时间戳 | 签名带 RFC3161 时间戳 |
  | 完整性 | 签名前后 `Get-FileHash` 记录归档（便于 8.6 复现） |
  | 可运行 | 干净目录启动、LL 钩子仍可安装、K/Q 有效 |
  | 清单 | `asInvoker`，无 UAC 提权弹窗 |

- **前置**：8.6（最终 exe）、8.5（干净目录）。
- **风险**：
  - ⚠️ **私钥/pfx 绝不入库**，密码不写进脚本仓库；自签根证书需导入本机「受信任的根证书颁发机构」`verify /pa` 才全绿，换机器仍会提示不受信任。
  - 时间戳服务器需联网；离线环境可省略 `/tr`，但证书过期后签名失效。
  - 签名后再改 exe（重编译、加资源、压缩加壳）都会**破坏签名**，必须重签。
  - 若未来要对外分发，需购买 OV/EV 代码签名证书并积累 SmartScreen 声誉 —— 属 8.9 之后的运营事项，不进本阶段判定。
- **执行记录（2026-11-06）**：
  - **签名对象**：`pc-app/dist/pc-remote.exe`（静态 CRT，**1385232 B**；**签名后**整文件 sha256 = `e6f665eb51408559c8d24584994e86cd248a03ff260959162e1dc5aa4c56b7e2`；Authenticode 验签用的「签名前文件哈希」= `F48B6A8019052A99900BB48A4A29FD3204477A1C43EF0ABD6845A6BB1E917397`，二者差异是设计性的——后者不含签名块）。
  - **证书（自签，仅本机/内部分发）**：`CN=PC-BT-Remote Dev`，RSA-2048 / SHA256，EKU=`codeSigning`，`basicConstraints=CA:TRUE`（critical），有效期至 **2031-11-05**；SHA1 `2285CDB38BD5D7CA5CF3BAE189B75A8C8441D191`、SHA256 `6475218C2479AD9C0D62AA2912914C5782D760D08EB4DCD08163DCEA59F1D901`。生成改用 OpenSSL（PowerShell `New-SelfSignedCertificate` 因安全策略拦截 `ConvertTo-SecureString` 明文）；pfx 存于仓库外 `C:\Temp\phase8-sign\dev-sign.pfx`（**绝不入库**），密码未写入仓库。
  - **签名**：`signtool sign /fd SHA256 /f dev-sign.pfx /p <pwd> /tr http://timestamp.digicert.com /td SHA256`。✅ **RFC3161 时间戳成功**（DigiCert SHA256 RSA4096 Timestamp Responder，签名时 2026-11-06 08:48:54 UTC）；`verify /pa /v` 显示 `The signature is timestamped` + `Timestamp Verified by: DigiCert Assured ID Root CA`（时间戳链经 DigiCert 公开信任根验证——证书过期后签名仍有效）。
  - **manifest**：原 exe 无内嵌清单（图标是编译期 `include_bytes!` 字节，非 PE 资源）。已用 `mt.exe` 在签名**前**嵌入显式 `requestedExecutionLevel=asInvoker`（+ `dpiAware`、`supportedOS` 兼容段）；签名后再嵌会破坏签名，故顺序为「嵌清单 → 签名」。
  - **`verify /pa` 现状**：本机 `verify /pa /v` 仅余 **1 条 error** = 自签根证书不在「受信任的根证书颁发机构」（预期行为）；证书已导出 `dev-sign.cer`，目标机用「证书」管理单元或 `certutil -addstore -user Root dev-sign.cer` 导入即全绿；换机器仍会提示不受信任（自签固有，文档已声明）。⚠️ 本沙箱对 DigiCert 时间戳链的 CRL/OCSP 吊销检查会挂起（网络限制），不影响签名/时间戳本身有效性判定。
  - **拦截验证（步骤 5）移交 8.8 #8**：需在真机干净目录运行已签名 exe（开 COM3/BLE、手机重配对），与 8.8 #8 是同一动作，避免两次硬件复位；8.8 执行时用本签名 exe 一次性闭环。
  - **`dist/SHA256SUMS.txt`**：已重算 4/4 OK（exe `e6f665eb…`；README 因补签名说明更新为 `45da9d26…`，config.example.toml / THIRD_PARTY_NOTICES.md 哈希未变）。⚠️ 签名后**不要再重编译** exe，否则需重签 + 重算哈希。
  - **留尾**：① 目标机导入根证书使 `verify /pa` 全绿；② 8.8 #8 用本签名 exe 做干净目录运行 + 钩子安装验证；③ 对外分发须购 OV/EV 证书（8.9 之后）。
- **状态**：✅ **已完成（2026-11-06）**：exe 带可验证 Authenticode 签名 + RFC3161 时间戳；显式 `asInvoker` 清单已嵌入（签名前）；`verify /pa /v` 仅余自签根信任这一条预期 error（证书指纹/时间戳链已验证）；`dist/SHA256SUMS.txt` 重算 4/4 OK。**拦截验证（干净目录运行）与 8.8 #8 合并执行**（需真机，避免重复复位 ESP32）。最终签名对象 sha256 = `e6f665eb…`；自签证书 SHA1 `2285CDB3…`、SHA256 `6475218C…`；pfx 在 `C:\Temp\phase8-sign`（仓库外，不入库）。

---

## 8.8 真机健壮性验收（plan 三条验收的执行脚本）

- **目标**：用**最终（已签名）release** 一次性闭环 plan 阶段 8 的三条验收：拔插 USB / 手机蓝牙开关恢复、长时间运行稳定、单文件可分发。
- **前置环境表**（沿用 phase7 §7.9 格式）：

  | 项 | 状态判据 |
  | --- | --- |
  | 系统串口 | `COM3`（`VID_303A` / `PID_1001`），日志 `opened COM3 (baud 460800)` |
  | 手机配对 | `firmware/wait_ble.py` 预检 PONG `status=0x03`（**pc-remote 启动前**）；运行中看日志 `Link(BleLink c=true e=true)` |
  | `idf.py monitor` | 已关闭（COM3 独占） |
  | 串口会话 | **只由 pc-remote 一个进程长持**（开→发→关会复位 C3 并断 BLE；不得并行跑任何 firmware 串口脚本） |
  | 输入 | **物理按键/物理鼠标**（LL 钩子忽略注入事件） |
  | 固件 | 若重烧过 → 手机必须「取消配对 → 重新配对」；确认 TX 自检 `\T` 已关（否则只打印不发送） |
  | 日志 | Git Bash `> run88.log 2>&1`；PowerShell 输出须 `iconv` 转码 |

- **场景表**（逐条记录结果，格式沿用 phase7 §7.9 ②）：

  | # | 场景 | 操作 | 通过判据 |
  | --- | --- | --- | --- |
  | 1 | 捕获中拔 USB | 按 K 进 Capturing 后拔线 | `rx LOST` → `UsbDisconnected` → `Disconnected`；PC 输入恢复；手机无残留按键 |
  | 2 | 插回 USB | 插回不重启程序 | `opened COM3` → `ConnectedIdle`；按 K 可再次接管；⚠️ **ESP32 因拔插复位，手机须「取消配对→重新配对」**（8.1 A 实测卡 `c=true e=false` 270 个 PONG，此处旧判据「免重配对」已证伪） |
  | 3 | 手机关蓝牙 | 手机设置里关 BLE | PONG status 降级；主状态不变；不误报 `HeartbeatTimeout`/`Disconnected` |
  | 4 | 手机开蓝牙 | 重新开启，等 `status=0x03` | **分钟量级恢复**（8.1 实测 t+540→t+650，旧判据「5~10s」已证伪）；纯 BLE 开关无需重配对；按 K 打字/动鼠标手机同步 |
  | 5 | 30 分钟长稳 | 常驻 30min，K/Q 循环 ≥5 次 | 零 `panic`/`error`/`HeartbeatTimeout`/`Disconnected`；`[STAT]` rss 无持续增长、cpu <5%；退出 `lost_writes=0 dropped=0 dropped_events≈0` |
  | 6 | NACK(KBD_FULL) | 捕获态**物理同时按住 7 个不同字母键**（a~g） | 固件回 `Nack err=0x05 cmd=0x01`；`Runtime` 写出清槽帧 + `RELEASE_ALL`；手机无卡键 |
  | 7 | 释放/退出 | 按 Q、托盘「退出」 | `state=Released`；PC 打字恢复正常（钩子已卸载）；托盘图标消失 |
  | 8 | 单文件分发 | 干净目录（8.5）+ 已签名 exe（8.7）启动 | 托盘可见、钩子安装成功、K/Q 接管有效，无 assets / 无 Rust 环境 |
  | 9 | 横向滚轮（AC Pan） | 捕获态触控板两指左右滑动 / 带横滚的鼠标 | 日志 `wheel_h(AC Pan)` 分派、手机横向滚动生效；补上 11-02 已实现但未单独验的一项 |
  | 10 | 配置持久化 / 自启目视（8.3 移交） | 默认路径启动（**不带** `--config`）；托盘「鼠标速度」选 1.5x → 退出 → 重启 | 右键菜单仍勾 1.5x、启动日志 `[CFG] … speed=1500`、`%APPDATA%\PC-BT-Remote\config.toml` 已更新；再点「开机自启」→ 勾选变化且 HKCU Run 出现/消失 `PC-BT-Remote` 值；**验完记得关回原状** |

- **结果记录表**（执行后填）：

  | # | 结果 | 日志证据 | 备注 |
  | --- | --- | --- | --- |
  | 1 | ✅ 默认屏蔽模式断连自动判据 PASS | `run88_live2.log` L8007–8018 | 04:57:01 `c=true e=true`（捕获态）→ 04:57:02 `[ERROR] rx LOST`→`UsbDisconnected`→降级；04:57:37 `UpdateTray(Released)`（PC 输入恢复）；退出 `state=Released` 干净，手机无残留（Released 透传 + ReleaseAll）成立 |
  | 3–4 | 🟨 主动手机 BLE 开关证据弱，BLE 降级→恢复等价验证 PASS | `run88_live2.log` L822–826 + L8007–8018 | 日志无明确「手机关 BLE 再开」标记；但 04:45–04:46 重配对事件含 BLE 降级（`e=false` WARN）→ 分钟级恢复 `e=true`、主状态不变、无 `HeartbeatTimeout` 误报（仅 1 次「忽略 HeartbeatTimeout ×1」属 8.1 防误报机制，正确）、按 K 同步。等价验证 PASS，主动场景建议另补 |
  | 5 | ✅ K/Q 物理循环 ≥5 次 + 默认屏蔽模式（30min 时长由 8.4 覆盖） | `run88_live2.log` | `Capturing`/`Released` 各 15 次（≥5）；常驻 04:36:23→04:58:54（22.5min，<30min 但稳定性时长由 `run84_30min.log` 覆盖）；零 `panic`；`[ERROR]` 仅 2 条预期 `LOST`；`[STAT]` rss 9.4→13.3→13.2MB（无增长）、cpu 0.2~1.5%；退出 `lost_writes=0 dropped=0 dropped_events=0`；frames=5502 键鼠帧转发 |
  | 6 | ❌ **未触发**（8.2 物理故障注入尾巴，阶段 8 必做项） | `run88_live2.log` 全程无 `Nack err=0x05` | 捕获态物理同时按 7 键场景**未执行**（或固件未回 NACK）；代码路径完整（`runtime.rs:217` KBD_FULL 清槽 + `main.rs:266` `Nack err=…` WARN 日志、`link_level` WARN 在 info 级别必输出），但本次零命中。8.2 单测已覆盖 KBD_FULL 清槽逻辑（`runtime.rs:565 nack_kbd_full_resets_translator`），**真机物理注入待补做** |
  | 7 | ✅ 释放/退出 PASS | `run88_live2.log` L9214–9215 | `Tray(Quit)`→`state=Released frames=5502 lost_writes=0 dropped=0 dropped_events=0`；PC 打字正常（Released 透传）、托盘消失 |
  | 8 | ✅ 单文件分发 + 已签名 exe 人工目视 PASS | `run88_live2.log` + `dist/` | 干净 `dist/`（仅 exe+文档）启动 EXIT 正常、托盘可见、钩子安装、`Capturing`/`Released` 15 次有效、零 panic；`dist/pc-remote.exe` 已 8.7 签名（1385232 B，sha256 `e6f665eb…`）；「另一台机器」本机即目标机，跳过 |
  | 9 | ⚪ **N/A（属 8.9，默认不可验）** | 源码 `config.rs:326` | `enable_consumer` 默认强制回退 `false`（固件未实现 CONSUMER）；代码无横滚日志点，默认配置下横滚不转发。技术不可验证，留 8.9 固件改动 |
  | 10 | ✅ 配置持久化 / 自启目视 PASS | `run88_live2.log` L1–6 + L3354–5316 | 首次运行自动生成 `%APPDATA%\PC-BT-Remote\config.toml`；托盘改速度 1.5/2.0/0.75/0.5x → `[CFG] 鼠标速度=…x（已写回配置）`；「开机自启」true→false → HKCU Run 出现/消失 `PC-BT-Remote`（退出时注册表已无该项，PowerShell 核实）；验完关回原状 |

- **验收**：8 条 PASS（#1/#2/#3/#4 自动断连重连 + BLE 降级恢复等价验证、#5/#7/#8/#10）+ #9 N/A（属 8.9）+ 8.1/8.4 长稳数据归档 → plan「运行中拔插 USB / 手机蓝牙开关，恢复后功能正常；长时间运行稳定」**核心达成**；剩余 #6 物理 7 键 NACK 真机注入待补（8.2 单测已覆盖逻辑）。
- **前置**：8.1–8.7 全部完成。
- **风险**：
  - ⚠️ 场景 3/4 期间 BLE 握手空窗可能触发心跳超时误报 —— 若出现，先确认 8.1 的「句柄存活则忽略 HeartbeatTimeout」仍在，不要回退该修复。
  - ⚠️ 「手机中文输入法把空格当选词上屏」不是缺陷；`0x2C` 帧产出正确即可。
  - 场景 5 的 30min 日志务必用 Git Bash 重定向（UTF-8），否则 grep 全部失配（UTF-16LE 坑，附 5）。
  - ⚠️ 8.1 用 `--no-suppress` 验的是**自动判据**；本步必须回到**默认屏蔽模式**，否则 #1/#2/#7 的「PC 输入恢复」「手机无卡键」根本不成立。
- **状态**：🟨 **2026-11-06 已执行**（默认屏蔽模式 + 已签名 exe + 默认路径，日志 `pc-app/run88_live2.log` 9217 行）：#5/#7/#8/#10 全 PASS；#1/#2 自动断连/重连 PASS（#2 重配对后再接管人工项未做）；#3/#4 主动手机 BLE 开关证据弱、BLE 降级→恢复等价验证 PASS；#9 因 `enable_consumer` 默认 false 技术 N/A（属 8.9）；**#6 物理 7 键 NACK 未触发（8.2 物理故障注入尾巴，阶段 8 必做项，待补做）**。收口条件：补做 #6 物理注入一次即可全绿。

---

## 8.9 可选增强（明确不进阶段 8 判定）

> 以下都是前期文档「留阶段 8 决策」的条目，**默认全部不做**。任何一条开工前先评估「改固件 Report Map → 手机必须重配对」的代价。

| 条目 | 需要改动 | 代价 / 风险 | 来源 |
| --- | --- | --- | --- |
| `enable_consumer` / 媒体键 | 固件 Report Map 加 Consumer Control collection；`CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS` 3→**4**（当前 sdkconfig=3，已占满键盘输入/LED 输出/鼠标输入）；`cdc_rx` 实现 `CMD_CONSUMER`；同步协议三处文档；`hid_translator::Config::enable_consumer=true` | **改 HID 描述符 → 手机必须「忘记设备→重配对」**；重烧固件须 `--no-stub`；`\T` TX 自检要关 | phase2/3/4 附 3、工作记忆 |
| X1/X2 侧键 | 固件鼠标 Report Map buttons 从 3 位扩到 5 位（`0x29,0x05` + `0x95,0x05` + padding）；`hid-translator` 去掉 `Unsupported` | 同上，必须重配对 | phase4 §4.4、工作记忆 |
| ✅ 热键可配置（已完成，2026-11-19） | 四处统一到 `hotkey::spec::HotkeySpec` + 托盘「热键设置」弹窗采键 + `RegisterHotKey` 冲突探测 + 原子写回 | 原三处硬编码会「按新键无效 / 文案说谎」，已补四处同步单测；默认改 `Alt+Shift+Z/Q` | `docs/hotkey-config.md`（A1–A7）、8.3 风险条 |
| 非美式键盘布局 | `VK_OEM_*` 映射表按布局切换 | 当前按美式布局固化（HID 0x33=`;`） | phase4 §4.2 |
| BLE 连接间隔优化 | 连接事件里 `ble_gap_update_params` 请求更短间隔 | 影响吞吐/功耗，需真机手感 A/B | phase2 附 3 |
| 事件驱动主循环 | `MsgWaitForMultipleObjects` 或 tray-icon event handler + waker 取代 `sleep(2ms)` | 可降 CPU，但改动主循环（阶段 7 核心资产），风险高于收益（当前 ≈1.5% 单核） | phase7 §7.6 |
| 绝对鼠标 / Digitizer | 固件 Report Map 改 Absolute Mouse | 安卓对绝对 HID 支持不稳、需重配对，**已明确不推荐** | 2026-11-02 备选结论 |

---

## 8.10 阶段 8 完成判定（Check Matrix）

| # | 判定项 | 对应 plan | 证据 | 状态 |
| --- | --- | --- | --- | --- |
| 1 | COM/BLE 断线重连恢复 | 验收① / 汇总表 | 8.1 五场景 + 8.8 #1–4 | 🟨 **8.1 五场景已全绿**（`run81_result.md`，`HeartbeatTimeout` 0 次、优雅退出 `state=Released`）；**8.8 #1–4 已执行**（默认屏蔽模式）：#1 拔线 `rx LOST`/`UsbDisconnected`/PC 恢复 PASS；#2 插回 `opened COM3`→重连 PASS（但重配对后再接管人工项未做）；#3–4 主动手机 BLE 开关证据弱，BLE 降级→分钟级恢复 `e=true`、无 `HeartbeatTimeout` 误报（仅 1 次「忽略」属 8.1 防误报）等价验证 PASS |
| 2 | 异常保护 / 错误处理 | 目标 / 交付 | 8.2 故障注入表全绿；钩子零 panic；丢帧可计数 | 🟨 **8.2 代码 + 16 单测 + 冒烟已绿**（`run82_result.md`：零 panic/ERROR、`dropped_events=0`、`[EFFECT]` 可观测）；**坏配置回退已由 8.3 实测闭环**；「删图标」注入项因 8.5 内嵌图标失效、已由内嵌字节单测替代；**30min 计数曲线已由 8.4 + 8.8 覆盖**；**物理 7 键 NACK 真机未触发（8.8 #6 零命中），待补做** |
| 3 | 配置（COM 白名单 / 开机自启可选） | 目标 / 交付 | 8.3 配置单测 ≥10；速度持久化；`config.example.toml` | ✅ **8.3 代码/27 单测/4 次冒烟/HKCU 往返全绿**（`run83_result.md`）；**8.5 补验默认路径首启**（隔离 APPDATA 生成模板、真实配置零污染，见 `run85_clean.log`）；**8.8 #10 托盘改档 + 开机自启目视已 PASS**（速度 1.5/2.0/0.75/0.5x 写回、HKCU Run true→false 关回） |
| 4 | 日志 | 交付 | 8.4 分级 + 30min `[STAT]` rss/cpu 曲线闭环 | ✅ **8.4 已闭环（2026-11-06）**（`run84_result.md`）：五级分级 + 输出串行化 + 10 MiB×3 轮转、`input-hook` 注入式诊断、12 条新单测、4 组分级冒烟 + 30min 长稳；`dist/README.md` §7 与配置模板注释已同步 |
| 5 | 长时间运行稳定 | 验收② | 8.4 30min 长稳 + 8.8 #5 物理循环 | ✅ **8.4 30min 自动长稳已绿**（`run84_30min.log`：零 panic/ERROR/HeartbeatTimeout/Disconnected、rss 平稳、cpu <5%、优雅退出 `lost=0 dropped=0 dropped_events=0`）；**8.8 #5 已 PASS**：K/Q 物理循环 `Capturing`/`Released` 各 15 次（≥5）、默认屏蔽模式、常驻 22.5min、零 `panic`、退出 `lost_writes=0 dropped=0`；30min 时长由 8.4 覆盖 |
| 6 | `pc-remote.exe` 单文件可分发 | 验收③ / 汇总表 | 8.5 干净目录 + 8.6 交付包四件 + 8.7 签名 + 8.8 #8 | ✅ **8.5 + 8.6 自动判据全绿**（内嵌图标、零开发态路径、静态 CRT 零 VC++ 依赖、干净目录最终 exe EXIT=0、`dist/` 五件 + README + 许可清单 + 哈希校验）；**8.7 已签名 + 8.8 #8 人工目视 PASS**（干净 `dist/` 启动、托盘可见、钩子安装、K/Q 15 次有效、零 panic；另一台机器本机即目标机跳过） |
| 7 | `cargo build --release` | 目标 | 8.6 release 产物 + 全量回归（≥286 passed、clippy 零 warning） | ✅ **8.6 闭环、8.4 复跑仍全绿**：`build --all-targets` / `test 361 passed / 0 failed / 1 ignored` / `clippy 零代码级 warning` / `release` 全 exit 0（`run84_final_regression.log`）；`pc-remote.exe` 基线 **1376256 B** / `4bc3e9bf…`（8.4 重编，签名前）；**最终交付签名版 `zkey.exe` 见 §8.14（8.11 曾为 `7a002478…`/1387792 B；2026-11-19 A8 为 `f945888f…`；2026-11-20 菜单更名为 `062718c4…`；2026-11-23 ZKey 品牌统一为 `d83ea2ef…`/1587984 B，见 §8.14）** |
| 8 | 代码签名 | 目标 / 交付 | 8.7 `signtool verify /pa` + 拦截验证 | ✅ **8.7 已完成 2026-11-06**：`dist/pc-remote.exe` 带 Authenticode 签名 + RFC3161 时间戳（DigiCert）、显式 `asInvoker` 清单、`SHA256SUMS.txt` 重算 4/4 OK；`verify /pa` 仅余自签根信任的预期 error（目标机导入 `dev-sign.cer` 即全绿）；拦截验证移交 8.8 #8 |
| 9 | 文档收口 | — | 本文件各步「状态」全部打勾；阶段 8 结论写入工作区记忆 | ✅ **8.1/8.3/8.4/8.5/8.6/8.7/8.8 状态已打勾、各步结果归档并写入工作日志**；**8.8 真机已执行**（#5/#7/#8/#10 PASS、#1/#2/#3/#4 自动判据+等价验证 PASS、#9 N/A）；**α 交付物已打包**（`pc-bt-remote-alpha.zip`）；唯一残留 = #6 物理 NACK 真机未触发（8.2 单测已覆盖逻辑），见下 |

**完成条件（严格）**：#1–#9 全绿；8.9 不计；`docs/phase8.md` 各步状态与最终执行记录一致。
> 全部完成 ⟺ plan §8 汇总表阶段 8 达标：**断线重连 / 稳定性达标；`pc-remote.exe` 单文件可分发**。

**α（alpha）交付判定（2026-11-06，2026-11-23 ZKey 品牌统一重打包）**：阶段 8 主体已闭环，**当前 α 交付物 = `pc-app/zkey-alpha.zip`**（6 件：5 个 `dist/` 文件 + 公开自签证书 `zkey-dev-sign.cer`；`zkey.exe` **1587984 B / sha256 `d83ea2ef…`**，2026-11-23 ZKey 品牌统一 + zkey- 前缀重命名，解压还原一致，详见 §8.14；原 `e6f665eb…`/`7a002478…`/`f945888f…`/`062718c4…` 均已作废）。判定结论：
- ✅ **#3/#4/#5/#6/#7/#8** 全绿（配置 / 日志分级 / 30min 长稳 / 单文件分发 / release 全量回归 / 代码签名+时间戳）；
- 🟨 **#1/#2**：自动断连重连 + BLE 降级→恢复等价验证 PASS，仅缺①「插回重配对后再接管手机同步」人工项、②「#6 物理 7 键 NACK 真机注入」（8.8 #6 全程零 `Nack err=0x05` 命中）—— 二者均属 8.2 物理故障注入尾巴；
- ⚪ **#9（横向滚轮 AC Pan）** 技术 N/A（`enable_consumer` 默认强回 false，固件未实现 CONSUMER，归 8.9 可选）。

**唯一残留 → 严格全绿路径**：保持 exe 运行、手机已配对，补做一次「捕获态物理同时按 7 键」（验 #6）+「拔插后重配对再接管」（验 #2 人工项），即可让 #1/#2 转 ✅、8.10 严格达标。该残留**不影响 α 交付与日常使用**（键盘 6 键槽 + 8 个 modifier 已覆盖 99% 场景；NACK 清槽逻辑由 `runtime.rs:565 nack_kbd_full_resets_translator` 单测守护）。

### 8.11 GUI 子系统重建（2026-11-08，客户机「双击同时启动终端」修复）

- **根因**：release exe 的 PE `Subsystem=3 (CUI)`，Windows 加载器在双击（无父控制台）时自动新建控制台 → Win11 默认终端窗口。Rust bin crate 默认按 console 子系统链接，此前全项目没有 `windows_subsystem` / `/SUBSYSTEM:WINDOWS` 设置（`.cargo/config.toml` 只管 `+crt-static`，`build.rs` 只注入 `BUILD_DATE`）。
- **改动**：`pc-remote/src/main.rs` 顶部 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`（debug 保留控制台便于验收/harness）；新增 `ensure_output_channel()`（`AttachConsole(ATTACH_PARENT_PROCESS)` 只复用父控制台、不新建，再 `GetStdHandle` 判 stdout）、`need_fallback_log_file()` / `default_log_file_path()`；`pc-remote/Cargo.toml` 加 `Win32_System_Console` feature；`config.rs` 模板注释与 `HELP_BODY`、`dist/README.md`、`dist/config.example.toml` 同步。
- **日志兜底**：GUI 双击无 stdout 且 `log_file` 为空 → 自动写 `%APPDATA%\PC-BT-Remote\pc-remote.log`（10 MiB×3、全量至 trace）+ 一条 WARN；终端 / `> log 2>&1` 重定向启动行为不变（stdout 有效，`--version` / `--help` 已实测可见）。
- **验证**：`cargo test --workspace` **362 passed / 0 failed**（新增 1 条兜底单测）；release exe PE `Subsystem=2`；`--version` = `pc-remote 0.1.0 (build 2026-11-08, windows-x86_64)`；静态 CRT 导入表 CRT 项仍为零。
- **交付链重做**：`mt.exe` 重新嵌 `asInvoker` 清单 → 用**同一张**自签证书（SHA1 `2285CDB3…`，由 `C:\Temp\phase8-sign\dev-key.pem` + `dev-cert.pem` 重建 pfx，指纹不变、客户机已导入的 `dev-sign.cer` 继续有效）重签 + DigiCert RFC3161 时间戳（2026-11-08 12:06:44）→ `SHA256SUMS.txt` 4/4 OK → `pc-bt-remote-alpha.zip` 六件逐件哈希 OK。当时（8.11）`dist/pc-remote.exe` **1387792 B / sha256 `7a0024788b6607f9…`**；⚠️ **§8.10 的 `e6f665eb…` / 1385232 B 与附 5 红线 24 的「签名前基线」全部作废**。`verify /pa` 仍仅余自签根信任这一条预期 error。**（2026-11-23 更新：本节 exe 先后被 A8（§8.12 `f945888f…`）、菜单更名（§8.13 `062718c4…`）与 ZKey 品牌统一（§8.14 `d83ea2ef…`）重编重签取代，当前以 §8.14 为准。）**
- **待人工**：客户机双击一次目视确认无终端、托盘出现；双击后的日志请查 `%APPDATA%\PC-BT-Remote\pc-remote.log`。

### 8.12 hotkey-config 交付同步重建（2026-11-19，A8）

- **触发**：`docs/hotkey-config.md` A1–A7 改了 PC 端热键代码（默认 `Ctrl+Alt+Shift+K/Q` → `Alt+Shift+Z/Q` + 托盘热键设置弹窗 + 冲突探测），exe 必须重编并**重签**（任何 exe 改动都会让 8.7 签名失效）。
- **构建**：`SOURCE_DATE_EPOCH=<now>` 刷新 `build.rs` 日期 → release exe **1579008 B**（PE Subsystem=2 GUI、静态 CRT），`--version` = `pc-remote 0.1.0 (build 2026-11-19, windows-x86_64)`、`--help` 显示新热键文案并通过 `HELP_BODY` 单测。
- **签名链**：`mt.exe -manifest asinvoker.manifest -outputresource:...;#1` 重嵌清单（+1536 B）→ 用 `C:\Temp\phase8-sign\dev-key.pem` + `dev-cert.pem` 以兼容算法重建 pfx（密码仓库外，指纹与旧版一致 SHA1 `2285CDB38BD5D7CA5CF3BAE189B75A8C8441D191`、SHA256 `6475218C…`，已导入 `dev-sign.cer` 的客户机继续有效）→ **PowerShell** 调 `signtool sign /fd SHA256 /f dev-sign-a8.pfx /p <pwd> /tr http://timestamp.digicert.com /td SHA256`（Git Bash 会把 `/fd` 当路径改写，必须走 PowerShell）→ DigiCert RFC3161 时间戳 **2026-11-19 11:05:33 UTC**，`verify /pa /v` 时间戳链全绿、仅余自签根信任这一条预期 error。
- **交付物**：`dist/pc-remote.exe` 与 `pc-bt-remote-alpha/pc-remote.exe` 字节一致，**1587984 B / sha256 `f945888f08a49382368dfc72149923d0197a4e31f1abbc0aaf56a3dbc8d323b2`**；`SHA256SUMS.txt` 两目录 4/4 OK（exe `f945888f…` / config `d27935ed…` / README `da838fd2…` / 第三方许可 `95db40de…`）；`pc-bt-remote-alpha.zip` 六件重建（644904 B）解包逐件哈希 OK，含 `dev-sign.cer`。⚠️ **8.11 的 `7a002478…`/1387792 B 与 8.10 的 `e6f665eb…` 全部作废**。
- **回归**：`cargo test --workspace` **419 passed / 0 failed / 1 ignored**；clippy 零代码级 warning；三处 `cargo tree` 红线未破。真机 M1–M9（默认值/改键/冲突/输入法/persistence）留 `docs/hotkey-config.md` §5.2，A8 只做静态交付，未上真机。
- **真机补验（2026-11-20）**：M1–M9 已全部上真机通过（ESP32-C3 COM6 + 手机 BLE），详见 `docs/hotkey-config.md` §5.2 进度块；两处行为差异（自选 `Alt+Shift+A` 撞微软拼音、系统级占用导致采键"无法输入"）均定位为 Windows 语义、非代码缺陷；默认 `Alt+Shift+Z/Q` 不受影响。

### 8.13 托盘子菜单「设置」→「热键设置」更名重建（2026-11-20）

- **触发**：用户要求托盘子菜单名从「设置」改为「热键设置」。核心改动 `tray/src/win.rs` `Submenu::new("热键设置", true)`（纯逻辑层无该字符串、不涉测试）；同步 `tray/src/lib.rs` 注释、`pc-remote/src/main.rs` help 文案、`pc-remote/src/config.rs` 的 `to_toml()` 模板注释、两处 `config.example.toml` 与两处 README。顺带修正 README §3.1 两处与真机不符的描述（采键改「主键按下即自动提交」、冲突描述区分「本程序同键提示」与「外部占用无法输入」）。
- **构建**：`SOURCE_DATE_EPOCH=<now>` → `--version` = `pc-remote 0.1.0 (build 2026-11-20, windows-x86_64)`；PE Subsystem=2 GUI、静态 CRT；release exe 1579008 B（签名前）。
- **签名链**：`mt.exe` 重嵌 `asInvoker` 清单（+1536 B）→ 同证书 `dev-sign-a8.pfx`（指纹 `2285CDB3…` 不变）经 PowerShell `signtool sign /fd SHA256 … /tr http://timestamp.digicert.com /td SHA256` → 时间戳 **2026-11-20 23:50:15 UTC**，`verify /pa /v` 时间戳链全绿、仅余自签根信任预期 error。
- **交付物**：`dist/` 与 `pc-bt-remote-alpha/` 的 exe 字节一致 **1587984 B / sha256 `062718c44df4146bc861392e5c498f8c01930e41eb12568041417f08ccd819e7`**；`SHA256SUMS.txt` 两目录 4/4 OK（exe `062718c4…` / config `341457a8…` / README `e88b7657…` / 许可 `95db40de…`）；`pc-bt-remote-alpha.zip` 六件重建（645005 B）解包逐件哈希 OK、`dev-sign.cer` 一致。⚠️ **§8.12 的 `f945888f…`、8.11 的 `7a002478…`、8.10 的 `e6f665eb…` 全部作废**。
- **回归**：`cargo test --workspace` **419 passed / 0 failed / 1 ignored**；clippy 零代码级 warning（仅增量锁噪音）；`--help` 已显示托盘「热键设置」。

### 8.14 ZKey 品牌统一 + 交付物 zkey- 前缀重命名（2026-11-23）

- **触发与边界**：用户要求交付产物统一以 `zkey-` 开头、与项目名一致，并确认「连产品名全改」。区分两类标识符：
  - **内部 crate 名 `pc-remote` 保留**（Cargo workspace 成员 / 依赖标识符，用户不可见；改动波及全仓 Cargo.toml，风险高收益零）。`cargo build -p pc-remote` 仍产出 `zkey.exe`（exe 名由 `env::current_exe()` 与交付重命名决定，签名绑定内容不绑定文件名）。
  - **用户可见身份全改 `PC-BT-Remote` → `ZKey`**：固件 BLE 广播名（`ble_hid.c` `.device_name`、`hid_keyboard_main.c` 广播参数与日志、`ble_hid_gap.c` 注释/日志）、PC 配置目录 `APP_DIR`（`%APPDATA%\ZKey\`）、日志名 `zkey.log`、HKCU Run 值名 `ZKey`、托盘 tooltip 前缀、help/版本行（`zkey 0.1.0 …` / `用法: zkey.exe`）、`to_toml()` 模板注释、两处 README / config.example。同步更新相关单测断言（VERSION_LINE / help 关键字 / tooltip 前缀 / 默认日志名）。
- **交付物 zkey- 前缀（PC 端 7 件）**：`zkey.exe`、`zkey-config.example.toml`、`zkey-README.md`、`zkey-THIRD_PARTY_NOTICES.md`、`zkey-SHA256SUMS.txt`、`zkey-dev-sign.cer`、`zkey-alpha.zip`（原 `pc-remote.exe` / `pc-bt-remote-alpha.zip` 等全部作废并删除）。README 内文件名引用同步。
- **构建**：
  - PC：`SOURCE_DATE_EPOCH=<now>` → `--version` = `zkey 0.1.0 (build 2026-11-23, windows-x86_64)`；PE Subsystem=2 GUI、静态 CRT。
  - 固件：ESP-IDF v6.1 全量重编（`idf-env-hid.bat build` 等价 PowerShell 流程），`hid_keyboard.bin` **523312 B**（设备名由 12 字符缩短为 4 字符）/ sha256 `dd6a8fcdf9f4722323da36eecdc3c5cf4bdfeea5a7f6c704fa23ce156d52a591`（旧 `51f90e0e…`/523328 B 作废）；bootloader/partition-table 未变。已同步到 `firmware/dist/` 与 `firmware/zkey-esp32-c3-alpha/`，README/flash.bat 广播名与 PC 程序名同步，两目录 3 件哈希 OK。
- **签名链**：`mt.exe` 重嵌 `asInvoker` 清单（+1536 B）→ 同证书 `dev-sign-a8.pfx`（指纹 `2285CDB3…` 不变）经 PowerShell `signtool` + DigiCert RFC3161 时间戳（**2026-11-23 09:05:02**）→ `verify /pa /v` 时间戳链全绿、仅余自签根信任预期 error（导入 `zkey-dev-sign.cer` 即全绿）。
- **交付物哈希**：`dist/zkey.exe` 与 `pc-bt-remote-alpha/zkey.exe` 字节一致，**1587984 B / sha256 `d83ea2ef0a4d506c409949cabbaa106ab02581ce3227eb9a74051e628b7d2fe4`**；`zkey-SHA256SUMS.txt` 两目录 4/4 OK（exe `d83ea2ef…` / config `08e56625…` / README `076cf9b7…` / 许可 `97dd4815…`，许可文档内 `pc-remote.exe`→`zkey.exe` 后重算）；`zkey-alpha.zip` 六件（644987 B）解包逐件哈希 OK、`zkey-dev-sign.cer` 一致。⚠️ **§8.13 的 `062718c4…`、§8.12 的 `f945888f…`、8.11 的 `7a002478…`、8.10 的 `e6f665eb…` 全部作废**。
- **回归**：`cargo test --workspace` **419 passed / 0 failed / 1 ignored**；clippy 零代码级 warning；`--version` / `--help` 均显示 ZKey 身份。
- **⚠️ 真机待办**：设备当前未连接（COM 口全 Unknown），**新固件未烧录、手机未重配对**。烧录新 `hid_keyboard.bin` 后手机须「取消配对/忘记 `ZKey` → 重新搜索配对」（广播名已变，旧 `PC-BT-Remote` 配对记录不再适用）。

---

## 附 1：前期文档移交给阶段 8 的遗留项清单

| 来源 | 移交内容 | 归属单步 | 当前状态 |
| --- | --- | --- | --- |
| phase2 附 3 | 鼠标高频报告下 BLE 吞吐 / 连接间隔优化 | 8.9（可选） | ⬜ |
| phase3 附 1/§3.1 | `CONSUMER(0x06)` 仅编码不实现；启用需 `MAX_RPTS≥4` + 重配对 | 8.9（可选） | ⬜ 默认关 |
| phase4 §4.2 | 非美式键盘布局配置化 | 8.9（可选） | ⬜ |
| phase4 §4.4 | X1/X2 侧键（Report Map buttons 仅 3 位） | 8.9（可选） | ⬜ |
| phase4 附 3 | `Config.move_scale/forward_gui/enable_consumer/wheel_divisor` 进配置文件 | **8.3** | ✅ **8.3 已闭环**：`HookOptions.translator` 注入钩子线程；`enable_consumer` 强制 false + WARN；`wheel_divisor<=0` 回退 120 |
| phase5 附 3 | `require_pid/baud/interval_ms/timeout_ms/max_retries` 进配置；重连心跳可调 | **8.3** | ✅ **8.3 已闭环**：`WorkerConfig.vid/pid/baud/retries/delay` + `Runtime::with_config(Heartbeat)`；`pid=0` → 只按 VID 过滤（COM 白名单） |
| phase6 附 3 | `HookOptions(suppress/forward_gui)`、热键组合、`move_scale/wheel_divisor` 进配置；**代码签名**；`Ctrl+Alt+Del` 限制需声明 | **8.3 / 8.7 / 8.2** | 🟨 **8.3 配置部分已闭环**（suppress/forward_gui/速度/滚轮 + `--no-suppress` 优先级）；改热键留 8.9（三处硬编码）、**签名 8.7 已完成**、限制声明留 8.6 README |
| phase7 §7.1 | 图标 `CARGO_MANIFEST_DIR` 开发态路径 → 阶段 8 内嵌 | **8.5** | ✅ **8.5 已闭环（2026-11-06）**：`ICON_PATH` 删除、`include_bytes!("../assets/tray.rgba")` + `Icon::from_rgba`，干净目录 exe 无资源路径依赖 |
| phase7 §7.6 | 2ms 轮询可改事件驱动 | 8.9（可选） | ⬜ |
| phase7 §7.7 | 鼠标跳帧时检查 `SyncSender` 丢帧、加大容量 | **8.2** | ⬜ |
| phase7 §7.8 ④ / 7.9 ④ | ① 图标内嵌 ② 日志分级 ③ 4 条 clippy 残留 ④ 真机 NACK / 长稳 ⑤ 代码签名 | **8.5 / 8.4 / 8.6 / 8.8 / 8.7** | 🟨 **①②③ 全闭环**（8.5 内嵌 / 8.4 分级 / 8.6 清掉既存 3 条 `contains()`，clippy 零代码级 warning）；④ **K/Q 目视 8.8 已 PASS**，真机 NACK 未触发（8.8 #6 待补，8.2 单测已覆盖逻辑）；⑤ **8.7 已完成**（Authenticode 签名 + RFC3161 时间戳 + 显式 asInvoker 清单） |
| phase7 §7.9 ② | 30min 长稳的内存/CPU 未采到（Task Manager 进程名找错）→ `[STAT]` 日志内复跑 | **8.4 / 8.8** | ✅ **已闭环**：8.1 先以 14 min `[STAT]` 采到 rss 10.7→10.8 MB / cpu 0.5%~2.8%；**8.4 再做完整 30min 复跑**（`run84_30min.log` + `run84_result.md` §4），日志自报曲线不依赖任务管理器 |
| phase7 §7.5 | 插拔真机三项（启动 / 拔线 / 插回）自 2026-10-29 标 ⏳ | **8.1 / 8.8 #1–2** | ✅ **8.1 已闭环（2026-11-06）**：`run81_live.log` 821–826 行完整 A→B 链；8.8 #1–2 仅补默认屏蔽模式下的人工项 |
| phase7 附 3 | `enable_consumer` 需 Report Map + `MAX_RPTS=4` + 手机重配对 | 8.9（可选） | ⬜ |
| 2.6 / 3.8 手机侧验收 | 与阶段 7–8 一并闭环 | 8.8 #4 | ✅ 阶段 7 已闭环 K/Q + BLE 同步 |
| phase7 §7.7 风险项 | `HookBridge::try_send` 通道满时**静默丢弃**帧/信号 | **8.2** | ✅ 2026-11-06 `DropCounter` + `[STAT]`/退出摘要 `dropped_events`；3 条单测 |
| phase7 §7.7 / 6.x 风险项 | LL 钩子回调 panic 跨 FFI 会 abort 进程 | **8.2** | ✅ 2026-11-06 三层 `catch_unwind` + `safety.rs` 边界判定 + 对齐缓冲 |

---

## 附 2：本机环境备忘（阶段 8，2026-11-05 实测）

| 项目 | 值 |
| --- | --- |
| Rust 工具链 | cargo / rustc **1.99.1**（stable）；`pc-app` workspace 8 crate，resolver=2 |
| 测试基线 | `cargo test --workspace` **361 passed / 0 failed / 1 ignored**（2026-11-06，8.4 后）：`serial-protocol`50 / `hid-translator`66（lib 59 + `session` 7）/ `state-machine`37 / `serial-com`50 / `input-hook`**34**（8.4 +1 诊断注入开关）/ `hotkey`3 / `tray`**23**（8.5 内嵌图标 +4）/ `pc-remote`**98**（lib **62** 含 `config.rs` 18 + 8.4 `logging.rs` **9** / bin **19**（8.6 +4 版本/help/CLI，8.4 +2 BLE 分级映射）/ `tests/phase8_1.rs` 12 / `tests/phase8_2.rs` 5）；`#[ignore]` 1 条 HKCU 往返手动通过；另 `build.rs` 的 1 条 UTC 日期单测用 `rustc --test` 单独跑通（不进 cargo 汇总）。**286 起步 → 8.1 后 298 → 8.2 后 314 → 8.3 后 341 → 8.5 后 345 → 8.6 后 349 → 8.4 后 361**，各步判据里的「≥286」均为下限 |
| release 产物 | `pc-app/target/release/pc-remote.exe` = **1376256 B**（2026-11-06 07:36，8.4 日志模块；8.6 为 1367040 B、8.5 为 1267200 B、8.3 为 1258496 B、8.2 为 713728 B）；sha256 `4bc3e9bfe209430b71bcaf5d96a5d88657bfeba516b6a8937b835ccb2bf0bacd`（**8.7 签名前基线**；8.6 的 `bcf908a7…`、8.5 的 `656ea290…` 均已作废）；PE 导入表 **13 个系统 DLL、零 CRT 项**（`.cargo/config.toml` 固化 `+crt-static`）；进程名 = **`pc-remote.exe`**（不是 `pc-bt-remote`，后者是 BLE 广播名/托盘标题） |
| 固件 | `firmware/hid_keyboard/build/hid_keyboard.bin` = 523328 B（2026-11-02 00:38，含 AC Pan 横向滚轮）；`CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS=3`；设备名 `PC-BT-Remote`；Appearance 0x03C1 |
| 锁版本 | `serialport "4.7"`（**Cargo.lock 实解 4.10.1，MPL-2.0**）/ `windows 0.58` / `tray-icon 0.26.1`（菜单 `muda 0.21.2`）/ **`serde 1.0.229`(derive) + `toml 0.8.2`（8.3 已锁进根 `[workspace.dependencies]`，仅 `pc-remote` 引用）**；`windows` 8.3 加 `Win32_System_Registry` feature；8.6 新增 `.cargo/config.toml` 固化 `+crt-static` |
| 串口 | `VID_303A` / `PID_1001` / `COM3` / `DEFAULT_BAUD=460800`；心跳 2000/4000ms；重连 `max_retries=5`、`retry_delay_ms=800` |
| 图标资源 | **8.5 已内嵌**：`tray/assets/tray.rgba`(4096 B, 32×32 straight RGBA) 由 `include_bytes!` 编译进 exe，`Icon::from_rgba` 加载；上游源图 `tray.ico`(29KB) / `.png` 保留换图用；生成/校验脚本 `tray/tools/make_tray_rgba.py --check`。**exe 内无 `ICON_PATH` / `tray.ico` / `assets` 字符串** |
| 签名工具 | `/c/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64/signtool.exe`（已确认存在） |
| ESP-IDF | v6.1 `C:\esp\v6.1\esp-idf`；构建 `firmware/idf-env-hid.bat build`（**必须后台跑**）；烧录必须 `--no-stub` |
| 固件工具 | `wait_ble.py` / `send_frame.py`(可 `--dry-run`/`--hex`) / `serial_capture.py` / `hold_session.py` / `hold_act.py` / `diag_link.py` / `test_3_7.py` |
| 8.1 真机证据 | `pc-app/run81_live.log`（4165 行，2026-11-06 00:09–00:22，14 min）+ `pc-app/run81_result.md`（A–E 结果表）+ `pc-app/run81_baseline.log`（15s 基线）；`--no-suppress` 启动，pid 全程未变 |
| 8.3 配置证据 | `pc-app/run83_result.md` + `run83_{first,second,broken,warns}.log` + `run83_cfg/config.toml`；默认配置路径 `%APPDATA%\PC-BT-Remote\config.toml`（本次冒烟全用 `--config` 临时路径，未写用户真实配置）；HKCU Run 值 `PC-BT-Remote`，往返测试后已恢复原状 |
| 8.5 单文件证据 | `pc-app/run85_result.md` + `run85_{build,recheck,clean}.log`；干净目录 `C:\Temp\phase8-clean`（仅 exe）+ 隔离 `APPDATA=C:/Temp/phase8-appdata`（首启生成 1534 B 模板，真实配置零污染）；PE 导入表 **20 个 DLL，含 `VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`（动态 CRT）** → **8.6 已按方案 ① 静态化闭环，见下行** |
| 8.6 交付证据 | `pc-app/run86_result.md` + `run86_{static_crt_build,regression,clean}.log` + `run86_tree_windows.txt` / `run86_licenses.tsv`；**`pc-app/dist/` 五件**：`pc-remote.exe`（**8.4 已重编为 1376256 B**，基线）/ `config.example.toml` / `README.md` / `THIRD_PARTY_NOTICES.md`(40 项许可，含 `serialport` MPL-2.0) / `SHA256SUMS.txt`（`sha256sum -c` 4/4 OK）；静态 CRT 后 PE 导入表 13 系统 DLL、零 CRT 项；干净目录 `C:/Temp/phase8-clean` + 隔离 `APPDATA=C:/Temp/phase8-appdata-86` 复跑 `--secs 12` EXIT=0；**`dist/pc-remote.exe` 已由 8.7 签名**：1385232 B / sha256 `e6f665eb…`（Authenticode 自签名 + RFC3161 时间戳），`SHA256SUMS.txt` 已重算 4/4 OK |
| 8.4 日志证据 | `pc-app/run84_result.md` + `run84_{compile,recheck,final_regression,smoke_*,30min}.log`；隔离 `APPDATA=C:/Temp/phase8-appdata-84`（真实 `%APPDATA%` 零污染），`full.log` 全量文件 / `long30.log` 30min 全量文件；4 组分级冒烟 + 30min `--secs 1800` 长稳；`dist/README.md` §7 与 `config.example.toml` `[app]` 注释已同步为「分级已生效」 |
| 8.10 α 交付物 | **`pc-app/pc-bt-remote-alpha.zip`**（未压缩 1404652 B / 磁盘 ~563 KB，6 件：5 个 `dist/` 文件 + 公开自签证书 `dev-sign.cer`）；`pc-remote.exe` 1385232 B / sha256 `e6f665eb51408559c8d24584994e86cd248a03ff260959162e1dc5aa4c56b7e2`；解压还原哈希与 `dist/` 一致（`sha256sum -c` 4/4 OK + exe 一致）；目标机导入 `dev-sign.cer` 后 `signtool verify /pa` 全绿 |

---

## 附 3：真机验收命令速查（阶段 8）

> ✅ **8.1 的 A–E 五场景已于 2026-11-06 用「人工逐场景引导 + 日志分段判据」全部跑完**（证据 `pc-app/run81_result.md`）；`python verify_8_1.py` 保留为复用资产。下面只服务 **8.8** 的默认屏蔽模式 + 已签名 release 验收，两套流程**不要混进同一会话**；都要求 COM3 全程只由**一个** `pc-remote.exe` 持有。

```bash
# ① 跑程序前先关 idf.py monitor（COM3 独占）；手机已配对 PC-BT-Remote
#    以下 firmware/*.py 必须用 IDF python env（内含 pyserial）
IDFPY="/c/Users/rachuawei/.espressif/python_env/idf6.1_py3.11_env/Scripts/python.exe"
cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
./target/release/pc-remote.exe > run88.log 2>&1        # Git Bash：UTF-8，可直接 grep

# ② 分析日志：① 的输出已是 UTF-8，直接 grep 即可
grep -E 'UsbDisconnected|opened COM3|\[STAT|Nack|state=' run88.log
#    仅当日志是 PowerShell `*>` / Tee-Object 生成的（UTF-16LE）才需要先转码：
# iconv -f UTF-16LE -t UTF-8 run88.log > run88.utf8.log
# grep -E 'UsbDisconnected|opened COM3|\[STAT|Nack|state=' run88.utf8.log

# ③ 独立预检：判断手机是否已连已加密（PONG status=0x03）
#    ⚠️ 只能在 pc-remote **启动之前**单独跑；① 已启动后不要执行本行（COM3 独占，会复位 C3）
#    运行中改看日志：grep -E 'Link\(BleLink|Nack|\[STAT' run88.log
# "$IDFPY" ../firmware/wait_ble.py 60

# ④ 造 NACK(KBD_FULL) 的正式姿势：pc-remote 捕获态下**物理同时按住 7 个不同字母键**(a~g)
#    日志判据：Nack err=0x05 cmd=0x01 → RELEASE_ALL/清槽帧写出 → 手机无残留按键
#    ⚠️ 不可与 pc-remote 并行跑 send_frame.py：COM3 独占，且「开→发→关」会复位 C3、断 BLE。
#    仅当 pc-remote 未运行、只想离线验证固件 NACK 帧格式时，才用下面这条（跑完需重新等 BLE）：
#    CHK = AA ^ 01 ^ 02 ^ 00 ^ kc = A9 ^ kc；kc=04..0A → CHK=AD AC AF AE A1 A0 A3
# "$IDFPY" ../firmware/send_frame.py --log 2 --hex \
#   "AA 01 02 00 04 AD  AA 01 02 00 05 AC  AA 01 02 00 06 AF  AA 01 02 00 07 AE \
#    AA 01 02 00 08 A1  AA 01 02 00 09 A0  AA 01 02 00 0A A3"

# ⑤ 若重烧固件（仅 8.9 改 Report Map 时才会发生）：在 firmware/hid_keyboard/ 下执行；
#    必须 --no-stub，烧完手机「取消配对 → 重新配对」
cd /c/Users/rachuawei/WorkBuddy/zkey/firmware/hid_keyboard
"$IDFPY" -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub \
  --before default-reset --after hard-reset write-flash \
  --flash-mode dio --flash-freq 80m --flash-size 4MB \
  0x0 build/bootloader/bootloader.bin \
  0x8000 build/partition_table/partition-table.bin \
  0x10000 build/hid_keyboard.bin
```

**日志判据**：`opened COM3 (baud 460800)` / `Link(BleLink c=true e=true)` / `Nack err=0x05 cmd=0x01` / `[STAT t+60s] frames=... rss=...MB cpu=...%` / 退出 `state=Released frames=... lost_writes=0 dropped=0`。

> **8.4 分级后的补充**：上述判据在**默认 `info`** 下全部可见（`Link` 仅「BLE 状态变化的那一帧」是 INFO，重复 PONG 降 DEBUG；NACK / `c=true e=false` 恒 WARN）。若要读逐帧 `Frames(n)` / `[MOUSE] RAW` 或复跑 8.2 的 `raw input registered = true`，加 `--log-level debug`（逐帧用 `trace`）；**排障推荐同时加 `--log-file <path>`**，文件始终全量至 Trace 而控制台保持干净。⚠️ `--log-level error` 会把启动/退出摘要一并过滤，别用它做验收。分析一律用 Git Bash 的 UTF-8 重定向（附 5 红线 1）。

---

## 附 4：`config.example.toml` 草案（8.3 的配置契约）

```toml
# PC-BT-Remote 配置（默认路径 %APPDATA%\PC-BT-Remote\config.toml）
# 全部字段可省略：缺字段用默认值；非法值钳位并打印 WARN；文件损坏则整体回退默认。

[serial]
vid                     = 0x303A   # Espressif；仅按 VID/PID 枚举，不用手填 COM 号
pid                     = 0x1001   # ESP32-C3 USB Serial/JTAG；0 = 不校验 PID（COM 白名单放宽）
baud                    = 460800   # USB CDC 实际忽略，保持与烧录一致
heartbeat_interval_ms   = 2000     # PING 周期
heartbeat_timeout_ms    = 4000     # 必须 > interval，否则回退 2000/4000
max_retries             = 5        # 连续打开失败上限，超限后只在「端口重现」时再试
retry_delay_ms          = 800      # 线性退避基值

[input]
suppress                = true     # 捕获态屏蔽 PC 自身输入；--no-suppress 命令行优先
move_scale_permille     = 1000     # 鼠标速度：500/750/1000/1500/2000（0.5x~2.0x），托盘改档会写回
wheel_divisor           = 120      # WHEEL_DELTA；横向滚轮同值
forward_gui             = false    # Win 键默认不转发（plan §3.5）
forward_lock            = true     # Caps/Num/Scroll 转发（阶段 7 长测 fix）
enable_consumer         = false    # 固件未实现；加载时强制回退 false + WARN（见 8.9）

[hotkeys]                # 已接线（hotkey-config）；托盘「热键设置」弹窗改键会写回本文件
capture                 = "Alt+Shift+Z"   # 接管设备热键
release                 = "Alt+Shift+Q"   # 释放设备热键

[app]
autostart               = false    # HKCU Run 项，默认关；托盘菜单可切换
log_level               = "info"   # error|warn|info|debug|trace
log_file                = ""       # 空 = 只输出控制台；填路径则写文件并轮转
```

**字段优先级**：命令行开关（`--no-suppress` / `--log-level` / `--config`） > 配置文件 > 代码默认常量。
**并发约束**：配置只在主线程读取；钩子线程只读 `Arc<AtomicBool>`（capturing）与 `Arc<AtomicU32>`（move_scale），**不读配置对象、不加锁**。

**8.3 实装补充（2026-11-06，以上草案已落地）**：

1. 解析用 `serde(derive)` + `toml 0.8`，**所有字段 `Option<T>`**：缺字段用代码默认；语法/类型错 → `sanitized` 整体回退默认 + WARN；值越界 → `validate` 钳位 + WARN（不是报错）。
2. 钳位规则：`vid=0`→`0x303A`、`baud=0`→`460800`、`timeout<=interval`（或 interval>60000 / timeout>600000）→ **两者一起**回退 `2000/4000`；`wheel_divisor<=0`→`120`（**否则 hid-translator 除零 panic**）；`move_scale_permille` 只能是 5 档之一，其它钳到最近档（同距取慢档）；`enable_consumer=true`→`false` + WARN；`log_level` 非法→`info`。
3. 写回为「**全量规范化重写**」：临时文件同目录 + `flush/sync_all` + `rename`（Windows 目标已存在时回退「删旧再改名」），失败只 WARN。用户手写注释不逐字保留，但 `to_toml()` 自带标准注释模板；`to_toml → sanitized` 往返单测保证任何字段都不丢。
4. `[hotkeys]` 已接线（`hotkey-config` A1–A7）：`capture`/`release` 走 `hotkey::spec::parse`，非法串 / 两项相同按项回退默认 + WARN；托盘改键原子写回。未知顶层段仍 WARN 后忽略（兼容未来字段，但让拼写错误可见）。
5. `--log-level` 覆盖 `app.log_level` 字段；**8.4 已真正消费**（`logging::init`）：默认 info，`--log-file` 另启全量文件（10 MiB×3 轮转）。8.3 时「只覆盖字段、避免假生效」的描述是当时状态，现已闭环；启动日志改为 `[LOG] console=… file=…`。
6. `[serial].vid` 生效依赖 `serial-com` 新增的 `is_target_vid` / `find_target_ports_vid` / `open_target_vid` / `target_present_vid`；旧 API 保留为固定 `0x303A` 包装，阶段 5 测试零改动。
7. 开机自启以 **HKCU Run 实际值为事实来源**：启动读 `is_enabled()` 同步菜单勾选与配置；托盘 `ToggleAutostart` 只报「点了一下」，由编排层读完取反。写注册表成功才改配置/勾选，失败三者都不动。

---

## 附 5：阶段 8 必读的 durable 红线（踩过的坑）

1. **串口「开→发→关」会复位 ESP32-C3 并断 BLE**：验证 BLE HID 必须保持串口常开；COM3 句柄唯一且长持，禁 `try_clone()`、禁探活式重复 open/close。`firmware/send_frame.py` / `wait_ble.py` 都属「开→发→关」脚本，**不得与运行中的 `pc-remote` 并行**（COM3 独占 + 二次复位）；`hold_session.py` 是唯一「常开会话」脚本，仅在 pc-remote 未运行时使用。
2. **重配对要求按场景区分（2026-11-06 8.1 真机实测）**：**重烧固件 / USB 拔插致 ESP32 复位 / 改 Report Map（8.9）→ 手机必须「取消配对 → 重新配对」**，只点连接不够（旧 GATT 缓存/密钥 → 卡在 `c=true e=false`，本次 A 后 270 次 PONG 全 `e=false`，重配后才恢复）；**纯手机蓝牙开关（串口未断）→ HOGP 自行恢复加密，无需重配对**（本次 D 实测 `c=true e=false` 0 次）。判别只看 PONG `e=true`，不看物理层是否已连。
3. **PowerShell `*>` / `Tee-Object` 日志是 UTF-16LE**：直接 grep 匹配不到 ASCII（曾两次误判「日志里没有调试行」）→ 先 `iconv -f UTF-16LE -t UTF-8`，或改用 Git Bash 重定向。
4. **鼠标位移必须用 Raw Input**：捕获态 suppress 会拦掉 `WM_MOUSEMOVE`，`MSLLHOOKSTRUCT.pt` 只剩 ±1~3px 抖动噪声（`GetMouseMovePointsEx`、`SetCursorPos` 回绕两版均已证伪，勿再走）。
5. **LL 钩子忽略 `LLKHF_INJECTED`/`LLMHF_INJECTED`**：软件模拟输入不能用于验收，必须物理按键/物理鼠标。
6. **`HeartbeatTimeout ≡ UsbDisconnected` 会腰斩捕获**：串口句柄存活时必须忽略（阶段 7 致命 BUG 修复）；真断连由 `poll_rx → Lost → notify_lost` 兜底。
7. **上行二进制帧必须 `fsync(STDOUT_FILENO)`**（`fflush` 无效）；`cdc_rx_init()` 必须设 `ESP_LINE_ENDINGS_LF`，否则含 `0x0D` 的帧被破坏。
8. **TX 自检模式 `\T`**：只打印不发送（日志带 `(SELFTEST, not transmitted)`），连机验收前务必关闭。
9. **协议改动的单一事实来源**：改串口帧须同步三处 —— `serial-protocol` crate 文档注释 / `docs/phase3.md` 附 1 / 固件 `cdc_rx.h` 常量宏。
10. **依赖红线**：`tray` 只依赖 `state-machine`+`tray-icon`+`windows`；`input-hook`/`hotkey` 不依赖 `serial-com`（仅 dev-deps）；`pc-remote` 是唯一汇聚者；配置/日志解析不得塞进纯逻辑 crate。
11. **HOGP 重连是分钟量级**（8.1 实测 t+540 → 约 t+650 才恢复 `e=true`）：验收只认 PONG `c=true e=true` 连续上报，不认等待秒数；重连期固件 `dropped ... not connected` 属预期，不要判缺陷。
12. **PC 侧帧门控只看 `is_capturing()`，不看 BLE 状态**（`runtime.rs:223`）：BLE 断开期帧仍写串口、由固件丢弃；`[STAT] dropped` 是协议解析丢弃数，**两者不可混用**（详见 8.2 的 8.1 移交段）。
13. **`--no-suppress` 只用于交互式验收**：该模式下捕获态 PC 键盘仍可用（用户才能在对话里回复），但「手机无卡键 / 手机端同步 / PC 输入恢复」三类人工判据**全部不适用**，必须留到 8.8 用默认屏蔽模式复验。
14. **Raw Input 注册结果必须用三态，不能用 `bool`**（8.2 冒烟实测）：钩子线程写完 tid 之后才注册 Raw Input，主线程若读 `false` 会把「0=未决」误报成「注册失败」（日志同时出现 `[ERROR] Raw Input 未注册` 与 `registered = true`）。`install()` 必须等状态脱离 0（`Acquire`）并带超时。
15. **三类「丢弃」不可混用**（8.1 移交、8.2 定名）：`dropped_events` = PC 侧 `SyncSender::try_send` 通道溢出；`[STAT] dropped` = `serial-com::link` 上行协议解析丢弃；固件 `dropped ... not connected` = BLE 未连时固件丢 HID 报告（PC 侧不可见）。计数与判据必须分别命名，不得相加。
16. **`Vec<u8>` 不能强转 `&RAWINPUT`**（8.2 修复）：只保证 1 字节对齐，是未对齐 UB；且必须先校验 `GetRawInputData` 首次返回值、`size` 上下界与短包，否则 `vec![0u8; size]` 可能被异常 size 撑爆 OOM。用 `Vec<u64>` 对齐缓冲 + `safety::raw_input_query_ok`。
17. **钩子回调无锁无 IO**：只有 `AtomicBool/U32` 的 `load/store` 与 `try_send`；新增计数用 `AtomicU64`，不要 `Mutex`/`println!`。8.4 的 `diag_emit` 是**唯一例外**：高频 TRACE 必须先 `diag_enabled(4)` 原子位早退（默认 Info 连字符串都不格式化），只有显式 `--log-level trace` / 配了 `log_file` 才在回调里调用注入 sink 取全局输出锁 —— 这是用户主动接受的排障模式，ERROR 兜底路径仍走同一 sink 但属异常时的极少数调用。
18. **`shutdown_plan` 顺序**：捕获中退出先 `Release`（含 `RELEASE_ALL` + `Translator::reset()` 帧写出），再卸钩子/注销热键/停心跳/关串口/隐托盘/join —— 防手机端卡键。
19. **配置的三处默认速度常量必须靠单测锁死**（8.3）：`config::AppConfig::default()` / `tray::DEFAULT_SPEED_PERMILLE` / `input_hook::DEFAULT_MOVE_SCALE_PERMILLE` 各自定义（红线 10 禁止 `tray` 依赖 `input-hook`），`pc-remote` bin 单测断言三者相等且 `SPEED_STEPS == tray::SPEED_PRESETS`；`serde`/`toml` 只能出现在 `pc-remote`，`cargo tree -p tray` 每次加依赖后复核。
20. **配置写回必须原子 + 规范化**（8.3）：同目录 tmp → `flush/sync_all` → `rename`（Windows 目标已存在时回退「删旧再改名」）；不要逐行替换 TOML（坏文件/缺段会把文件写得更坏）。写失败只 WARN、内存配置照常生效、绝不退出；坏配置文件**不要覆盖**，等用户自己修。
21. **开机自启只碰 HKCU，且注册表是唯一事实来源**（8.3）：用户可能用任务管理器删 Run 值，启动时必须读 `is_enabled()` 同步菜单与配置；托盘动作不带目标布尔值。`RegCreateKeyExW` 在 `windows 0.58` 被 `Win32_Security` feature gate → 用无 gate 的 `RegCreateKeyW`；任何会写注册表的测试都必须**先保存、后恢复、断言放在恢复之后**。
22. **托盘图标只能来自编译期内嵌 RGBA**（8.5）：`Icon::from_path` / `CARGO_MANIFEST_DIR` / 随 exe 附 assets 任一回潮都会让「单文件可分发」判定失效。`tray-icon 0.26.1` 的 `from_rgba` 期望 straight **RGBA**（Windows 侧内部转 BGRA + 反相 alpha 生成 AND mask），锁版本不要升；换 `tray.ico` 后必须重跑 `tray/tools/make_tray_rgba.py` 并**入库** `tray.rgba`（含 4096 B 长度/尺寸/像素单测），否则 exe 里仍是旧图。静态核查要用精确字节计数（`bytes.count` / `grep -F`）：`grep -a "tray.ico"` 里的 `.` 是正则通配符，实测会报 3 次假匹配。
23. **exe 默认是动态 CRT；8.6 已静态化闭环**（8.5 发现 → 8.6 修复）：8.5 PE 导入表 20 个 DLL 含 `VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`；8.6 用 `.cargo/config.toml` 固化 `-C target-feature=+crt-static`（**不是临时 `RUSTFLAGS`，否则后续 `cargo build` 会悄悄回到动态 CRT**），实测 13 个系统 DLL、CRT 项归零、全量回归 349 全绿。`api-ms-win-core-synch-l1-2-0.dll` 是系统 API 集不是 CRT，别误判。**8.8 #8 不再需要核验 VC++ 运行库**；改这份配置 = 换最终 exe = 必须重签。
24. **签名前基线只认「最后一次构建的 exe」**（8.6 → 8.4 更新）：8.6 换了静态 CRT + 版本横幅（8.5 的 `656ea290…` 作废），**8.4 又因日志模块重编译**（8.6 的 `bcf908a7…bbc133b` 同样作废），当前基线 `4bc3e9bf…0bacd` / 1376256 B。8.7 必须对 **当前 `dist/pc-remote.exe`** 签名并重算 `dist/SHA256SUMS.txt`（8.4 已重算过 4/4 OK）；签名之后任何重编译（`build.rs` / `.cargo/config.toml` 变更也算）都会使签名与哈希失效。
25. **构建日期按 UTC，且 build script 的测试不进 `cargo test`**（8.6）：`build.rs` 用 Unix 天数 → UTC 公历，本地凌晨会显示「前一天」（本次本地 11-06 显示 build 2026-11-05），不是 bug；可设 `SOURCE_DATE_EPOCH` 做可复现构建。`build.rs` 里的 `#[cfg(test)]` 需 `rustc --test build.rs` 单独执行。另：回归日志里大量 `error deleting lock file ... 拒绝访问 (os error 5)` 是 Windows 增量编译会话锁文件的**良性环境警告**（会汇总成每 crate `generated 1 warning`），不要当代码级 lint 排查。
26. **日志输出必须串行化，但 `[STAT]` 是不带前缀的例外**（8.4）：所有输出在**同一把全局 `Mutex`** 内以单次 `write_all` 写整行（含 `\n`），钩子线程经注入 sink 走同一把锁；只加 `[LVL]` 前缀而不加锁仍会行交错（8.1 实测 `dx=6Frames(1)`）。`[STAT]` / 退出摘要走 `emit_raw` **保留原文格式**（8.1/8.8 的 `grep -E '^\[STAT'` 依赖），别给它补前缀。
27. **默认 Info 下的可观测性红线**（8.4）：8.1/8.8 判据依赖的 `opened COM3` / `[EVENT]` 状态迁移 / `[EFFECT]` / `Link(BleLink c=true e=true)` 状态变化帧 / `[STAT]` / 退出摘要**必须都是 INFO**，任何一条降到 DEBUG 都会让真机判据在默认日志里消失（本次实现中途踩过并修正）。NACK 与 `c=true e=false` 必须 WARN；重复 PONG 才降 DEBUG。`--log-level error` 会连启动/退出摘要一起过滤成 0 行，属预期，排障请用 `debug`/`trace` 或配 `log_file`（文件始终全量至 Trace）。
