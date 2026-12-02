# 阶段 8.6 执行结果：全量回归 + release + 打包 + 使用文档

- 日期：2026-11-06（本地；`--version` 的 build date 为 **UTC 2026-11-05**，属预期）
- 范围：`docs/phase8.md` §8.6；**8.4 按用户指示仍暂缓**，8.6 不依赖 8.4。
- 结论：✅ **完成**。全量回归 349 passed / 0 failed、clippy 零代码级 warning、
  静态 CRT 单文件 exe、交付包五件、干净目录 EXIT=0。
- 证据：`run86_static_crt_build.log` / `run86_regression.log` / `run86_clean.log` /
  `run86_tree_windows.txt` / `run86_licenses.tsv` / `dist/`。

---

## 1. Check Matrix（8.6 验收表逐条）

| 项 | 标准 | 实测 |
| --- | --- | --- |
| `build --workspace --all-targets` | exit 0 | ✅ `EXIT_BUILD_ALL=0` |
| `test --workspace` | ≥286 passed / 0 failed | ✅ **349 passed / 0 failed / 1 ignored**（8.5 基线 345 + 4 条 8.6 新单测） |
| `clippy --workspace --all-targets` | **零**代码级 warning（含清掉既存残留） | ✅ `EXIT_CLIPPY=0`；`manual_contains` 3 条已清，过滤后非良性 warning 0 条 |
| 依赖方向 | `tray` 不含 `serial-com`/`input-hook`/`hid-translator`；无环 | ✅ `tray` depth1 = `state-machine` + `tray-icon 0.26.1` + `windows 0.58`；`pc-remote` depth1 = 7 子 crate + `serde`/`toml`/`windows`，唯一汇聚者不变 |
| release | 单文件产出，干净目录启动 OK | ✅ `pc-remote.exe` **1 367 040 B**，干净目录 `--secs 12` **EXIT=0** |
| 交付包 | 四件齐全；README 覆盖限制与排错 | ✅ **五件**（多一份 `SHA256SUMS.txt`）；README 11 节覆盖连接/配对、热键、5 档速度、配置、HKCU 自启、日志、`Ctrl+Alt+Del`/Win/注入/侧键/媒体键限制、排错速查 |

---

## 2. 代码改动

| 文件 | 变更 |
| --- | --- |
| `serial-protocol/src/decoder.rs` | 3 条 `res.iter().any(...)` → `res.contains(...)`，清掉阶段 3/5 既存 clippy `manual_contains` 残留（历史记 4 条，实测剩 3 条） |
| `pc-remote/build.rs` | **新增**：纯标准库算 UTC 构建日期（Howard Hinnant `civil_from_days`），`cargo:rustc-env=BUILD_DATE`；支持 `SOURCE_DATE_EPOCH`；`rerun-if-changed=build.rs` 避免每次增量重链；自带 1 条日期算法单测 |
| `pc-remote/src/main.rs` | `VERSION_LINE`（版本 + 编译期 build date）、`HELP_BODY`、`EarlyAction` 纯分类 + `run_early_action`；`--version`/`-V`/`--help`/`-h` **早于配置/COM3/托盘**退出；启动横幅从写死「phase 8.3」改为版本行；新增 `--log-file <path>` 覆盖 `app.log_file`（与 8.3 的 `--log-level` 对称，8.4 才消费）；删除已被取代的 `parse_cli()`；新增 4 条纯逻辑单测 |
| `.cargo/config.toml` | **新增**：`[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]`，让任何 build/test/clippy 使用同一套 CRT 配置 |
| `dist/config.example.toml` | **新增**：全部字段 + 容错/优先级/写回规则注释（与 `config.rs::to_toml()` 默认值一致） |
| `dist/README.md` | **新增**：11 节使用文档，覆盖 plan §8.6 要求的全部章节 |
| `dist/THIRD_PARTY_NOTICES.md` | **新增**：40 个 Windows 目标外部依赖的许可证清单与获取方式 |
| `dist/SHA256SUMS.txt` | **新增**：四个文件校验和，`sha256sum -c` 全 OK |

依赖零新增；`tray` 依赖树保持 3 项、无环。

---

## 3. 关键决策：静态 CRT（8.5 移交的分发风险）

8.5 实测默认 release 的 PE 导入表含 `VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`
（20 个 DLL，动态 CRT），纯净机器可能缺 VC++ 2015–2022 Redistributable。
8.6 在计划给的二选一中选择 **① 静态化**，并固化进 `.cargo/config.toml`（不是临时环境变量），
保证 8.7 签名前后任何构建都一致。

| 对比 | 8.5（动态） | 8.6（静态） |
| --- | --- | --- |
| PE 导入 DLL 数 | 20 | **13**（全为系统 DLL） |
| CRT 相关项 | `VCRUNTIME140.dll` + 6× `api-ms-win-crt-*` | **0** |
| exe 大小 | 1 267 200 B | **1 367 040 B**（+99 840 B） |
| sha256 | `656ea290…c55e25fe53c9f9` | **`bcf908a7e496608a97913ec115a31b33557f6f78258f56cd4bf528a8abbc133b`** |

导入表（13）：`kernel32 / user32 / shell32 / oleaut32 / gdi32 / comctl32 /
api-ms-win-core-synch-l1-2-0 / bcryptprimitives / psapi / advapi32 / setupapi / cfgmgr32 / ntdll`。
`api-ms-win-core-synch-l1-2-0.dll` 是 **Windows 系统 API 集**（Core 同步原语），不是 CRT，
所有受支持 Windows 版本自带；判定脚本只把 `api-ms-win-crt-*` 与 `VCRUNTIME*` 计入 CRT。

