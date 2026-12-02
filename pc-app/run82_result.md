# 阶段 8.2 执行结果（异常保护与错误边界）

- 执行时间：2026-11-06 00:31–00:55
- 范围：代码加固 + 单测 + release + 15s 真机冒烟闭环；**物理故障注入（7 键 NACK 等）留待用户在设备前执行**
- 产物：`target/release/pc-remote.exe` 713728 B（00:52）；日志 `pc-app/run82_smoke.log`（57 行）

## 代码改动

| 文件 | 改动 |
| --- | --- |
| `input-hook/src/safety.rs`（新增） | 纯逻辑、跨平台可测的 Raw Input 安全判定：`raw_input_query_ok` / `raw_input_copy_ok` / `is_relative_mouse` / `aligned_word_count` + 常量（错误哨兵、4096B 上限、绝对定位位）；8 条单测 |
| `input-hook/src/hook.rs` | ① 3 个 `extern "system"` 回调（键盘/鼠标/窗口过程）用 `catch_unwind + AssertUnwindSafe` 包住，panic 降级为透传而非 abort；② 裸指针 null 检查；③ `handle_raw_input` 改用 `safety::*` 判定 + **`Vec<u64>` 8 字节对齐缓冲**（原 `Vec<u8>` 强转 `&RAWINPUT` 是未对齐 UB，且无长度下限）；④ 消息泵 `WM_INPUT` 也包 `catch_unwind`，防解析异常杀死消息泵；⑤ `HookGuard::Drop` / `HotkeyHandle::Drop` 的 `Mutex::lock().unwrap()` 改 poison-safe；⑥ `install()` 忙等加 5s 超时 + 错误提前检查（旧版线程 panic 会**无限忙等**）；⑦ 第二个 `SetWindowsHookExW` 失败时先卸载第一个；⑧ Raw Input 注册结果三态回传（见下方竞态） |
| `input-hook/src/lib.rs` | 导出 `pub mod safety` |
| `pc-remote/src/hooks.rs` | 新增 `DropCounter`（`Arc<AtomicU64>`，`Relaxed fetch_add`，钩子线程零锁零 IO）；`HookBridge::emit_frames/signal` 与热键线程 `try_send` 失败均计数；3 条单测 |
| `pc-remote/src/runtime.rs` | `Host` trait 加**默认空实现** `on_effect(Effect)`（不破坏阶段 7/8.1 的 FakeHost）；`Runtime::apply` 兑现每个 Effect 前上报 → 真机日志可观测 |
| `pc-remote/src/main.rs` | `[STAT]` / 退出摘要新增 `dropped_events`；`RealHost::on_effect` 打印 `[EFFECT] ...`；Raw Input 注册失败明确 ERROR + 降级常驻；钩子安装失败明确报错退出（不静默半死）；3 处既有测试补参数 |
| `pc-remote/tests/phase8_2.rs`（新增） | 5 条场景回归：断连 4 Effect 可观测 + 清槽帧、退出顺序 + 两帧 RELEASE_ALL、NACK(0x05) 清槽、其它 NACK/Unexpected 仅诊断、`on_effect` 默认实现兼容旧宿主 |

## ⚠️ 冒烟发现并修复的真竞态

第一次 15s 冒烟日志同时出现：

```
5:[ERROR] Raw Input 未注册：鼠标位移不可用 ...
7:[MOUSE] raw input registered = true
```

根因：`install()` 只等钩子线程写回 tid（线程开头第一行），而 Raw Input 注册发生在其后；主线程此时读 `AtomicBool` 拿到「还没来得及写」的 `false`，误判断注册失败。

**修复**：把 `bool` 改成**三态 `AtomicU8`**（`0=未决 / 1=成功 / 2=失败`），`install()` 在返回前带 5s 超时等待状态脱离 0，`raw_input_ready()` 用 `Acquire` 判定 `==1`。修复后日志顺序正确、零假 ERROR：

