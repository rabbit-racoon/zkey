# 阶段 8.4 执行结果：日志分级 + 30 分钟 `[STAT]` 复跑

- 日期：2026-11-06（用户先指示暂缓 8.4、做完 8.5/8.6 后恢复执行）
- 范围：`docs/phase8.md` §8.4；**不改变架构、状态机语义、串口帧协议**
- 交付：`pc-remote/src/logging.rs` 新模块 + 全量打印点分级 + 钩子线程注入式诊断 + 交付包同步
- 结论：✅ **代码 / 12 条新单测 / 全量回归 / 静态 CRT release / 4 组分级冒烟 / 30min 长稳全部闭环**；K/Q 物理循环与手机端目视留 8.8 #5

---

## 1. 做了什么

| 文件 | 变更 |
| --- | --- |
| `pc-remote/src/logging.rs` | **新增**。`Level` 五级 + `parse_level`（大小写/非法回退 info）+ 纯函数 `should_log` / `should_rotate` / `rotated_path` / `format_timestamp` / `format_line` / `format_stat`；全局 `Mutex<Inner>` 内**单次 `write_all` 写整行**（输出串行化）；`RollingFile` 10 MiB×3 轮转（轮转前先 drop 文件句柄，Windows 才允许 rename）；`log_error!`~`log_trace!` 五个宏；`emit_raw`（给 `[STAT]` 保留原文格式）；`diag_sink`（`fn(u8,&str)`，供 `input-hook` 注入）；`init` 失败只 WARN 降级、绝不中断启动 |
| `pc-remote/src/lib.rs` | `pub mod logging;`，模块文档补 8.4 说明 |
| `pc-remote/src/main.rs` | 36 处 `println!` 全部收编分级；logger 在**任何运行日志之前**由 `app.log_level` / `app.log_file` + CLI 覆盖初始化，`input_hook::set_diagnostic_sink` 在 `install()` 之前注入；`print_stats` 改用 `logging::format_stat` + `emit_raw(Info)`；`link_level` / `is_ble_change` 纯函数（BLE 状态变化帧提 INFO、重复 PONG 降 DEBUG、NACK 与 `c=true e=false` 恒 WARN）；`RxStatus::Events` 取消重复 `  rx ...` 打印；心跳误报 WARN 60s 节流；退出摘要 / `[EFFECT]` / 状态迁移提 INFO；`HELP_BODY` 更新 |
| `pc-remote/src/hooks.rs` | 热键注册失败由裸 `eprintln!` 改 `log_warn!` |
| `input-hook/src/lib.rs` | **新增** `DiagnosticSink = fn(u8,&str)` + `OnceLock` / `AtomicBool` / `AtomicU8`：`set_diagnostic_sink` / `diag_enabled` / `diag_emit`。级别用 u8 传，**不产生对 `pc-remote` 的反向依赖**；默认未注入时完全静默 |
| `input-hook/src/hook.rs` | 7 处 `eprintln!` 改 `diag_emit`；`[MOUSE] RAW` 在 LL 回调里先 `diag_enabled(4)` 原子位早退（**连 `format!` 都不执行**），默认 Info 下钩子线程零 IO、零锁 |
| `pc-remote/src/config.rs` | `LOG_LEVELS` / `AppCfg` / `to_toml` 模板注释更新为「8.4 已消费」；**字段与默认值未改** |
| `dist/README.md` | §4 开关表、§5 配置、§7 **重写为完整分级映射表**、§9 / §10 同步；明确 `--log-level error` 会过滤启动/退出摘要 |
| `dist/config.example.toml` | `[app]` 两行注释与程序 `to_toml()` 模板逐行对齐 |
| `dist/pc-remote.exe` + `dist/SHA256SUMS.txt` | **重建并重算**（8.4 重编译换了最终 exe；8.6 的 `bcf908a7…` 作废） |

### 分级映射（实装）

| 级别 | 内容 |
| --- | --- |
| ERROR | 钩子/Raw Input 安装失败、串口真丢失（`rx LOST` / `ping LOST`）、钩子回调 panic 兜底 |
| WARN | NACK、未知帧、`c=true e=false` 加密降级、配置/日志回退、热键降级、心跳误报忽略（60s 节流）、开机自启设置失败 |
| INFO | 启动横幅、`[CFG]`、`[EVENT]` 状态迁移、`[EFFECT]`、`opened COM3`、托盘/钩子/热键就绪、**BLE 状态变化的那一帧 Link**、`[STAT]`、退出摘要 |
| DEBUG | 重复 PONG `Link(BleLink ...)`、`Frames(n)`、`beat start/stop`、Raw Input 注册水印 |
| TRACE | `[MOUSE] RAW dx/dy`（20ms 节流）、构建水印、trace 启用确认 |

