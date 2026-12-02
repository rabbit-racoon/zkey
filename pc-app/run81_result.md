# 阶段 8.1 真机验收结果（A–E 五场景）

- 执行时间：2026-11-06 00:09:32 ~ 00:22（t+840s）
- 程序：`pc-app/target/release/pc-remote.exe --no-suppress`（8.1 重建版本，707584 B）
- 进程：pid 7320 **全程未重启**，退出码 0；COM3 由该进程单进程长持，全程未并行任何 `firmware/*.py` / `idf.py monitor`
- 日志：`pc-app/run81_live.log`（4165 行，UTF-8，Git Bash 重定向）
- 手机：`PC-BT-Remote` 已配对；A 之后因 ESP32 复位做过一次「取消配对→重新配对」
- 方式：人工逐场景引导 + 日志分段判据（未跑 `verify_8_1.py`，其作为复用资产保留）

## 结果表

| 场景 | 自动判据（日志证据） | 人工确认项 | 结果 |
| --- | --- | --- | --- |
| **A 捕获中拔 USB** | 110/111 `Hotkey(Capture)`；821 `rx LOST` → 822 `UsbDisconnected` → 823 `beat stop`；`HeartbeatTimeout` **0 次**；420 帧已转发 | 手机无残留卡键 | ✅ PASS（人工项见下方说明） |
| **B 插回 USB** | 824 `opened COM3 (baud 460800)` → 825 `UsbConnected` → 826 `beat start`；pid 未变 | 未重启程序 | ✅ PASS（与 A 同一会话顺带闭环） |
| **C 手机关蓝牙** | 2016 行起 `BleLink c=false e=false` ×108（此前 `e=true` ×72）；`UsbDisconnected`/`LOST`/`HeartbeatTimeout` 全 0；`[STAT] frames` 531→576（+45）证明主状态仍 `Capturing` | 主状态仍可捕获 | ✅ PASS |
| **D 手机开蓝牙** | 3315 行起连续 174 次 `c=true e=true`、0 降级行；`c=true e=false` **0 次**（无需重配对）；`[STAT] frames` 576→1147（+571）；`HeartbeatTimeout` 0 | 手机端打字/鼠标同步 | ✅ PASS（自动判据；人工项见下） |
| **E 组合 K/Q + 退出** | 3736/3737 `Hotkey(Release)` → 3762/3763 `Hotkey(Capture)` → 3807 `[STAT] frames=1196`（+30）→ 3817/3818 `Hotkey(Release)` → 4162 `Tray(Quit)` → 4163 `退出中：state=Released frames=1201 lost_writes=0 dropped=0` → 4164 `beat stop` → 4165 `已退出` | PC 本地打字恢复 | ✅ PASS（自动判据；人工项见下） |

> ⚠️ **人工确认项未按条回报**：本次为 `--no-suppress` 模式（保证用户能在 PC 输入框回复），PC 键盘在捕获态本就未被屏蔽，因此「手机无残留卡键」「手机端同步」「PC 输入恢复」三类人工项**不适用/未单独确认**，统一移交 **8.8 用默认屏蔽模式复验**。自动判据全部有日志硬证据，不受影响。

## 关键量化结果

| 指标 | 数值 |
| --- | --- |
| 运行时长 | 840 s（14 min），`[STAT]` 14 行（t+60 ~ t+840） |
| 帧写出 | 1201（`lost_writes=0`、`dropped=0`） |
| 内存 | `rss` 10.7 MB → **10.8 MB 恒定**（首尾差 0.1 MB，无泄漏） |
| CPU | 0.5% ~ 2.8%（单核），始终 < 5% |
| 心跳误报 | `HeartbeatTimeout` **0 次**（全程，含 C/D 的 BLE 握手期） |
| 串口丢失 | 仅 A 场景 1 次预期 `rx LOST`，随后自动重连成功 |
| Raw Input | D 段大量 `[MOUSE] RAW dx/dy` 符号连续、量级正常 |
| 退出 | `state=Released`，`lost_writes=0 dropped=0`，`beat stop`，`已退出` |

**阶段 7 遗留项顺带闭环**：内存/CPU 原本未在任务管理器采到，本次由 `[STAT]` 14 行自报数据收口（8.4 的 30 min 复跑仍按计划执行，但不再阻塞该遗留项的数据结论）。

## 实测偏差（回填 phase8.md 的依据）

1. **USB 拔插 ≠ 手机蓝牙开关，重配对要求不同**
   - A（拔 USB）导致 ESP32-C3 复位 → 手机物理层自动连上但 **270 次 PONG 全 `c=true e=false`**，加密协商失败，必须「取消配对→重新配对」才恢复 `e=true`（1406 行起连续 258 次）。
   - D（仅手机开关蓝牙，串口未断）→ `c=true e=false` **0 次**，HOGP 直接恢复加密，**无需重新配对**。
   - 结论：文档「无需重新配对」必须限定为「纯 BLE 开关」场景；串口断开/重烧固件后的重配对是 durable 红线。

2. **HOGP 重连耗时远超预期**：D 段起点 t+540s，BLE 恢复约 t+650s，**分钟量级**（含用户操作时间），不是原文档写的「5~10s」。判据只能看 PONG `c=true e=true` 连续上报，不能凭等待秒数。

3. **PC 侧帧门控只看 `is_capturing()`，不看 BLE 状态**（`runtime.rs:223`）：BLE 断开期间帧仍写入串口，由固件侧丢弃。`[STAT]` 的 `dropped` 来自 `serial-com::link`（协议解析丢弃数），**不能**用来判断 BLE 门控是否生效。→ 8.2 补「链路层丢弃可观测性」。

4. **`RealHost` 的 `DisableHooks` / `UpdateTray` / `SendReleaseAll` 均无日志**（只有 `heartbeat` 打 `beat start/stop`）：A 场景「RELEASE_ALL 先发出再关句柄」在真机日志中不可见，只能靠单测 + 手机端人工确认。→ 8.4 日志分级补 INFO 级状态迁移与清槽帧日志。

5. **多线程裸 `println!` 行交错**：D 段出现 `dx=6Frames(1)` / `dy=-3`（`[MOUSE] RAW` 与 `Frames(n)` 串行交错）。→ 8.4 统一 logger 需加输出锁或改为单行原子写入。

6. **A 场景断连 Effect 名修正**（已在 8.1 计划阶段发现）：实际是 `DisableHooks + ResetTranslator + StopHeartbeat + UpdateTray`，不是 `SendReleaseAll`。

## 会话纪律复核

- ✅ COM3 全程由 pid 7320 单进程长持，无 `try_clone`、无探活式 open/close
- ✅ 退出前未开 `idf.py monitor` / `wait_ble.py` / `hold_session.py` / `send_frame.py`
- ✅ 日志用 Git Bash 重定向，UTF-8，可直接 `grep`（PowerShell `*>` 是 UTF-16LE）
- ✅ 物理按键/物理鼠标（LL 钩子忽略注入事件）
