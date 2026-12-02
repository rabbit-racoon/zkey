# ZKey α 0.2 开发计划（设备 Web 服务 + Win/Linux 双平台 + 可定制主题）

> 日期：2026-11-23
> 状态：待执行
> 目标板：ESP32-C3 Super Mini（ESP32-C3FH4，封装内 4 MB Flash，约 400 KB SRAM，原生 USB Serial/JTAG）
> 基线：`docs/phase8.md` / `docs/boot-maintenance-mode.md` / `docs/customer-guide-rom-maintenance.md`
> 本文是执行计划。每个单元均包含“测试方案”和“完成判据”，未通过不得进入下一单元。

---

## 0. 目标与边界

### 0.1 本次要做

1. 在 ESP32-C3 上实现**维护态 Web 服务**：SoftAP + HTTP + FATFS/wear-levelling，用户连 Wi-Fi 后浏览器下载发行包。
2. 固件与 Web 服务共用同一分区方案，发行包只放 **Windows + Linux** 两个 PC 包。
3. `assets` 分区支持 **A/B 双槽**，可上传新包并原子切换；校验失败保留旧槽。
4. PC 端改为**一套浏览器 UI 资源**跨平台复用，支持用户自定义页面主题；Windows 与 Linux 共用同一套 `ui/` 和 `docs/`。
5. 保留现有 BLE HID 键盘鼠标主功能，不降低 8.x 的稳定性基线。

### 0.2 本次明确不做

- macOS 版（后续版本再评估）。
- HTTPS / mbedTLS（体积代价过大，本地 HTTP + 签名校验足够）。
- 外部 SPI Flash 或换 S3 大容量芯片（本版先用片内 4 MB）。
- 设备端执行脚本、Lua/Rhai 等动态能力（`docs/script-macros-feasibility.md` 已否决）。
- 二维码直接装 exe / esptool；二维码只印 Wi-Fi 凭据或 HTTPS 短链。

### 0.3 容量依据

| 项目 | 数值 |
| --- | --- |
| 当前固件镜像 | 523,312 B（0.50 MiB） |
| Web 服务增量估算 | +200–350 KiB Flash，+80–150 KiB RAM |
| 加 Web 服务后固件估算 | 0.70–0.85 MiB |
| Win 包（实测） | 644,987 B（630 KiB） |
| Linux 包（未开发，估算） | 450–600 KiB |
| 双包单份 + manifest + 主题 + WL 开销 | 约 1.10–1.25 MiB |
| 双包 A/B 双份 | 约 2.16–2.45 MiB |
| 推荐 assets 分区 | 2,818,048 B（2,752 KiB = 2.69 MiB） |

结论：片内 4 MB 足够；推荐 `app 1280K / assets 2752K`。

---

## 1. 总体架构

### 1.1 Flash 布局

```text
ESP32-C3 Super Mini 4 MB
  0x00000  bootloader.bin          32 KiB 区域（文件约 21,232 B）
  0x08000  partition-table.bin      4 KiB 区域（文件约  3,072 B）
  0x09000  nvs                     24 KiB   BLE bonding / Wi-Fi 配置
  0x0D000  (未分配空隙)             8 KiB
  0x0F000  phy_init                 4 KiB
  0x10000  factory app           1,310,720 B（1280K）
           └─ hid_keyboard.bin  约 0.70–0.85 MiB
  0x150000 assets               2,818,048 B（2752K）
           └─ FATFS + wear-levelling
```

分区表文件 `firmware/hid_keyboard/partitions.csv`：

```csv
nvs,      data, nvs,     0x9000,   24K,
phy_init, data, phy,     0xf000,    4K,
factory,  app,  factory, 0x10000, 1280K,
assets,   data, 0x40,    0x150000, 2752K,
```

红线：

- `nvs` 与 `phy_init` 两行**必须原样保留**；`factory` 起始偏移必须是 `0x10000`。
- `sdkconfig` 必须改 `CONFIG_ESPTOOLPY_FLASHSIZE_4MB=y` 并删掉旧 `sdkconfig` 重构建，否则镜像头仍是 2MB，`0x150000` 分区会被判越界。
- 烧录仍用 `--no-stub --flash-size 4MB`，三段变四段。
- 重烧后手机须取消配对重配对。

### 1.2 assets 逻辑目录

