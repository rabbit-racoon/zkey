# ZKey（pc-remote）

把 Windows 本机的键盘与鼠标经 USB 串口 + ESP32-C3 BLE HID 转发给手机：按热键「接管」后，
PC 的键鼠输入实时出现在手机上，再按「释放」恢复 PC 本机控制。

- 版本：`pc-remote 0.1.0`，构建日期见 `zkey.exe --version`（UTC）。
- 平台：Windows 10/11 x86_64，交互式桌面会话。
- 单文件：`zkey.exe` 已内嵌托盘图标，**无需附带任何资源文件**；C 运行库静态链接，
  **不依赖 VC++ 2015–2022 Redistributable，也不依赖 .NET**（8.6 实测 PE 导入表只剩系统 DLL）。
- **窗口形态（8.11）**：本 exe 为 Windows **GUI 子系统**程序，双击 / 开机自启 / 快捷方式启动
  都**不会弹出终端窗口**，只在右下角显示托盘图标。需要在终端里看日志或 `--version` 时，
  请从 cmd / PowerShell 启动；双击运行时日志自动写入
  `%APPDATA%\ZKey\zkey.log`（详见 §7）。

---

## 0. 交付包内容

| 文件 | 说明 |
| --- | --- |
| `zkey.exe` | 主程序（唯一必需文件） |
| `zkey-config.example.toml` | 配置示例与全部字段注释（程序不读取此文件） |
| `zkey-README.md` | 本文档 |
| `zkey-THIRD_PARTY_NOTICES.md` | 第三方依赖与许可证汇总 |
| `zkey-SHA256SUMS.txt` | 交付文件校验和（用 `Get-FileHash` 复核） |

> 当前 exe 已做 **Authenticode 自签名 + RFC3161 时间戳**（阶段 8.7 已完成；签名对象 sha256 见 `zkey-SHA256SUMS.txt`）。自签名证书仍不能消除 SmartScreen 首次「未知发布者」警告（需 OV/EV 证书 + 声誉积累），但组织/Defender 策略可按签名放行；目标机把 `zkey-dev-sign.cer` 导入「受信任的根证书颁发机构」后 `signtool verify /pa` 即全绿。

---

## 1. 运行前提

1. 已烧录本项目 ESP32-C3 BLE HID 固件（USB Serial/JTAG，`VID_303A / PID_1001`），
   固件对外广播名 **`ZKey`**。
2. PC 与开发板用 USB 数据线连接；**COM 口独占**：运行本程序时不要同时开
   `idf.py monitor`、串口调试助手、`send_frame.py` / `wait_ble.py`（会抢端口并复位板子）。
3. 手机支持 BLE HID（HOGP）。Android / iOS 均可，系统蓝牙设置里能配对键盘类设备。
4. 必须在**已登录的交互式桌面会话**运行：服务会话 / 锁屏 / RDP 未登录状态下，
   LL 钩子与 Raw Input 无法安装。

---

## 2. 首次连接与配对

1. 先接好 USB，再启动 `zkey.exe`（右下角托盘出现图标；若被折叠，点任务栏「^」）。
2. 手机：系统蓝牙 → 搜索新设备 → 选择 **`ZKey`** → 确认配对/连接。
3. 观察启动日志中的 `Link(BleLink c=true e=true)` 或工具 PONG `status=0x03`：
   `bit0 = connected`、`bit1 = encrypted`，**两个都为 1 才是真正就绪**。
   双击启动时看 `%APPDATA%\ZKey\zkey.log`；从终端启动时直接看窗口输出。
4. ⚠️ **重烧固件 / USB 拔插导致 ESP32 复位 / 修改 HID Report Map 之后，手机必须
   「取消配对 → 重新配对」**，只点连接不够（旧 GATT 缓存/密钥会卡在 `c=true e=false`，
   表现为连上就掉或按键无输出）。纯手机蓝牙开关（串口没断）HOGP 会自行恢复，无需重配对。
5. 手机侧中文输入法把空格当「选词上屏」，看不到空格是输入法行为，不是转发缺陷。

---

## 3. 日常使用