⚠️ **8.5 记录的「8.7 签名前基线 `656ea290…`」作废**，以 8.6 的 `bcf908a7…` 为准。
8.7 必须对 **`dist/pc-remote.exe`** 签名并重算 `SHA256SUMS.txt`；签名后不要再重编译。

---

## 4. 交付包（`pc-app/dist/`）

| 文件 | 大小 (B) | sha256 前缀 |
| --- | --- | --- |
| `pc-remote.exe` | 1 367 040 | `bcf908a7…` |
| `README.md` | 10 047 | `f6d7cb8c…` |
| `config.example.toml` | 2 282 | `9eee3615…` |
| `THIRD_PARTY_NOTICES.md` | 4 095 | `95db40de…` |
| `SHA256SUMS.txt` | 331 | —（自身不入校验） |

`sha256sum -c SHA256SUMS.txt` → 4 个文件全 `OK`；`dist/pc-remote.exe`、
`target/release/pc-remote.exe`、干净目录副本三者哈希一致。

**第三方许可**：Windows 目标实际参与构建的外部 crate 40 个，
33×`MIT OR Apache-2.0`、3×`Apache-2.0 OR MIT`、1×`Apache-2.0 AND MIT`、1×`MIT`、
1×`(MIT OR Apache-2.0) AND Unicode-3.0`、**1×`MPL-2.0`（`serialport 4.10.1`）**；
无 GPL/LGPL/AGPL。清单由 `cargo tree --target x86_64-pc-windows-msvc --prefix none`
+ registry `Cargo.toml` 的 `license` 字段生成（`run86_tree_windows.txt` / `run86_licenses.tsv`）。

---

## 5. 干净目录冒烟（最终 exe）

`C:\Temp\phase8-clean` 仅 1 个 exe（无 assets / Cargo.toml / Rust 环境），
隔离 `APPDATA=C:/Temp/phase8-appdata-86`，`--secs 12` → **EXIT=0**（`run86_clean.log`）：

- `[CFG] 首次运行：已写入默认配置模板`（隔离目录生成 1534 B 模板）；
- 版本化横幅 `pc-remote 0.1.0 (build 2026-11-05, windows-x86_64)`；
- `托盘已创建` → `[MOUSE] raw input registered = true` → 钩子/热键安装 → `opened COM3 (baud 460800)`；
- `Link(BleLink c=true e=true)` 持续；退出 `state=ConnectedIdle frames=0 lost_writes=0 dropped=0 dropped_events=0`；
- 零 `panic` / `ERROR` / `IconLoad` / `HeartbeatTimeout` / `Disconnected`；
- 真实 `%APPDATA%\PC-BT-Remote\config.toml` **不存在**（零污染）；干净目录运行前后不变。
- `--version` / `--help` 从 `dist/pc-remote.exe` 直接跑通（不碰 COM3 / 配置 / 托盘）。

---

## 6. 偏差与留尾

1. **交付包是五件而非四件**：计划把哈希并入四件叙述，实际单列 `SHA256SUMS.txt` 便于 `sha256sum -c`。
2. **计划写「单元测试清单：无新增」，实际新增 4 条**：版本行、help 开关完整性、早期退出分类、
   `--log-file` 解析都是易漂移的纯逻辑，值得锁死；因此 345 → **349**。
   另 `build.rs` 自带 1 条日期单测，用 `rustc --test build.rs` 单独跑通（cargo 不会自动跑 build script 的测试）。
3. **build date 显示 2026-11-05**：`build.rs` 按 UTC 天数换算，本地时间为 11-06 凌晨；属预期，README 与 help 已注明 UTC 口径。
4. **clippy 日志中的大量 `warning: error deleting lock file ... 拒绝访问 (os error 5)`**：Windows 增量编译会话锁文件删除失败的良性环境警告（8.5 亦出现），
   每个 crate 汇总成 `generated 1 warning`；**不是代码级 lint**，过滤后 0 条，`EXIT_CLIPPY=0`。
5. **① 号交付件目前未签名**：计划写「签名后的 exe」，但 8.7 尚未执行；README §0 已明确
   「未做 Authenticode 签名 / SmartScreen 可能提示」。8.7 后需替换 dist exe 并重算哈希。
6. **托盘图标人工目视 / 另一台机器**仍留 8.8 #8（8.5 的 PowerShell `Add-Type` 截屏被环境策略拒绝，未换等价手段重试）。
   VC++ 运行库前提这一判据 **已由静态 CRT 消除**，8.8 #8 不再需要核验它。
7. ⚠️ 本次冒烟又「开→关」了一次 COM3，按 8.1 实测 ESP32 会复位；
   **下次真机验收前手机可能需「取消配对 → 重新配对」**。

---

## 7. 复现命令

```bash
cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app
rustc --test pc-remote/build.rs -o /tmp/build_rs_test.exe && /tmp/build_rs_test.exe
cargo build --workspace --all-targets
cargo test  --workspace                  # 349 passed / 0 failed / 1 ignored
cargo clippy --workspace --all-targets  # EXIT=0，零代码级 warning
cargo tree -p tray --depth 1
cargo tree -p pc-remote --depth 1
cargo tree -p pc-remote --target x86_64-pc-windows-msvc --prefix none > run86_tree_windows.txt
cargo build --release -p pc-remote
sha256sum target/release/pc-remote.exe
cd dist && sha256sum -c SHA256SUMS.txt
```