输出格式 `[HH:MM:SS.mmm][LEVEL] 消息`（UTC）；**唯一例外**是 `[STAT]` / 退出摘要走 `emit_raw` 保留原文（8.1/8.8 的 `grep -E '^\[STAT'` 依赖）。配置 `log_file` 非空时，文件**始终全量记录到 Trace**，控制台仍按级别过滤。

---

## 2. 测试与回归

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 新单测 | `cargo test -p pc-remote -p input-hook` | **12 条新增全绿**：`logging.rs` 9（5×5 分级矩阵含「ERROR 永不被过滤」、解析大小写/非法、u8 往返、时间戳跨天、整行格式、轮转 saturating 边界、`[STAT]` 7 字段、写文件集成、轮转生成 `.1`）+ `input-hook` 1（注入开关/级别门控）+ bin 2（BLE 变化映射 / `last_ble` 去重）。计划要求 ≥4 |
| 全量构建 | `cargo build --workspace --all-targets` | exit 0 |
| 全量测试 | `cargo test --workspace` | **361 passed / 0 failed / 1 ignored**（8.6 基线 349 → +12）；分 crate：`hid-translator`66 / `serial-protocol`50 / `serial-com`50 / `state-machine`37 / `input-hook`**34** / `hotkey`3 / `tray`23 / `pc-remote`**98**（lib 62 + bin 19 + `phase8_1` 12 + `phase8_2` 5） |
| clippy | `cargo clippy --workspace --all-targets` | **零代码级 warning**；日志中的 `error deleting lock file … 拒绝访问 (os error 5)` 是 Windows 增量编译会话锁文件的良性环境警告（红线 25） |
| release | `cargo build --release -p pc-remote` | **1 376 256 B**，sha256 `4bc3e9bfe209430b71bcaf5d96a5d88657bfeba516b6a8937b835ccb2bf0bacd`（静态 CRT 配置 `.cargo/config.toml` 未改） |
| 交付包 | `sha256sum -c dist/SHA256SUMS.txt` | **4/4 OK**；`dist/pc-remote.exe` 与 `target/release` 哈希逐字节一致 |
| 依赖树 | `cargo tree -p pc-remote --depth 1` / `cargo tree -p input-hook --depth 1` | **零新增外部依赖**（`logging.rs` 只用标准库）；`input-hook` 生产依赖仍是 `hid-translator` + `state-machine` + `windows`，**未反向依赖 `pc-remote`、未引入 `serial-com`**（红线保持），`Cargo.lock` 仍 145 个 package |
| 配置模板 | 静态比对 `config.rs::to_toml` 模板 vs `dist/config.example.toml` `[app]` 段 | 两行注释与空格**逐行一致** |

证据：`run84_compile.log` / `run84_clippy.log` / `run84_recheck.log` / `run84_regression.log` / `run84_final_regression.log`。

---

## 3. 分级冒烟（干净目录 + 隔离 APPDATA）

`C:\Temp\phase8-clean` 仅 1 个 exe（无 assets / Cargo.toml / Rust 环境），`APPDATA=C:/Temp/phase8-appdata-84`，Git Bash UTF-8 重定向，每组 `--secs 10`：

| 组 | 命令附加 | EXIT | 控制台 | 判据 |
| --- | --- | --- | --- | --- |
| info | 默认 | 0 | **15 行，全 INFO** | 零 DEBUG / TRACE / ERROR；`opened COM3`、`[EVENT] UsbConnected`、`[EFFECT]`、退出摘要全可见 |
| debug | `--log-level debug --log-file .../full.log` | 0 | 43 行（16 INFO + 27 DEBUG） | 文件 `full.log` **45 行**含 DEBUG+TRACE 全量（比控制台多 2 条 TRACE） |
| error | `--log-level error` | 0 | **0 行** | 本次无 ERROR；启动/退出摘要被一并过滤，符合「仅看致命错误」语义 |
| badlevel | `--log-level verbose` | 0 | 16 行（15 INFO + 1 WARN） | WARN `app.log_level="verbose" 非法，回退 "info"` |

