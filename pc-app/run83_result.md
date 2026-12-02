# 阶段 8.3 执行结果：配置落盘 `config.toml` + 速度持久化

> 执行日期：2026-11-06　|　范围：`docs/phase8.md` §8.3　|　无真机依赖（四次 release 冒烟 + 1 条注册表往返）

## 1. 交付物

| 文件 | 类型 | 内容 |
| --- | --- | --- |
| `pc-remote/src/config.rs` | 新增（纯逻辑，18 单测） | `AppConfig` / `SerialCfg` / `InputCfg` / `AppCfg`、`Default`、`from_toml`、`validate`、`sanitized`、`to_toml`、原子写回 `write_atomic` / `save` / `load_or_default`、`path_under`、`nearest_speed` |
| `pc-remote/src/autostart.rs` | 新增（Windows 绑定） | `is_enabled` / `set_enabled`，只动 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PC-BT-Remote`，无需管理员 |
| `pc-remote/src/lib.rs` | 改 | 暴露 `pub mod config` |
| `pc-remote/src/main.rs` | 改 | `--config` / `--log-level` / `--no-suppress` 解析、配置注入、托盘改速度写回、开机自启切换、7 条 bin 单测 + 1 条 `#[ignore]` 注册表往返 |
| `pc-remote/src/runtime.rs` | 改 | `Runtime::with_config(Config, Heartbeat)`，心跳周期不再硬编码；`TrayAction::ToggleAutostart` 兜底空操作 |
| `pc-remote/src/serial_worker.rs` | 改 | `WorkerConfig` 加 `vid`，改用 `open_target_vid` / `target_present_vid` |
| `serial-com/src/filter.rs` / `port.rs` | 改（兼容包装 + 2 单测） | 新增 `is_target_vid` / `find_target_ports_vid` / `open_target_vid` / `target_present_vid`，旧 API 保持原语义 |
| `input-hook/src/lib.rs` / `hook.rs` | 改 | `HookOptions` 加 `translator: hid_translator::Config`，钩子线程安装时一次性拷进 `Translator` |
| `tray/src/lib.rs` / `win.rs` | 改 | 新增 `MENU_ID_AUTOSTART` / `TrayAction::ToggleAutostart` / 可勾选菜单项 / `set_autostart` |
| `Cargo.toml` / `pc-remote/Cargo.toml` | 改 | workspace 锁 `serde 1 / toml 0.8`；`windows` 加 `Win32_System_Registry` |

**依赖红线复核**：`cargo tree -p tray --depth 1` 仍只有 `state-machine` + `tray-icon 0.26.1` + `windows 0.58`；7 个非汇聚 crate 的 `Cargo.toml` 里 `serde`/`toml` 引用数均为 0。

## 2. 验证数据

| 项 | 结果 |
| --- | --- |
| `cargo test --workspace` | **341 passed / 0 failed**（314 基线 + 27 新增：`config` 18 / `filter` 2 / bin 7）；另有 1 条 `#[ignore]` 手动执行通过 |
| `cargo clippy --workspace --all-targets` | 零新增代码警告（只剩既存 `serial-protocol` 3 条 `contains()`；增量编译 `.lock` 删除失败为环境噪声） |
| `cargo build --release -p pc-remote` | 成功，`pc-remote.exe` = **1 258 496 B**（8.2 为 713 728 B；增加来自 serde/toml 静态链接） |
| 首启生成默认配置 | ✅ `--config run83_cfg/config.toml` 不存在 → 自动建父目录 + 写带注释模板 + `[CFG] 首次运行` |
| 改档重启 | ✅ 文件改 `move_scale_permille=1500` → 重启日志 `[CFG] ... speed=1500`；托盘勾选由 `tray.set_move_scale(1500)` 同步 |
| 非法值钳位 | ✅ `wheel_divisor=0` → WARN + 回退 120（防除零）；`enable_consumer=true` → WARN + 强制 false |
| 命令行优先级 | ✅ `config.suppress=true` + `--no-suppress` → 日志 `suppress=false（config=true，--no-suppress=true）` |
| 坏文件回退 | ✅ `[serial\nvid=...` → `[WARN][CFG] 配置解析失败…` + 默认 `speed=1000` + `exit 0`、干净退出；**不覆盖用户坏文件** |
| 多项告警 | ✅ 心跳 `5000/1000` → 回退 `2000/4000`；速度 `99999` → 钳到 `2000`；`[hotkeys]` → v1 不开放；`[typo]` → 未知段忽略 |
| 四次冒烟公共判据 | 均 `exit=0`、`已退出`、`state=ConnectedIdle frames=0 lost_writes=0 dropped=0 dropped_events=0`、零 `panic`/`ERROR` |
| 开机自启读写往返 | ✅ `cargo test -p pc-remote --bin pc-remote autostart_roundtrip -- --ignored` PASS；运行前后 PowerShell 查 `HKCU:\...\Run` 均「无 PC-BT-Remote 值」，**已恢复原状、无残留** |