```text
/assets/
  active_slot.txt            "a" 或 "b"
  theme/
    default.css              内置默认主题
    user.css                 用户自定义主题（可上传/删除）
  slot_a/
    manifest.json            版本、文件清单、大小、sha256
    packages/
      zkey-alpha-win.zip
      zkey-alpha-linux.zip
    docs/                    可选：平台说明、第三方声明
  slot_b/
    ...（与 slot_a 同结构）
```

`manifest.json` 示例字段：

```json
{
  "schema": 1,
  "version": "0.2.0-alpha",
  "built": "2026-11-23",
  "files": [
    { "name": "zkey-alpha-win.zip", "size": 644987, "sha256": "..." },
    { "name": "zkey-alpha-linux.zip", "size": 550000, "sha256": "..." }
  ]
}
```

### 1.3 用户连接流程

1. 设备插 USB，PC 上 `zkey.exe` 常驻。
2. 用户点托盘「取发行包」或运行时长按 BOOT(GPIO9) 2 秒进入维护态。
3. 设备停 BLE HID/按键捕获，启 SoftAP `ZKey-<MAC4>` / 密码 `ZKey-2026`（印在卡片，可做 Wi-Fi 二维码）。
4. PC/手机连该 Wi-Fi，浏览器打开 `http://192.168.4.1/`。
5. 页面列出当前槽两个包、版本、大小、SHA256，点击下载。
6. 页面提供「上传新包」「切换主题」「退出维护模式」。
7. 退出后关 AP、恢复 BLE HID，手机重连 `ZKey`。

### 1.4 PC 包结构（复用资源）

```text
zkey-alpha-win.zip
  zkey.exe
  zkey-platform-note-win.md
  zkey-SHA256SUMS.txt

zkey-alpha-linux.zip
  zkey（或 zkey-x86_64）
  zkey-platform-note-linux.md
  zkey-SHA256SUMS.txt

zkey-common-0.2.zip        （三平台共用，只出一份）
  ui/index.html
  ui/app.js
  ui/theme/default.css
  docs/zkey-README.md
  docs/zkey-THIRD_PARTY_NOTICES.md
  docs/zkey-config.example.toml
```

说明：

- `ui/` 与 `docs/` 只出一份，不再塞进每个平台 zip；设备端 `assets` 也引用同一套资源。
- 主题 = CSS 变量 + 可选 JSON 配置；不内嵌字体，使用系统字体栈。
- Linux 若走静态 musl，单文件可直接使用；若走 glibc，需在平台说明里写清依赖。

### 1.5 线程与状态约束（沿用阶段 7/8 红线）

- `Machine` 只在主线程持有；钩子线程用 `Arc<AtomicBool>` 回查 capturing，不在回调里 lock Mutex。
- 上行二进制帧仍 `0xAA|CMD|LEN|PAYLOAD|CHK`，`CHK = XOR`，必须 `fsync(STDOUT_FILENO)`。
- `cdc_rx_init()` 仍设 `usb_serial_jtag_vfs_set_rx_line_endings(ESP_LINE_ENDINGS_LF)`。
- 新增命令 `CMD_ENTER_MAINT = 0x09`、`CMD_EXIT_MAINT = 0x0A`、`CMD_MAINT_STATUS = 0x0B`，必须同步更新：
  - `pc-app/serial-protocol` crate 文档与 `dump_frames`
  - `docs/phase3.md` 附 1
  - 固件 `cdc_rx.h`
- 维护态期间 `HeartbeatTimeout` 处理仍遵循阶段 7 修复：串口句柄存活时忽略。

---

## 2. 执行单元

依赖关系：U0 → U1 → U2 → U3 → U4 → U6 → U7；U5 可与 U2/U3 并行开发，但必须在 U6 前完成。

### U0 基线与完整性检查

**目标**：确认硬件、工具链、当前基线可复现，避免后续误判。

**改动范围**：无（只读）。

**步骤**：

1. 插板，确认 COM 口为 `VID_303A:1001`。
2. 跑 `flash_id` 确认 4 MB。
3. 解析当前 `partition-table.bin`。
4. 记录当前 `idf.py size` 与 `sha256sum`。

**测试方案**：

| 编号 | 操作 / 命令 | 预期结果 |
| --- | --- | --- |
| U0-T1 | `python -m esptool --chip esp32c3 -p COM3 flash_id` | 输出 `Detected flash size: 4MB`；若不是，停止项目 |
| U0-T2 | `python -m esptool --chip esp32c3 -p COM3 --no-stub --flash-size 4MB read-flash 0x8000 0x1000 pt.bin` 后 `gen_esp32part.py pt.bin` | 得到 `nvs 24K@0x9000 / phy_init 4K@0xf000 / factory 1M@0x10000` |
| U0-T3 | `firmware/idf-env-hid.bat size` | DRAM used 90,001 B / 321,296 B；bin 523,312 B |
| U0-T4 | `sha256sum -c firmware/dist/SHA256SUMS.txt` | 全部 OK |
| U0-T5 | `cd pc-app && cargo test --workspace` | 419 passed（阶段 8 基线） |