| 操作 | 效果 |
| --- | --- |
| `Alt+Shift+Z` | **接管手机**：开始把 PC 键鼠转发给手机（默认同时屏蔽 PC 本机输入） |
| `Alt+Shift+Q` | **释放控制**：发 `RELEASE_ALL` 清掉手机端所有按键，恢复 PC 本机输入 |
| 双击托盘图标 | 按当前状态在「接管 / 释放」间切换 |
| 右键托盘 → 接管手机 / 释放控制 | 同热键 |
| 右键托盘 → 状态 | 灰显的当前状态（未连接 / 已连接 / 接管中） |
| 右键托盘 → 鼠标速度 | 5 档：0.5x / 0.75x / 1.0x / 1.5x / 2.0x（500/750/1000/1500/2000 ‰），改档即时生效并写回配置 |
| 右键托盘 → 热键设置 → 接管设备热键 / 释放设备热键 | 弹窗改热键（见 §3.1） |
| 右键托盘 → 开机自启 | 勾选后写 `HKCU\...\Run`（见 §6） |
| 右键托盘 → 退出 | 走优雅退出：先发 `RELEASE_ALL`，再关串口、卸载钩子、移除图标 |

退出后本机键盘恢复正常；若从终端启动，`Q` 释放那一下的 `q` 会刻意透传到 PC（防卡键），
终端里出现一个字母属预期，不是钩子泄漏。

### 3.1 自定义接管 / 释放热键

右键托盘 →「热键设置」→「接管设备热键」或「释放设备热键」会弹出采键窗口：

- 按提示**按下想要的新组合键**，窗口实时显示（如 `Alt + Shift + Z`）；主键按下即自动提交并关闭窗口，按 `Esc` 或点「取消」放弃。
- 修饰键支持 `Ctrl` / `Alt` / `Shift`；主键支持字母、数字、F1–F12、方向键、空格与常见标点。纯修饰键、单个 `Esc` 不会误提交。
- **冲突检测**：若新组合与本程序另一项热键相同，会提示冲突并**不予保存**；若被其他程序的全局热键（`RegisterHotKey`）占用，系统会在采键前拦截该组合，表现为**按键无法输入到弹窗**，同样不会保存——原配置、`config.toml` 与菜单文案都不变。
  - 检测范围仅限走 Windows `RegisterHotKey` 的全局热键与系统保留组合；其他软件的低级（LL）钩子、Raw Input、输入法热键无法探测（如某些输入法占用 `Alt+Shift+字母`），遇到按键无反应或触发输入法功能时，请换一个组合（见 §8）。
- 保存成功后**立即生效**（无需重启），并原子写回 `config.toml` 的 `[hotkeys]` 段；托盘菜单文案与 tooltip 同步更新。
- 默认热键：`Alt+Shift+Z` 接管 / `Alt+Shift+Q` 释放（本次由旧 `Ctrl+Alt+Shift+K/Q` 变更）。若系统输入法占用 `Alt+Shift` 导致默认键失效，可在设置中改用其他组合。

---

## 4. 命令行

```
zkey.exe [选项] [秒数]
```

| 开关 | 说明 |
| --- | --- |
| `--secs N` / 裸 `N` | N 秒后走优雅退出路径（冒烟/自动化用）；不带则托盘常驻 |
| `--no-suppress` | 强制不屏蔽 PC 本机输入（交互式验收用；PC 与手机会同时响应，属预期） |
| `--config <path>` | 指定配置文件路径，覆盖默认 `%APPDATA%\ZKey\config.toml` |
| `--log-level <level>` | `error\|warn\|info\|debug\|trace`（默认 `info`）；覆盖 `[app] log_level`，见 §7 |
| `--log-file <path>` | 同时写日志文件（全量至 trace，10 MiB 轮转保留 3 份）；覆盖 `[app] log_file`，见 §7 |
| `--version` / `-V` | 输出版本号与构建日期后退出（**不碰配置、串口、托盘**）；双击无终端时看不到，请在 cmd / PowerShell 中运行 |
| `--help` / `-h` | 输出完整帮助后退出；同上，需在终端中运行 |

示例：

```bash
zkey.exe --version
zkey.exe --secs 15 --config C:\Temp\my.toml --no-suppress
zkey.exe --log-level debug --log-file C:\Temp\zkey.log   # 排障：控制台详细 + 文件全量
```

---

## 5. 配置文件