**日志证据**：`run83_first.log` / `run83_second.log` / `run83_broken.log` / `run83_warns.log`（Git Bash 重定向，UTF-8）；配置样本 `run83_cfg/config.toml`。

## 3. 与原计划判据的差异（已回填 §8.3 / 附 4）

1. **写回是「全量规范化」**：托盘改速度 / 切换自启会重写整份文件（带标准注释模板），用户手写注释不逐字保留。刻意取舍——逐行替换在坏 TOML / 缺段时容易写坏文件；`to_toml → sanitized` 往返单测锁死不会丢失任何字段。
2. **`--log-level` 只覆盖字段、8.4 才消费**：本次不实现日志分级，加载时会打印 `[CFG] --log-level 覆盖 …（8.4 日志分级消费）`，避免「开关看着生效其实没生效」。
3. **`[hotkeys]` 保留但不接线**：出现即 WARN 后忽略（K/Q 硬编码在 `classify` / `hotkey` / `state_tooltip` 三处，见 §8.3 风险）。
4. **`[serial].vid` 真正生效**需要 `serial-com` 新增 4 个 `*_vid` API；旧 API 全部保留为固定 `0x303A` 的包装，阶段 5 的 48 条测试零改动。
5. **开机自启以注册表为事实来源**：启动时读 `is_enabled()` 同步菜单勾选与配置（用户可能用任务管理器删了 Run 值）；托盘动作只报「点了一下」，不携带目标布尔值。
6. **`RegCreateKeyExW` 在 windows 0.58 被 `Win32_Security` feature gate** → 改用无 gate 的 `RegCreateKeyW`，避免多引一个 feature（见附 5）。

## 4. 未覆盖 / 留尾

| 项 | 归属 | 说明 |
| --- | --- | --- |
| 托盘**目视**：改档后右键菜单勾选停在 1.5x、点「开机自启」后勾选变化 | 8.8 真机 | 需人在设备前点击；本次只验证了配置读回 + 代码路径 + 注册表往返单测 |
| `log_level` / `log_file` 实际生效（分级、文件轮转） | 8.4 | 8.3 只做校验、持久化与命令行覆盖 |
| 干净目录用**默认** `%APPDATA%\PC-BT-Remote\config.toml` 跑一次 | 8.5 / 8.8 | 本次全部用 `--config` 临时路径，未污染用户真实配置 |
| 坏 `config.toml` + 删图标资源同时注入 | 8.2 故障注入表 | 坏文件项本次已单验；删图标资源依赖 8.5 内嵌图标后该项失效 |

⚠️ 四次 `--secs 3` 冒烟各开关了一次 COM3，按 8.1 实测结论 ESP32-C3 会复位、手机可能卡在 `c=true e=false`；下次真机验收前需「取消配对 → 重新配对」。