**完成判据**：五项全 OK；把实际 flash_id 输出贴入本节记录。

---

### U1 构建配置与分区表

**目标**：把编译期 flash size 改为 4MB，并落地 1280K/2752K 分区。

**改动文件**：

- `firmware/hid_keyboard/sdkconfig.defaults`
- `firmware/hid_keyboard/sdkconfig`（删除后重建）
- `firmware/hid_keyboard/partitions.csv`（新增）
- `firmware/hid_keyboard/main/CMakeLists.txt`（若需显式 `REQUIRES`）
- `firmware/dist/flash.bat`、`firmware/zkey-esp32-c3-alpha/flash.bat`

**步骤**：

1. `CONFIG_ESPTOOLPY_FLASHSIZE_4MB=y`，去掉 2MB。
2. `CONFIG_PARTITION_TABLE_CUSTOM=y`，`CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions.csv"`。
3. 写入 §1.1 的 CSV。
4. 删 `sdkconfig`，后台跑 `firmware/idf-env-hid.bat build`（必须后台，前台 120s 会被 SIGTERM）。
5. `flash.bat` 增第 4 段 `0x150000 assets.bin`；保留 `--no-stub`。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U1-T1 | 构建后 `python -m esptool image-info build/hid_keyboard.bin` | `Flash size: 4MB` |
| U1-T2 | `gen_esp32part.py build/partition_table/partition-table.bin` | 4 行，`nvs`/`phy_init` 未变，`factory` 1280K@0x10000，`assets` 2752K@0x150000 |
| U1-T3 | `idf.py size` | Flash 代码+数据不超过 1280K；DRAM 静态占用不超过 321,296 B |
| U1-T4 | `flash.bat --check` | 提示 4 个镜像齐全、端口识别正确、未访问硬件 |
| U1-T5 | 真机烧录并回读分区表 | 4 段 `Hash of data verified`；回读 CSV 与生成 CSV 一致 |
| U1-T6 | 烧录后 BLE HID 冒烟 | 手机取消配对→重配对 `ZKey`，K/Q 接管各 3 次正常 |

**完成判据**：U1-T1~T5 全 OK；T6 无回归；记录新 bin 大小与 sha256。

---

### U2 assets 打包与 A/B 清单

**目标**：生成可烧录/可上传的 `assets.bin`，支持槽切换与校验。

**改动文件**：

- 新增 `firmware/tools/build_assets.py`
- 新增 `firmware/assets_root/`（或构建时临时目录）
- `firmware/dist/SHA256SUMS.txt`
- `docs/zkey-alpha-0.2-assets.md`（可选，记录格式）

**步骤**：

1. 生成器输入：`slot_a/`、`slot_b/`、`theme/`、`active_slot.txt` 目录。
2. 计算每个包 sha256 写入各自 `manifest.json`。
3. 用 FATFS + WL 镜像工具生成 2,818,048 B 的 `assets.bin`；不足部分填 `0xFF`。
4. 若暂时没有 Linux 包，先用占位文件保证格式可测（占位必须明确命名 `PLACEHOLDER`，不得冒充发布包）。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U2-T1 | `build_assets.py --dry-run` | 输出槽列表、包大小、sha256、总占用；不写文件 |
| U2-T2 | `stat assets.bin` | 大小正好 2,818,048 B |
| U2-T3 | `python -c` 挂载/解析 FATFS 镜像（或用 `fsck.fat`） | 目录结构正确，无坏簇 |
| U2-T4 | 对每个包 `sha256sum -c` | 全部 OK |
| U2-T5 | 故意篡改清单里的一个 sha256 | 生成器报错退出，不产出镜像 |
| U2-T6 | A/B 容量检查 | 双槽包总大小 + 64 KiB 开销 < 2,818,048 B；Linux 包上限约 722 KiB |

**完成判据**：T1~T6 全 OK；`assets.bin` 纳入 `SHA256SUMS.txt`。

---

### U3 固件 Web 服务与维护态

**目标**：在 ESP-IDF 应用中实现 SoftAP、HTTP 服务、静态文件服务、上传、主题、A/B 切换、维护态进出。

