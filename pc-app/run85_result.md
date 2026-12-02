# 阶段 8.5 执行结果：托盘图标内嵌 + 单文件便携化

> 执行日期：2026-11-06　|　范围：`docs/phase8.md` §8.5　|　用户指示：**暂缓 8.4，先执行 8.5**（8.5 不依赖 8.4；8.4 的日志分级仍为 ⏳）
> 结论：**代码 / 单测 / 全量回归 / release / 干净目录自动判据全绿**；「另一台机器 + 托盘图标人工目视」留 8.8 #8。

## 1. 交付物

| 文件 | 类型 | 内容 |
| --- | --- | --- |
| `tray/tools/make_tray_rgba.py` | 新增 | 纯 Python 标准库（无 Pillow）ICO 目录解析 → 32×32 PNG 帧 → `zlib` 解压 + PNG filter 0~4 反算 → straight RGBA；支持 `--check` 逐字节校验产物与源 ICO 是否同步 |
| `tray/assets/tray.rgba` | 新增（**入库**） | 32×32×4 = **4096 B**，sha256 前缀 `02a2bd9f45d77b38`，601/1024 像素非透明，alpha∈[0,255]，中心像素 `(0,195,122,255)`（与源图绿色 Z 一致 → R/B 通道未反） |
| `tray/src/lib.rs` | 改 | **删除**开发态 `ICON_PATH`；新增 `TRAY_ICON_RGBA`（`include_bytes!`）/ `TRAY_ICON_W=32` / `TRAY_ICON_H=32` / 纯函数 `validate_icon_rgba`；旧「路径存在」单测换成 4 条内嵌字节不变量测试；模块文档改写 |
| `tray/src/win.rs` | 改 | `load_icon()` 从 `Icon::from_path(ICON_PATH, None)` 改为 `validate_icon_rgba` + `Icon::from_rgba(rgba, 32, 32)`；新增 Windows 单测 `load_icon_from_embedded_rgba_returns_ok` |
| `tray/examples/show_tray.rs` | 改 | 启动时打印内嵌图标尺寸/字节数，便于 8.8 人工目视核对 |
| `run85_build.log` / `run85_recheck.log` / `run85_clean.log` | 新增 | 全量回归 / clippy 复检 / 干净目录冒烟日志（Git Bash 重定向，UTF-8） |

**依赖红线复核**：`cargo tree -p tray --depth 1` 仍只有 `state-machine` + `tray-icon 0.26.1` + `windows 0.58.0`；未新增任何 crate 依赖，`tray` 仍是纯逻辑 + Windows 绑定两层。

## 2. 验证数据

| 项 | 结果 |
| --- | --- |
| `python tray/tools/make_tray_rgba.py --check` | exit 0，产物与 `tray.ico` 32×32 帧逐字节一致 |
| `cargo test -p tray` | **23 passed / 0 failed**（19 → 23：删旧路径测试 -1，新增 4 条纯逻辑内嵌字节测试 + 1 条 Windows `load_icon()` Ok 断言） |
| `cargo test --workspace` | **345 passed / 0 failed**（8.3 基线 341 + 4），另有 1 条 `#[ignore]` 未跑；clippy 修复后**又复跑一次**仍 345 全绿（`run85_recheck.log` 末尾） |
| `cargo clippy --workspace --all-targets` | exit 0，**零新增代码警告**；仅剩既存 `serial-protocol` 3 条 `contains()`。首轮发现 2 条新 lint `chunks_exact_to_as_chunks`（`tray/src/lib.rs:79/286`），已用 `step_by(4)` 索引改写后复检归零（`run85_recheck.log`） |
| `cargo build --release -p pc-remote` | 成功，`pc-remote.exe` = **1 267 200 B**（8.3 为 1 258 496 B，+8 704 B），sha256 `656ea29073d6347f052970a8073e1c7ebdefa97b22ed960a42c55e25fe53c9f9` |
| exe 精确字节扫描 | 完整 4096 B RGBA blob 在 exe 中出现 **1 次**；`CARGO_MANIFEST_DIR` / `tray.ico` / `tray.rgba` / `assets` / `zkey/pc-app/tray` 的**精确字节计数全为 0**（编译期嵌入、无运行时路径）。⚠️ `grep -a "tray.ico"` 会因正则 `.` 通配报 3 次**假匹配**，判定请用 `bytes.count` 或 `grep -F` |
| 干净目录 | `C:\Temp\phase8-clean` 仅有 `pc-remote.exe` 一个文件（无 assets、无 Cargo.toml、无 Rust/ESP-IDF 环境）；**运行前后目录内容不变** |
| 干净目录冒烟 | `APPDATA=C:/Temp/phase8-appdata ./pc-remote.exe --secs 12` → **EXIT=0**；`托盘已创建`、`raw input registered = true`、钩子/热键已安装、`opened COM3 (baud 460800)`、`Link(BleLink c=true e=true)` 连续上报；退出 `state=ConnectedIdle frames=0 lost_writes=0 dropped=0 dropped_events=0`；**零** `panic`/`ERROR`/`HeartbeatTimeout`/`Disconnected` |
| 默认配置路径（8.3 留尾） | 未带 `--config`，走 `default_config_path()` 分支；隔离 APPDATA 下首启生成 `PC-BT-Remote\config.toml`（1534 B）。运行后确认真实 `%APPDATA%\PC-BT-Remote\config.toml` **不存在**，零污染 |
| PE 导入表（分发自检） | 20 个 DLL：系统 DLL（kernel32/user32/shell32/gdi32/advapi32/setupapi/cfgmgr32/psapi/comctl32/oleaut32/ntdll/bcryptprimitives）+ **`VCRUNTIME140.dll` + 6 个 `api-ms-win-crt-*`**（详见 §3 偏差③） |