```
4:[MOUSE] raw input registered = true
5:钩子已安装（键盘+鼠标 LL 钩子；Ctrl+Alt+Shift+K 接管 / Q 释放）
6:Raw Input 已注册（鼠标位移走 WM_INPUT 设备相对量）
7:热键已注册（K/Q 双保险）
10:[EFFECT] StartHeartbeat
12:[EFFECT] UpdateTray(ConnectedIdle)
55:退出中：state=ConnectedIdle frames=0 lost_writes=0 dropped=0 dropped_events=0
56:  beat stop
57:已退出
```

`panic|ERROR|panicked|abort` 扫描 = **0 行**；`[EFFECT]` 日志首次让状态迁移在真机可见（8.1 移交缺口闭环）。

## 验证结果

| 项 | 结果 |
| --- | --- |
| `cargo test --workspace` | **314 passed / 0 failed**（298 基线 + safety 8 + hooks 3 + phase8_2 5） |
| `cargo clippy --workspace --all-targets` | 零新增代码警告（仅既存 `serial-protocol` 3 条 `contains()`；Windows 增量编译 `.lock` 删除失败噪声非代码问题） |
| `cargo build --release -p pc-remote` | 成功，713728 B |
| 15s 真机冒烟 | exit 0、`dropped_events=0`、零 panic/ERROR、`[EFFECT]` 可观测、优雅退出 |

## 三类「丢弃」语义（8.1 移交要求的命名分离）

| 名称 | 来源 | 含义 |
| --- | --- | --- |
| `dropped_events` | `DropCounter`（PC 侧 `SyncSender::try_send` 失败） | AppEvent 通道溢出；长稳应为 0 或个位数 |
| `dropped`（`[STAT]`） | `serial-com::link` | **上行协议解析**丢弃（坏字节 / 未知帧） |
| 固件 `dropped ... not connected` | ESP32-C3 | BLE 未连时固件丢弃 HID 报告，**PC 侧不可见** |

三者不可混用、不可相加。

## 故障注入表状态

| 注入 | 覆盖方式 | 结果 |
| --- | --- | --- |
| 无效 Raw Input 数据（短包 / 异常长度 / 错误哨兵 / 非鼠标 / 绝对定位） | `safety.rs` 8 条离线单测 + 代码早退 | ✅ |
| 填满 `AppEvent` 通道 / 接收端已走 | `hooks.rs` 计数单测 | ✅ |
| 拔 COM3 时正处于捕获态、先 RELEASE_ALL 再关串口 | `phase8_2.rs` 2 条 + 8.1 A 真机（当时无 `[EFFECT]`，现已可观测） | 🟨 逻辑已验；带新日志的真机复验移交 8.8 |
| 捕获态**物理**同时按 7 个不同字母键 → 固件 `NACK 0x05` | `phase8_2.rs` NACK 清槽回归（PC 侧） | ⬜ **待用户物理操作**（固件侧 NACK 从未真机触发） |
| 坏 `config.toml` / 删图标资源回退 | 依赖 8.3 / 8.5 的加载接口 | ⬜ 移交 8.3 / 8.5 |
| 热键被其它程序占用 → 仅钩子降级 | 代码已 `.ok()` 降级 + 启动日志明确提示 | 🟨 待真机占用复验 |

## 遗留与移交

- **8.4**：`[EFFECT]` 目前是无级别裸 `println!`，需收编进统一 logger（INFO）；`[MOUSE] RAW` 与 `Frames(n)` 跨线程行交错需输出锁；`c=true e=false` 加密降级应给 WARN。
- **8.6 README**：`Ctrl+Alt+Del` 系统保留、Win 键默认不转发、LL 钩子忽略注入事件（软件模拟不能验收）——本步只确认约束，声明文档待 8.6 写。
- **8.8**：默认屏蔽模式下复验 7 键 NACK、拔插、PC 输入恢复。
- 本步未改动固件、未改串口帧协议、未改状态机语义；`shutdown_plan` 的 3 条顺序测试阶段 7 已有，本步补的是「语义组合 + 可观测」回归。