**改动文件**：

- `firmware/hid_keyboard/main/web_maint.c` / `.h`（新增）
- `firmware/hid_keyboard/main/cdc_rx.c/.h`（新增 3 个 CMD）
- `firmware/hid_keyboard/main/hid_keyboard_main.c`（维护态调度）
- `firmware/hid_keyboard/main/ble_hid_gap.c`（停/启广播）
- `firmware/hid_keyboard/sdkconfig`（启用 `esp_http_server`、FATFS、WL、LwIP、SoftAP）

**步骤**：

1. 注册新 CMD，遵循 §1.5 的单一事实来源规则。
2. 维护态进入：停按键捕获、停 BLE 广播/断连、初始化 `esp_netif` SoftAP、启动 HTTP server。
3. 路由：
   - `GET /` → `ui/index.html`
   - `GET /ui/*` → 静态资源
   - `GET /api/manifest` → 当前槽 manifest
   - `GET /download/<name>` → 包文件，`Content-Disposition: attachment`
   - `POST /api/upload` → 写非活动槽，校验后切换 `active_slot.txt`
   - `POST /api/theme` → 写 `theme/user.css`
   - `GET /api/status` → 当前槽、SSID、连接数、剩余空间
   - `POST /api/exit` → 退出维护态
4. 主题：页面先加载 `default.css`，若存在 `user.css` 则覆盖。
5. A/B 原子切换：写临时文件 → 校验 sha256 → 写 `active_slot.txt.tmp` → rename。
6. 退出：停 HTTP、关 SoftAP、恢复 BLE HID。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U3-T1 | 串口发 `CMD_ENTER_MAINT`，回 `PONG/STATUS` | 返回 connected/encrypted 位与 `maint=1` |
| U3-T2 | 手机/PC 扫 Wi-Fi | 出现 `ZKey-xxxx`，WPA2 可连，IP `192.168.4.1` |
| U3-T3 | 浏览器访问 `http://192.168.4.1/` | 页面渲染，主题为默认色 |
| U3-T4 | 下载两个包 | 文件名正确，大小/哈希与 `manifest.json` 一致 |
| U3-T5 | `GET /api/status` | 显示当前槽、剩余空间合理 |
| U3-T6 | 上传合法新包到非活动槽并切换 | 刷新后 manifest 变新版本，旧槽保留 |
| U3-T7 | 上传损坏包（故意改 1 字节） | 返回校验失败，`active_slot.txt` 不变，仍能下载旧包 |
| U3-T8 | 上传 `user.css` 设 `body{background:#123456}` 后刷新 | 页面背景变色；断电重启后仍生效 |
| U3-T9 | 删除 `user.css`（提供恢复默认按钮） | 恢复默认主题 |
| U3-T10 | `POST /api/exit` | AP 消失，手机重连 BLE 后按键正常 |
| U3-T11 | 维护态 30 分钟长稳 | 无 panic、无 HTTP 任务栈溢出、`idf.py size` DRAM 不增长、下载仍正常 |
| U3-T12 | 与 BLE 同时开启（负面测试） | 记录 HID 延迟；若明显抖动，确认维护态必须停 BLE 的设计成立 |

**完成判据**：T1~T10 全 OK；T11 无异常；T12 结论写入文档。任意上传失败不得破坏当前槽。

---

### U4 PC 端维护触发与串口命令

**目标**：Windows/Linux 的 `zkey.exe` 都能一键进入维护态并显示连接信息。

**改动文件**：

- `pc-app/serial-protocol/src/lib.rs`（新 CMD 常量与帧构造）
- `pc-app/serial-com`（发帧辅助）
- `pc-app/pc-remote/src/main.rs`（托盘菜单、状态机 Effect）
- `pc-app/tray`（菜单项「取发行包 / 维护模式」）

**步骤**：

1. 托盘新增「取发行包」，发 `CMD_ENTER_MAINT`。
2. 收到状态帧后解析 SSID/密码/IP，托盘气泡显示；可选自动打开浏览器。
3. 维护态期间暂停抓键/热键注入，但保持串口链路。
4. 提供命令行 `zkey --maint` / `zkey --maint-exit` 供脚本使用。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U4-T1 | `cargo test -p serial-protocol` | 新增 CMD 的构造/解析单测全过 |
| U4-T2 | `cargo test --workspace` | 无回归，原 419 passed 基线不下降 |
| U4-T3 | 真机点托盘「取发行包」 | 设备进维护态，气泡显示 `ZKey-xxxx / ZKey-2026 / 192.168.4.1` |
| U4-T4 | `zkey --maint-exit` | 设备退出维护态，AP 消失 |
| U4-T5 | 维护中点 Q / 打字 | 手机无输入，PC 本地输入也不被吞（钩子已卸） |
| U4-T6 | 串口被 monitor 占用时触发 | 明确报错，不崩溃 |