- **行交错扫描零命中**：`dx=…Frames(` / `dy=…Link(` / 畸形前缀均无；每行都有 `[HH:MM:SS.mmm][LVL]`（`[STAT]` 除外）。
- 真实 `%APPDATA%\PC-BT-Remote\config.toml` 未被创建/改写（零污染）。
- 证据：`run84_smoke_{info,debug,error,badlevel}.log`、`run84_smoke_summary.log`、`C:/Temp/phase8-appdata-84/full.log`。

---

## 4. 30 分钟长稳复跑

<!--STATS30-->

---

## 5. 偏差与发现

1. ⚠️ **「`Link(BleLink)` 全降 DEBUG」会让 8.8 判据消失**：8.8 前置环境表与 `dist/README.md` §2.3 都要求默认日志看到 `Link(BleLink c=true e=true)`。实现中途发现后改为维护 `last_ble: Option<(bool,bool)>` —— **状态变化帧 INFO、重复 PONG DEBUG**；`c=true e=false` 恒 WARN。30min 日志第 14 行即为 INFO 的 `Link(BleLink c=true e=true)`，验证有效。
2. **`[STAT]` 与退出摘要不带 `[LVL]` 前缀**：计划同时要求「统一前缀」与「`[STAT]` 格式不变」，冲突时按后者优先（8.1/8.8 grep 脚本依赖），但仍走同一把输出锁并受级别门控。
3. **日志文件全量至 Trace**：默认 15 行控制台 / 45 行文件（10s），30min 同理；排障不必重启加 `debug`。轮转 10 MiB×3 由纯函数 + 写文件单测覆盖（30min 日志远未达阈值）。
4. **心跳误报 WARN 加 60s 节流**：8.1 实测 BLE 握手空窗可连续数百个 PONG 周期触发误报，直接 WARN 会制造新洪流。
5. **`input-hook` 旧日志级别变动**：`raw input registered = true` 从 stderr 裸打印改 DEBUG（8.2 冒烟复跑需 `--log-level debug`）；`[MOUSE] RAW` 改 TRACE + 原子位早退。主线程的 `Raw Input 已注册` INFO 行覆盖同一信息，默认级别不丢可观测性。
6. **`--log-level error` 输出 0 行**：属预期但易误判为「程序没起来」，已在 README §7 与 `--help` 显式说明。
7. ⚠️ **最终 exe 被换掉**：8.6 的 `bcf908a7…` 与 `dist/SHA256SUMS.txt` 全部作废重算；**8.7 必须签当前 `dist/pc-remote.exe`**。
8. ⚠️ **本次共 5 次「开→关」COM3**（4 组冒烟 + 30min 长稳），按红线 2 下次真机验收前手机可能需「取消配对 → 重新配对」。

---

## 6. 复现命令

```bash
cd C:/Users/rachuawei/WorkBuddy/zkey/pc-app
cargo test --workspace
cargo clippy --workspace --all-targets
cargo build --release -p pc-remote

# 干净目录分级冒烟（Git Bash，UTF-8）
mkdir -p /c/Temp/phase8-clean /c/Temp/phase8-appdata-84
cp target/release/pc-remote.exe /c/Temp/phase8-clean/
cd /c/Temp/phase8-clean
export APPDATA='C:/Temp/phase8-appdata-84'
./pc-remote.exe --secs 10 > run_info.log 2>&1
./pc-remote.exe --secs 10 --log-level debug --log-file 'C:/Temp/phase8-appdata-84/full.log' > run_debug.log 2>&1
./pc-remote.exe --secs 10 --log-level error > run_error.log 2>&1
./pc-remote.exe --secs 10 --log-level verbose > run_badlevel.log 2>&1

# 30 分钟长稳
./pc-remote.exe --secs 1800 --log-file 'C:/Temp/phase8-appdata-84/long30.log' > run30.log 2>&1
grep -E '^\[STAT' run30.log
grep -Ein 'panic|\[ERROR\]|HeartbeatTimeout|Disconnected' run30.log   # 期望无命中
```

---

## 7. 留尾

- **8.8 #5**：K/Q 物理循环 ≥5 次 + 键鼠帧 + 手机端无卡键目视 + 默认屏蔽模式复验（自动长稳不注入模拟输入，LL 钩子会忽略）。
- **8.8 #8**：8.7 签名后的干净目录复跑 + 托盘人工目视 + 另一台机器。
- 10 MiB 真实大文件轮转仅单测覆盖，如要真机验证属 8.8 可选项。
- `docs/phase8.md` 已升 **v1.6**（8.4 状态 ✅、Check Matrix #4/#5、附 1/2/3/4/5 同步）。