- 默认位置：`%APPDATA%\ZKey\config.toml`（例：`C:\Users\<你>\AppData\Roaming\...`）。
- **首次启动自动生成模板**；完整字段与注释见 `zkey-config.example.toml`。
- 优先级：命令行 > 配置文件 > 代码默认。
- 容错：TOML 语法/类型错 → 回退默认值 + `[WARN][CFG]`，**绝不覆盖坏文件**；
  越界值 → 钳位 + `[WARN][CFG]`（例如 `wheel_divisor=0` 钳回 120，否则会除零 panic；
  `heartbeat_timeout_ms <= interval` 时两个值一起回退 2000/4000；鼠标速度非 5 档则钳到最近档）。
- `[hotkeys]` 段**已接线**（见 §3.1）：`capture` / `release` 为 `Alt+Shift+Z` 形式，非法串或两项相同 → 该项回退默认 + WARN（不整体回退）。托盘改键会写回此段。
- 未知顶层段 → WARN 后忽略（让拼写错误可见）。
- `enable_consumer=true` 会被强制回退 `false` + WARN（固件未实现媒体键）。
- 程序内改速度档、热键或开机自启会**全量规范化重写**文件（临时文件 + `flush/sync_all` + 原子改名）；
  用户手写注释不会逐字保留，但会换成程序自带的标准注释。写失败只 WARN，不中断。
- 配置只在主线程读取；钩子线程仅读原子量（捕获态 / 速度 / 两组热键 spec），不触碰配置对象、不加锁。
- `[app] log_level`（默认 `info`）与 `[app] log_file`（默认空 = 仅控制台）见 §7；
  非法级别回退 `info` 并打印 WARN。

---

## 6. 开机自启

托盘「开机自启」勾选写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的
`ZKey` 值（**只写当前用户，不需要管理员**）。注册表是唯一事实来源：
启动时读实际值同步菜单勾选与配置；写注册表失败则三者都不变。
用任务管理器禁用启动项后，下次启动菜单会自动取消勾选。

---

## 7. 日志与观测（8.4 分级）

> **8.11 GUI 子系统下的日志位置**：双击启动没有控制台窗口，stdout 不可用。此时若
> `[app] log_file` / `--log-file` 都没指定，程序会**自动**启用
> `%APPDATA%\ZKey\zkey.log`（同样 10 MiB×3 轮转、文件全量到 trace），
> 并在日志里留一条 WARN 说明；不会静默丢日志。想自定义位置就在 config.toml 里填
> `log_file` 或加 `--log-file`。从 cmd / PowerShell / 带 `> log 2>&1` 重定向启动时
> stdout 有效，行为与旧版一致（控制台 + 可选文件），不会额外弹窗口。

- 每行格式：`[HH:MM:SS.mmm][LEVEL] 消息`（UTC 时间戳）。**所有输出经同一把锁、单次写整行**，
  跨线程不会行交错；钩子线程的高频诊断用原子位早退，默认级别下零格式化、零 IO。
- 级别：`error` < `warn` < `info`(默认) < `debug` < `trace`。
  控制台按 `--log-level` / `[app] log_level` 过滤（默认 `info`）；**`--log-level error`
  只保留致命错误，连启动/退出摘要都会被过滤**，排障请用 `debug` / `trace`。
- 分级映射：

| 级别 | 内容 |
| --- | --- |
| ERROR | 钩子/Raw Input 安装失败、串口真丢失（`rx LOST` / `ping LOST`）、钩子回调 panic 兜底 |
| WARN | NACK、未知帧、`c=true e=false` 加密降级、配置/日志回退、热键降级、心跳误报忽略（60s 节流）、开机自启设置失败 |
| INFO | 启动横幅、`[CFG]` 配置、`[EVENT]` 状态迁移、`[EFFECT]` 每个 Effect、`opened COM3`、托盘/钩子/热键就绪、`[STAT]`、退出摘要 |
| DEBUG | 重复 PONG 的 `Link(BleLink ...)`、`Frames(n)`、`beat start/stop`、Raw Input 注册水印 |
| TRACE | `[MOUSE] RAW dx/dy`（20ms 节流）、构建水印、trace 启用确认 |

⚠️ **BLE 状态发生变化的那一帧 Link 提到 INFO**（默认可见 `Link(BleLink c=true e=true)`）；
后续重复 PONG 才降 DEBUG，避免每 0.83s 刷屏。
- `[STAT t+Ns]` 每 60 秒一行，**格式固定不带级别前缀**（便于 `grep -E '^\[STAT'`）：
  `frames / lost / dropped / dropped_events / rss / cpu`。用它在长稳中读内存/CPU 曲线，
  不需要任务管理器。