**完成判据**：T1~T5 全 OK；T6 有明确错误提示。

---

### U5 PC 端跨平台架构与浏览器 UI/主题

**目标**：Win/Linux 共用一套 UI 资源；本地浏览器作为界面，主题可编辑。

**改动文件**：

- 新增 `pc-app/ui/`（index.html / app.js / theme/default.css）
- `pc-app/pc-remote/src/local_server.rs`（127.0.0.1 随机端口静态服务 + API）
- `pc-app/pc-remote/src/config.rs`（主题路径配置）
- 各平台 crate：Windows 用 `windows` crate；Linux 用 X11/Wayland + `serialport` 设备路径 + `tray-icon`
- `.cargo/config.toml`（保留 Win 静态 CRT；新增 Linux target 配置）

**步骤**：

1. 把托盘采键弹窗改为本地 Web 页面采键；保留 `RegisterHotKey` / X11 grab 冲突探测语义。
2. `zkey.exe` 启动后默认托盘常驻；点「设置」打开 `http://127.0.0.1:<port>/`。
3. UI 资源同时被设备 Web 服务复用：两套服务读同一份 `ui/` 内容（构建时拷贝进 assets）。
4. 主题：`ui/theme/default.css` 内置，`%APPDATA%/ZKey/theme/user.css`（Linux `~/.config/zkey/theme/user.css`）覆盖。
5. Linux 平台：串口 `/dev/ttyACM*`，权限用 udev rule；输入捕获 X11 XRecord / Wayland portal 按会话选择。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U5-T1 | `cargo test --workspace` | 全过；纯逻辑 crate 无平台 API 依赖 |
| U5-T2 | `cargo clippy --workspace --all-targets` | 零代码级 warning |
| U5-T3 | Windows 双击 `zkey.exe` | 不弹终端，托盘出现；浏览器打开设置页 |
| U5-T4 | 设置页采 Z/Q 默认热键 | 主键按下即 Ready 自动提交（阶段 8 行为保持） |
| U5-T5 | 用占用脚本占住某组合键后采键 | 若 IO 层可采但注册失败，给 Occupied 提示；系统级吞键无提示是已知限制，写入 README |
| U5-T6 | 改 `user.css` 后刷新设置页 | 主题变化；重启程序仍生效 |
| U5-T7 | Linux 真机插板运行 `zkey` | 识别 `/dev/ttyACM0`，K/Q 接管正常，浏览器设置页可用 |
| U5-T8 | Linux 无 udev 权限 | 明确提示 `permission denied`，不崩溃 |
| U5-T9 | Win/Linux 两个 zip 解包后对比 `ui/` 与 `docs/` | 逐字节一致（共用资源） |
| U5-T10 | 两个 zip 总体积 | Win ≤ 700 KiB、Linux ≤ 600 KiB；若超出，回到 §0.3 预算复核 |

**完成判据**：T1~T9 全 OK；T10 在预算内；主题文件不内嵌字体。

---

### U6 交付包与烧录脚本

**目标**：产出 α 0.2 交付物，更新签名与哈希。

**改动文件**：

- `firmware/dist/` 与 `firmware/zkey-esp32-c3-alpha/`：bootloader、partition-table、hid_keyboard、assets.bin、flash.bat、README、SHA256SUMS
- `pc-app/dist/`：win/linux 两个 zip + `zkey-common-0.2.zip`
- `docs/zkey-alpha-0.2-release-notes.md`（新增）

**步骤**：

1. 统一版本横幅 `ZKey 0.2.0-alpha (build ...)`。
2. Windows exe 重新签名：`mt.exe` 嵌清单 → `signtool sign /fd SHA256 /tr <RFC3161> /td SHA256`；**signtool 必须走 Windows 原生 shell**（Git Bash 会改写 `/fd`）。
3. 重算所有 sha256；`SHA256SUMS.txt` 覆盖 4 个烧录镜像 + 3 个 zip。
4. `flash.bat` 输出改为四段，并在提示中写「重烧后手机取消配对重配对」。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U6-T1 | `sha256sum -c SHA256SUMS.txt` | 全部 OK |
| U6-T2 | `signtool verify /pa /v zkey.exe` | Authenticode 有效，时间戳有效 |
| U6-T3 | 目标机导入 `zkey-dev-sign.cer` 后双击 | SmartScreen/签名全绿，无终端窗口 |
| U6-T4 | `flash.bat --check` | 4 镜像齐全，端口正确 |
| U6-T5 | 干净目录解压后烧录 | 四段 `Hash of data verified`，hard reset |
| U6-T6 | 解包三个 zip 后对比 `ui/` 与 `docs/` | 共用资源一致；无重复 README |