**日志证据**：`run85_clean.log`（48 行）、`run85_build.log`、`run85_recheck.log`。

## 3. 与原计划的差异 / 新发现

1. **「首字节非全零」判据不成立**：图标是绿色 Z 且四角透明，`tray.rgba` 前 16 B 恰为全零。单测改为作用于全文件：`bytes.iter().any(!=0)` + 可见像素 > 200 + 至少一个 `alpha=255` + 至少一个 `alpha=0`，比「看首字节」更能挡住空资源 / 全透明 / alpha 被压平。
2. **`ICON_PATH` 直接删除**，没有保留作「开发态诊断」：只要常量还在，就有被改回 `from_path` 的风险。源 `tray.ico`/`tray.png` 仍保留在仓库，作为换图时的上游资源。
3. ⚠️ **8.6 文档里「MSVC 目标静态 CRT」的假设被实测证伪**：PE 导入表含 `VCRUNTIME140.dll` 与 `api-ms-win-crt-math/string/runtime/stdio/locale/heap-l1-1-0.dll`，即**动态链接 CRT**。Win10/11 自带 UCRT，但 `VCRUNTIME140.dll` 来自 VC++ 2015–2022 Redistributable，纯净机器可能缺失。8.6 需在「评估 `RUSTFLAGS=-C target-feature=+crt-static` 全量回归」与「README 注明需 VC++ 运行库」之间决策；8.8 #8 的「另一台未装 Rust/ESP-IDF 的机器」验收必须带上这条判据。**本次未擅自改构建配置**（会影响 8.6 打包与 8.7 签名的最终 exe）。
4. **托盘图标「可见」的人工目视未做**：计划用 PowerShell + `System.Drawing` 截屏右下角作为客观证据，但 `Add-Type` 被当前环境安全策略拒绝（按规则不换等价手段重试），故留 **8.8 #8**。代码层证据已闭环：Windows 单测证明内嵌 RGBA 能构造 `HICON`、运行日志 `托盘已创建`、exe 内含完整 4096 B 像素。
5. **默认 `%APPDATA%` 路径用隔离目录等价验证**：8.3 留尾「干净目录用默认配置跑一次」已覆盖自动判据（首启生成模板），但未写用户真实配置；8.8 #10 的托盘勾选目视仍待。
6. ⚠️ 本次 `--secs 12` 冒烟**开关了一次 COM3**，按 8.1 实测结论 ESP32-C3 会复位；**下次真机验收前手机可能需「取消配对 → 重新配对」**（附 5 红线 2）。
7. **8.4 暂缓不影响 8.5**：日志仍是全量 `println!`（12 s 就 48 行、`Link`/`Frames` 高频），本步判据只看「无 panic/ERROR + 托盘创建 + EXIT=0」，不依赖日志分级。

## 4. 状态与留尾

| 项 | 归属 | 说明 |
| --- | --- | --- |
| 8.5 自动判据 | ✅ 本步 | 内嵌资源、单测、全量回归、clippy、release、干净目录启动、默认路径首启 |
| 托盘图标人工目视 + 另一台机器/干净账户 | **8.8 #8** | 需人在设备前看右下角（或「隐藏的图标」三角）；另一台机器还需验证 VC++ 运行库前提 |
| CRT 静态化决策 / README 依赖声明 / `config.example.toml` 四件交付包 | **8.6** | 本步已给出 PE 导入表实测数据 |
| 签名后干净目录再跑一次 | **8.7 → 8.8 #8** | 签名会改 exe，8.5 的哈希是签名前基线 |
| 日志分级 + 30min `[STAT]` 复跑 | **8.4（用户指示暂缓）** | 未开工 |

**8.10 Check Matrix #6**（`pc-remote.exe` 单文件可分发）：8.5 自动判据已绿 → 从 ⬜ 升 🟨，仍未全绿（缺 8.6 交付包、8.7 签名、8.8 #8 人工项）。

## 5. 复现命令

```bash
cd /c/Users/rachuawei/WorkBuddy/zkey/pc-app

# ① 资源可复现性（换图后必跑）
python tray/tools/make_tray_rgba.py --check
python tray/tools/make_tray_rgba.py            # 重生成 assets/tray.rgba（会改入库文件）

# ② 回归 + release
cargo test -p tray
cargo test --workspace
cargo clippy --workspace --all-targets
cargo tree -p tray --depth 1
cargo build --release -p pc-remote

# ③ 干净目录单文件冒烟（隔离 APPDATA，不污染真实配置）
mkdir -p /c/Temp/phase8-clean /c/Temp/phase8-appdata
cp target/release/pc-remote.exe /c/Temp/phase8-clean/
cd /c/Temp/phase8-clean
APPDATA='C:/Temp/phase8-appdata' ./pc-remote.exe --secs 12 \
  > /c/Users/rachuawei/WorkBuddy/zkey/pc-app/run85_clean.log 2>&1
echo "EXIT=$?"
# 判据：EXIT=0；目录里仍只有 exe；日志「托盘已创建」且零 panic/ERROR
```