- `--log-file <path>` / `[app] log_file`：同时写文件，**文件始终记录到 trace（全量排障）**，
  单文件上限 10 MiB，轮转保留 `.1`~`.3` 共 3 份；父目录不存在会自动创建，
  打开失败只降级为「仅控制台」并打印 WARN，绝不中断启动。
  示例：`zkey.exe --log-file C:\Temp\zkey.log`。
- ⚠️ **PowerShell 的 `*>` / `Tee-Object` 生成 UTF-16LE 日志**，直接 `grep` 匹配不到 ASCII，
  需先转码：`iconv -f UTF-16LE -t UTF-8 x.log > x.utf8.log`。Git Bash 的 `> log 2>&1` 是 UTF-8，可直接 grep。

---

## 8. 已知限制

| 限制 | 说明 |
| --- | --- |
| `Ctrl+Alt+Del` / 安全桌面 | Windows 保留组合键，任何用户态程序都拦截不到 |
| Win 键 | 默认 `forward_gui=false` 不转发；可在配置开启，但不保证手机侧行为 |
| 软件模拟/注入输入 | LL 钩子忽略 `LLKHF_INJECTED` / `LLMHF_INJECTED`，自动化脚本发的按键不会被转发；**验收必须物理按键** |
| BLE 未连接 / 未加密时发帧 | 帧被门控丢弃，属预期（防止手机端卡键）；看 PONG `status=0x03` 判就绪 |
| X1/X2 鼠标侧键 | 固件 Report Map 的鼠标 buttons 只有 3 位，侧键不转发 |
| 媒体键 / Consumer Control | 固件未实现（`MAX_REPORTS=3` 已被键盘/LED/鼠标占满），配置强制 `false` |
| 极快甩鼠标 | 单次位移仍受 `MAX_MOVE=1016` 钳制 |
| 串口「开→发→关」 | 会让 ESP32-C3 复位并断 BLE；COM 句柄必须单进程长持 |
| 自签名 | 仍可能触发 SmartScreen 首次「未知发布者」警告（自签名固有，需 OV/EV 证书消除）；签名本身有效，组织/Defender 策略可按签名放行 |

---

## 9. 排错速查

| 现象 | 判据 | 处理 |
| --- | --- | --- |
| 手机连上就掉 / 打字无输出 | PONG 长期 `c=true e=false` | 手机「取消配对 → 重新配对」（见 §2.4） |
| 日志没有 `opened COM3` | 另一个进程占用串口 | 关闭 `idf.py monitor`、串口工具后再启动；确认设备管理器 VID/PID |
| 托盘图标不见 | 折叠区 | 点任务栏「^」；服务/锁屏会话无法创建图标 |
| 鼠标只能小范围动 / 反向弹回 | 启动日志出现 `[ERROR] … Raw Input 未注册` | 确认交互式桌面会话；本版用 `WM_INPUT` 设备相对量，不用光标位置 |
| 接管后手机无输出 | 看 `[EFFECT]` 是否有 `DisableHooks` / `ResetTranslator` / `SendReleaseAll` | 若无，说明捕获态被腰斩；用 `Q` 释放后重新 `K`；检查是否误判心跳超时 |
| 退出后终端能打字 | 钩子已卸载 | 预期行为 |
| 「空格不显示」 | 手机中文输入法 | 切英文键盘或观察 `0x2C` 帧 |
| `--no-suppress` 下 PC 与手机同时动 | 开关语义 | 预期：先 `false` 验转发，再用默认屏蔽模式 |
| 日志 grep 不到关键字 | UTF-16LE | 见 §7 的 `iconv` 转码 |

---

## 10. 校验与构建（开发者）

```powershell
Get-FileHash .\zkey.exe -Algorithm SHA256   # 与 zkey-SHA256SUMS.txt 比对
```

- 源码构建：`cd pc-app && cargo build --release -p pc-remote`。
- `.cargo/config.toml` 固化 `-C target-feature=+crt-static`：**改它会换最终 exe，
  任何重编译都必须重做 8.7 代码签名**。
- `pc-remote/build.rs` 用 UTC 天数注入构建日期；设 `SOURCE_DATE_EPOCH` 可做可复现构建。
- 阶段进度、真机验收记录与红线见仓库 `docs/phase8.md`、`pc-app/run84_result.md`（日志分级）、
  `pc-app/run86_result.md`（交付包）。