**完成判据**：T1~T6 全 OK；产物清单写入 release notes。

---

### U7 全量回归与验收

**目标**：确认主功能、维护态、双平台、长稳均达标。

**测试方案**：

| 编号 | 操作 | 预期结果 |
| --- | --- | --- |
| U7-T1 | `cargo test --workspace` | 419+ passed，无失败 |
| U7-T2 | `cargo clippy --workspace --all-targets` | 零代码级 warning |
| U7-T3 | `firmware/idf-env-hid.bat build` | exit 0，bin < 1280K |
| U7-T4 | 30 分钟正常 HID 长稳 | 零 panic、零 HeartbeatTimeout、lost_writes=0 dropped=0（阶段 7 基线） |
| U7-T5 | 30 分钟维护态长稳 | HTTP 可下载、无内存增长、AP 不掉 |
| U7-T6 | 10 次进出维护态循环 | 每次都成功，BLE 最终可重连 |
| U7-T7 | A/B 切换 5 次 | 每次校验通过，失败注入时保持旧槽 |
| U7-T8 | 主题上传/恢复默认 5 次 | 持久化正确，无文件系统损坏 |
| U7-T9 | 物理 7 键 NACK 注入（历史缺口 #6） | 真机触发 KBD_FULL，PC 端显示明确提示 |
| U7-T10 | 交付包完整性 | U6-T1~T6 复测全 OK |

**完成判据**：T1~T10 全 OK；未通过项不得发布 α 0.2。

---

### U8 可选增强（本版不强制）

| 项 | 内容 | 触发条件 |
| --- | --- | --- |
| U8-1 | Wi-Fi STA 模式：`zkey --wifi-setup <SSID> <PASS>`，设备连路由器，`zkey.local` 访问 | 用户反馈不想切 Wi-Fi |
| U8-2 | Wi-Fi 二维码贴纸：`WIFI:T:WPA;S:...;P:...;;` | 量产包装阶段 |
| U8-3 | 主题模板市场：`/theme/presets/` 多套 CSS | 有用户需求 |
| U8-4 | 外部 16 MB SPI Flash | 未来加 macOS 或 A/B 不够时 |

---

## 3. 风险与回退

| 风险 | 影响 | 缓解 / 回退 |
| --- | --- | --- |
| app 超过 1280K | 无法烧录 | 关掉非必要 ESP-IDF 组件；仍超则降到 HTTP-only 最小配置，或改 1M/2944K 分区 |
| Wi-Fi 与 BLE 共存干扰 HID | 手感变差 | 维护态停 BLE；实测 T12 记录延迟 |
| Linux 输入捕获在 Wayland 受限 | 无法抓键 | 明确只承诺 X11；Wayland 走 portal 或列为后续 |
| FATFS/WL 反复写损耗 Flash | 文件系统损坏 | 主题/清单写入限频；A/B 只整槽切换；提供恢复默认 |
| 分区表改错抹掉 bonding | 手机需重配 | 严格保留 nvs/phy 行；烧录前 `gen_esp32part.py` 校验 |
| 上传中断导致槽半写 | 启动读到坏 manifest | 写临时文件 + rename；校验失败保留旧槽 |
| 新 CMD 未同步文档 | 协议漂移 | U3/U4 完成判据强制同步 crate / phase3 / cdc_rx.h |

---

## 4. 完成定义（DoD）

α 0.2 可发布当且仅当：

1. U0~U7 全部完成判据满足。
2. `docs/zkey-alpha-0.2-release-notes.md` 记录最终二进制大小、包大小、sha256、签名指纹。
3. 设备上电默认仍是 BLE HID 键盘鼠标，维护态需显式触发。
4. 用户不装任何 PC 工具即可完成「连 Wi-Fi → 浏览器下载」。
5. Windows 与 Linux 共用 `ui/` 和 `docs/`，逐字节一致。
6. 主题自定义可持久化、可恢复默认。
