# ESP32-C3「按住 BOOT 进入维护模式」方案（评估稿，未实施）

> 日期：2026-11-09
> 背景：讨论能否把两个 α 交付包（`firmware/zkey-esp32-c3-alpha.zip` 304,237 B、`pc-app/pc-bt-remote-alpha.zip` 577,643 B，合计 881,880 B ≈ 861 KiB）烧进 ESP32-C3 的 SPI Flash，让 PC 能读取并下载基础固件。
> 本文只做方案评估，**未修改固件、分区表、sdkconfig 或任何发布包**。

---

## 0. 结论摘要

1. **可行**，但存放介质是外部 SPI Flash（4 MB），不是 RAM。C3 用户 SRAM 约 320 KB 且断电即失，装不下 861 KiB。
2. **TinyUSB / MSC（模拟 U 盘）在 ESP32-C3 上硬件不可能**：C3 没有 USB OTG 控制器，只有功能固定的 USB-Serial-JTAG。此前讨论中把 ESP32-**S3** 的「一个 PHY、两个控制器可切换」特性套用到 C3 上，属于误判，见 §1。
3. **但「按住 BOOT」恰好是 C3 的原生维护模式**：GPIO9 拉低复位 → ROM 的 Joint Download Boot，USB-Serial-JTAG 仍枚举为 `VID_303A:1001` COM3，PC 用 `esptool read_flash` 即可读回 `assets` 分区。**零固件改动、USB 身份不变、固件跑飞也能读**。
4. 推荐路径：**ROM 级维护模式先落地**（分区表 + `assets.bin` + 两个 PC 脚本 + `flash.bat` 加一行）；应用级维护模式作为后续增强。
5. **客户侧前提**：板子不会变成 U 盘，且存在「第一个工具」的引导悖论——必须随货给一个单文件引导工具（`zkey-fetch.exe`）。客户视角流程见 §9 与 `docs/customer-guide-rom-maintenance.md`。

---

## 1. 硬件事实核查

### 1.1 各芯片 USB 能力

| 芯片 | USB OTG HS | USB OTG FS | USB-Serial-JTAG | 能否跑 TinyUSB / MSC |
| --- | --- | --- | --- | --- |
| **ESP32-C3（本项目）** | ✗ | ✗ | ✓ 固定功能 | **不能** |
| ESP32-C6 | ✗ | ✗ | ✓ | 不能 |
| ESP32-S2 | ✗ | ✓ | ✗ | 能 |
| ESP32-S3 | ✗ | ✓ | ✓（共用 1 个 PHY，可切换） | 能 |
| ESP32-P4 | ✓ | ✓ | ✓ | 能 |

### 1.2 官方原文（关键）

> USB 串行/JTAG 控制器是一个 USB 设备，其功能固定、完全由硬件实现。也就是说，即便重新配置，它也只能执行串口和 JTAG 调试功能。这不同于某些 ESP 芯片中的 USB OTG 控制器，后者经配置，可以执行多种 USB 设备功能。
> —— ESP-IDF《USB 串行/JTAG 控制器控制台》(ESP32-C3)

乐鑫 FAQ 亦明确：ESP32-C3 不支持 USB Host，仅支持 USB-Serial-JTAG，且「不能自定义描述符」；`esp_tinyusb` 的芯片选型仅列 S2 / S3 / P4。

### 1.3 前次讨论的更正清单

| 前次说法 | 实际情况 |
| --- | --- |
| 「GPIO18/19 的 PHY 可在 USB-Serial-JTAG 与 OTG 之间切换」 | 这是 **S3** 的特性。C3 的 PHY 固定连接唯一的 USB-Serial-JTAG 控制器，没有第二个控制器可切 |
| 「切到 MSC 会让 VID/PID 改变、COM3 消失、find_port.ps1 失效」 | C3 上没有 OTG 可切，USB 身份永远不会变；`VID_303A:1001` 在 ROM 与应用中一致 |
| 「C 方案工程量大但可行」 | C3 上是**硬件不可能**，不是成本问题 |
| 「需要 FAT 镜像 + tud_msc 回调 + 扇区对齐」 | 仅适用于 S2/S3/P4；本项目不需要 |

---

## 2. 两种「维护模式」

| | **ROM 级（推荐）** | **应用级（可选增强）** |
| --- | --- | --- |
| 触发 | 按住 BOOT + RESET | 运行时长按 BOOT ≥2 s，或 PC 发 `CMD_ENTER_MAINT` |
| 运行主体 | 芯片 ROM 串行引导 | 应用固件自身的维护态 |
| 固件改动 | **0** | 中（新命令、状态切换、bulk 协议） |
| PC 依赖 | Python + esptool | 无（可并入 `pc-remote.exe --fetch-assets`） |
| 固件崩溃时仍可读 | ✓ | ✗ |
| COM 口重枚举 | 1 次（复位） | 0 |
| BLE 影响 | 需要断开 | 可优雅降级（停广播、断连） |
| 用户体验 | 需手动按键 | 一键 |
| USB 身份 | 不变 | 不变 |

---

## 3. ROM 级维护模式详细规格

### 3.1 触发原理

依据 esptool《Boot Mode Selection》与 ESP32-C3 datasheet §4.1：

| GPIO2 | GPIO8 | GPIO9 | 结果 |
| --- | --- | --- | --- |
| 1 | 任意 | 1 | SPI Boot（正常启动 flash 中的固件） |
| 1 | 1 | 0 | **Joint Download Boot**（ROM 串行引导） |
| 1 | 0 | 0 | **非法组合**，行为不可预期 |

- GPIO9 = BOOT 键，按下为低。芯片内有 45 kΩ 上拉，按键需强下拉（如 10 kΩ 到 GND）——本项目板子已满足。
- Joint Download Boot 支持 **USB-Serial-JTAG Download Boot** 与 UART Download Boot，因此 ROM 模式下 USB CDC 端口依然可用。
- 项目内既有印证：`button_input.c` 的 `BUTTON_GPIO_NUM=9`，注释写明「BOOT 键在复位时按住会进入下载模式」；`flash.bat` 的故障提示为 "hold BOOT, tap RESET, retry"。**这条链路项目已经实际跑通过（用于 write-flash），现在只是把它用于 read-flash。**
- ⭐ **客户通常不需要按 BOOT**：本机 esptool v5.6.0 的 `loader.py:850` 在检测到 `PID == USB_JTAG_SERIAL_PID (0x1001)` 时（或显式 `--before usb-reset`），会自动采用 `USBJTAGSerialReset` 把芯片送进 ROM。`flash.bat` 用的 `--before default-reset` 之所以能烧录成功，正是因为走了这条路径。因此 `--before usb-reset` / `default-reset` 即为自动触发方式；**按住 BOOT + RESET 降级为兜底**，且只需在点 RESET 那一瞬间按住（strapping 仅在复位时采样锁存），之后可松开。

### 3.2 分区表

新建 `firmware/hid_keyboard/partitions.csv`，并把 `CONFIG_PARTITION_TABLE_CUSTOM=y` / `CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions.csv"`：

```
# Name,    Type, SubType, Offset,   Size, Flags
nvs,       data, nvs,     0x9000,   24K,
phy_init,  data, phy,     0xf000,   4K,
factory,   app,  factory, 0x10000,  1M,
assets,    data, 0x40,    0x120000, 1M,
```

- 现有分区表（解析 `dist/partition-table.bin`）为：`nvs 24K @0x9000` → `phy_init 4K @0xf000` → `factory 1M @0x10000`，结束于 `0x110000`。**前三行偏移与大小必须原样保留**，否则 NVS 中 NimBLE bonding 密钥错位。
- `0x40` 为自定义 data subtype，不挂任何文件系统；若日后要挂 FAT/SPIFFS 可改 `fat`/`spiffs`，但 ROM 级方案直接读物理地址，不需要 VFS。
- `0x110000`–`0x120000` 留 64 KiB 对齐余量；`assets` 结束于 `0x220000`，其后仍有约 1.88 MiB 空闲。

### 3.3 前置修正（必做）

| # | 项 | 现状 | 要求 |
| --- | --- | --- | --- |
| 1 | `CONFIG_ESPTOOLPY_FLASHSIZE` | `2MB=y` / `"2MB"` | **改为 `4MB`**。否则 `0x120000` 分区在分区表生成阶段被判越界 |
| 2 | `flash.bat` / README | `FLASH_SIZE=4MB` | 与 sdkconfig 统一 |
| 3 | 板子实际容量 | 未实测 | 先跑 `python -m esptool --chip esp32c3 -p COM3 flash_id` 确认确为 4 MB |

> 项目惯例：`set-target` 不合并 `sdkconfig.defaults`，改完后**删掉 `sdkconfig` 再跑一次 build** 才生效，以 build 后的 sdkconfig 为准。

### 3.4 assets.bin 格式

16 B 头 + 两个 zip 原始字节，尾部用 `0xFF` 填充到 1 MiB：

| 偏移 | 长度 | 字段 | 说明 |
| --- | --- | --- | --- |
| 0 | 4 | magic | ASCII `"ZKY1"` |
| 4 | 1 | ver | 格式版本，初值 1 |
| 5 | 1 | count | 文件数，固定 2 |
| 6 | 2 | reserved | 0，留扩展 |
| 8 | 4 | len1 | `zkey-esp32-c3-alpha.zip` 长度，u32 LE |
| 12 | 4 | len2 | `pc-bt-remote-alpha.zip` 长度，u32 LE |
| 16 | len1 | zip1 | 原始字节 |
| 16+len1 | len2 | zip2 | 原始字节 |

校验复用两个包内自带的 `SHA256SUMS.txt`（zip 自身亦含 CRC32），不另造一套校验体系。`fetch_assets.py` 负责：校验 magic / ver / count → 按 len 切分 → 落盘 → 逐项比对 sha256。

### 3.5 烧录

在 `zkey-esp32-c3-alpha/flash.bat` 的 `write-flash` 命令末尾追加一段：

```
0x120000 "assets.bin"
```

保持 `--flash-size 4MB`、`--no-stub` 不变。`SHA256SUMS.txt` 增加 `assets.bin` 一行；发布包从 7 件变 8 件。两个 zip 与 `assets.bin` 都要纳入版本基线，日后再发布新版固件/PC 程序时须同步重烧 `assets` 分区。

### 3.6 读取与还原

前置：关闭 `idf.py monitor`、`pc-remote.exe` 及一切串口工具（COM3 独占）。**默认由 esptool 自动复位进 ROM，客户无需按键**。

```bash
python -m esptool --chip esp32c3 -b 460800 --no-stub \
  --port-filter vid=12346,pid=4097 \
  --before usb-reset --after hard-reset \
  read-flash --flash-size 4MB 0x120000 0x100000 assets_readback.bin
```

- `--port-filter vid=12346,pid=4097` 是 `0x303A` / `0x1001` 的十进制写法，自动定位端口，客户不必知道 COM 号；也可显式 `-p COM3`。
- 命令名：esptool v5.x 为 `read-flash`（带连字符）；`read_flash` 仍兼容但会打印弃用告警。
- `--before usb-reset` 自动进 ROM；`--after hard-reset` 让板子读完自动回到正常固件，无需手动 RESET。
- `--no-stub` 是项目既有约束（usbser.sys 下 stub 传不进去）。源码 `cmds.py:2501` 注释指出 stub 被禁用时需显式指定 flash size，故加 `--flash-size 4MB`。
- ⚠️ **性能修正（2026-11-10 源码核实）**：`ESP32C3ROM` 继承 `ESP32ROM`，`--no-stub` 下走 `read_flash_slow()`，而 `esp32.py:398` 写死 `BLOCK_LEN = 64`——**每条 ROM 命令只读 64 B**，读 1 MiB 需 **16,384 次往返**。此前估计的「30–90 秒」是大块读的错误外推，**实际可能几分钟到十几分钟**，且长跑易因串口超时 / CRC 中断（社区有 C3 读 4 MB 失败、回退旧版 esptool 才成功的案例）。优化顺序：① **真机实测不加 `--no-stub`**（stub 走 `READ_FLASH` 大块 + MD5，快得多；「必须 --no-stub」目前只是 `write-flash` 的历史经验，read 未验证）；② 读取量从整 1 MiB 缩到实际 **881,896 B**（16 B 头 + 881,880 B 数据），少约 2000 次往返；③ 分块 + 断点续读，避免一次失败全丢。
- **手动兜底**：自动复位失败时按住 BOOT + 点 RESET，把 `--before` 与 `--after` 都改成 `no-reset`；读完松开 BOOT 再点 RESET 退出。
- 然后 `python fetch_assets.py assets_readback.bin ./out/` 按 16 B 头切出两个 zip 并校验。
- 当前未启用 flash encryption，`read-flash` 读到的是明文；**若将来启用 flash encryption，需确保 `assets` 分区不加密**，否则读回是密文。

### 3.7 退出

自动路径下 `--after hard-reset` 已完成复位；手动路径下松开 BOOT 再点 RESET。芯片回到 SPI Boot，正常启动 BLE HID 固件。

⚠️ **只读操作不擦不写 flash / NVS，已有手机配对不受影响**；只有真的重烧固件或分区表之后，才需要「取消配对 → 重新配对」，只点连接不够。

---

## 4. 应用级维护模式详细规格（可选）

### 4.1 为什么「上电按住 BOOT 让固件自己判断」不可行

GPIO9 是 strapping pin，复位时被 ROM 采样并锁存；按住 BOOT 时芯片直接进 Joint Download Boot，**`app_main()` 根本不会执行**。因此在固件里写「上电读 GPIO9 决定进入维护态」是死代码。strapping 锁存器在上电期间保持，直到掉电或 shutdown。

### 4.2 可行的三种触发

| 触发 | 实现 | 评价 |
| --- | --- | --- |
| **PC 软触发**（推荐主用） | 现有帧协议新增 `CMD_ENTER_MAINT`（如 `0x09`），PC 发帧后切换 | 可并入 `pc-remote.exe --fetch-assets`，一键完成，COM 口零重枚举 |
| **运行时长按 BOOT ≥2 s**（推荐兜底） | 复用 `button_input.c` 的 ISR + 任务，在任务里加长按判定 | 无 PC 时也能进；长按发生在运行时，与 strapping 不冲突 |
| 另接非 strapping GPIO 作维护键 | 上电读该引脚电平 | 需改硬件，不推荐 |

### 4.3 进入维护态后的动作

1. 停止广播、断开 BLE 连接（`nimble` 侧优雅停止，避免 `HeartbeatTimeout` 误判）。
2. PC 端发一次 `RELEASE_ALL (0x07)`，清 6 键槽，防止手机端卡键。
3. 暂停 `cdc_rx` 的 HID 帧转发（或把命令路由切到维护态处理器）。
4. **`esp_log_level_set("*", ESP_LOG_NONE)` 静默日志**——CDC 是日志与二进制帧共用端点，ASCII 日志会污染字节流。
5. 进入 bulk 读取循环；完成后恢复日志、恢复广播、重新开始正常帧处理。

### 4.4 bulk 传输协议要点

- **不要挤进现有帧**：`CDC_MAX_PAYLOAD=8`，`cdc_tx_frame()` 是 `write(STDOUT_FILENO, buf, 4+len)` + `fsync()`，只为 ≤8 B payload 设计。另起块格式：512 B 数据 + u16 序号 + CRC16 + ACK/NAK + 超时重传。861 KiB ≈ 1723 块。
- 建议命令：`ASSET_INFO`（返回 magic / ver / len1 / len2）、`ASSET_READ`（按块号读）、`ASSET_END`（退出维护态）。
- **每块写完必须 `fsync(STDOUT_FILENO)`**：项目已验证 VFS 只遇 `\n` 才 flush，`fflush(stdout)` 无效。
- 保持串口常开并控制 DTR/RTS：项目已知「串口开→发→关会复位 ESP32-C3 并断 BLE」。
- PC 端收到字节流后直接落盘为两个 zip，再按 §3.4 校验；无需 esptool。

---

## 5. 与既有工具链的兼容性

| 工具 | ROM 级方案下的状态 |
| --- | --- |
| `find_port.ps1` | **照常可用**（VID_303A:1001 不变） |
| `flash.bat` | 仅 `write-flash` 追加一段，其余不动 |
| `pc-remote.exe` | 读之前必须退出（COM3 独占），读完重新启动 |
| `idf.py monitor` | 读之前必须关闭 |
| `esptool --no-stub` | ROM 模式下已验证可用（`flash.bat` 现状） |
| 手机配对 | 重烧分区表后需取消配对重配对 |

---

## 6. 风险与已知陷阱清单

| # | 风险 | 规避 |
| --- | --- | --- |
| 1 | sdkconfig 2 MB 与 flash.bat 4 MB 不一致 | 先统一为 4 MB + `flash_id` 实测容量 |
| 2 | 改分区表破坏 NVS bonding | 前三行偏移/大小原样保留；重烧后手机取消配对重配对 |
| 3 | 误写覆盖 factory app | `assets` 从 `0x120000` 起，与 app 结束地址 `0x110000` 间隔 64 KiB |
| 4 | COM3 被占用导致 esptool 失败 | 读前关闭 monitor / pc-remote.exe / 串口助手 |
| 5 | PowerShell `*>` / `Tee-Object` 日志是 UTF-16LE | 分析前 `iconv -f UTF-16LE -t UTF-8`；Git Bash `> log 2>&1` 是 UTF-8 |
| 6 | 串口开→发→关复位并断 BLE | 维护模式本就不需要 BLE，但工具须保持会话、控 DTR/RTS |
| 7 | 二进制上行未 fsync 导致数据滞留 | 每块 `fsync(STDOUT_FILENO)`（仅应用级方案涉及） |
| 8 | 日志混入二进制流 | 应用级方案传输期间静默 `ESP_LOG` |
| 9 | flash encryption 后 read_flash 得密文 | 确保 `assets` 分区不加密 |
| 10 | 两个 zip 版本与板内固化版本漂移 | 把 `assets.bin` 纳入交付基线，发新版同步重烧 |

---

## 7. 验收 check matrix（全部待执行）

| # | 检查项 | 方法 | 期望结果 |
| --- | --- | --- | --- |
| 1 | 板载 flash 容量 | `esptool flash_id` | 4 MB |
| 2 | 编译期 flash 声明 | build 后检查 sdkconfig | `ESPTOOLPY_FLASHSIZE_4MB=y` |
| 3 | 分区表生成 | `gen_esp32part.py` 解析 `partition-table.bin` | 4 行，前三行偏移不变，`assets @0x120000 1M` |
| 4 | assets.bin 头 | `fetch_assets.py --dry-run` | magic/ver/count/len 与两个 zip 实际大小一致 |
| 5 | 一次烧录 | `flash.bat`（含 assets 段） | 4 段 `Hash of data verified` |
| 6 | 正常功能未受影响 | 手机配对 + K/Q 接管 + 打字 | PONG `status=0x03`，帧正常转发 |
| 7 | ROM 维护模式进入（自动） | `--before usb-reset` 自动复位 | COM3 仍为 VID_303A:1001，esptool 能连接，无需按 BOOT |
| 7b | ROM 维护模式进入（兜底） | 按住 BOOT + RESET + `--before no-reset` | 同样能连接 |
| 8 | 回读一致性 | `read-flash` → `fetch_assets.py` | 两个 zip sha256 与源完全一致 |
| 9 | 回读内容可用 | 解压固件包 / 运行 PC 包 | `flash.bat --check` 通过；`pc-remote.exe` 可启动 |
| 10 | 退出恢复 | 松开 BOOT + RESET | 正常广播 `PC-BT-Remote`，BLE HID 可用 |
| 11 | 反复进出 | 进出 3 轮 | flash 内容无变化，bonding 不丢 |

---

## 8. 落地顺序建议

1. **先做完整性检查**：`flash_id` 确认 4 MB → 修 sdkconfig → 生成并校验自定义分区表 → `assets.bin` 生成器 + `fetch_assets.py --dry-run`。
2. **再做端到端运行时验证**：烧录 → 正常 HID 功能回归 → 自动（或按住 BOOT 兜底）进 ROM → `read-flash` → 校验切分 → 退出 → 复测。
3. 输出 §7 的 check matrix 结果表，再决定是否投入应用级维护模式。

---

## 9. 客户使用视角与引导入口

- ⚠️ **板子插上不会出现 U 盘盘符**：C3 的 USB 是固定功能串口，Windows 只多一个 COM 口，客户不能拖拽文件。
- ⚠️ **引导悖论**：若客户电脑上一无所有，他取不出「第一个工具」——读 flash 本身需要 esptool / 专用工具。因此必须随货给一个引导入口（建议单文件 `zkey-fetch.exe`，经邮件 / 网盘 / 二维码提供一次），软件本体才随板分发。**ROM 级方案的价值是「版本与硬件绑定 + 离线恢复」，不是零门槛分发。**
- 目标客户流程：插板 → 双击 `zkey-fetch.exe` → 自动找口 / 自动进 ROM / 读回 / 校验 / 解压到桌面 → 运行 `pc-remote.exe` → 手机配对。约 30–90 秒，全程离线、免驱、无需 Python。
- `zkey-fetch.exe` 建议规格：PyInstaller 单文件（内含 esptool + 解析 + 校验 + 解压，约 10 MB），中文提示、进度条、`--port-filter` 自动找口、`--after hard-reset` 自动恢复、失败时明确提示「按住 BOOT 点 RESET 再重试」。
- **客户通常不必按 BOOT**（见 §3.1）；按住 BOOT 仅兜底，且只需在点 RESET 瞬间按住。
- 只读操作不改 flash / NVS，**已有手机配对不丢**；只有重烧固件或分区表后才需「取消配对 → 重新配对」。
- 若要求「客户插上什么工具都不用装」，C3 上无解；只能换 ESP32-S3 做真 MSC，或接受应用级方案的同类引导悖论。
- 可随货的客户向文档：`docs/customer-guide-rom-maintenance.md`（不含内部技术细节）。

### 9.1 二维码引导入口可行性（2026-11-10 评估）

- **结论**：工具本体塞不进二维码；二维码只能是「入口的入口」（短链 / 极短命令）。
- 容量硬约束：QR 版本 40 / 纠错 L / 字节模式上限 **2953 B**（ISO/IEC 18004）；中文 UTF-8 约 984 字；版本 40 为 177×177 模块，手机实际舒适扫码上限约 **500–1000 B**。

| 想编码的内容 | 体积 | 能否进二维码 |
| --- | --- | --- |
| `zkey-fetch.exe`（PyInstaller） | ~10 MB | ✗（≈3500×） |
| esptool + 最小依赖 | 1–3 MB | ✗（≈500×） |
| 纯 PowerShell 实现 ROM 读协议 | ≥8–15 KB | ✗（≈4–5×） |
| `irm https://… \| iex` | ~60 B | ✓ 但不推荐 |
| HTTPS 短链 | 30–80 B | ✓ 推荐 |

- 纯 PS 脚本为何这么长：需实现 `System.IO.Ports.SerialPort` + DTR/RTS 复位、SLIP 编解码（0xC0/0xDB）、SYNC 握手、`READ_FLASH_SLOW` 逐块循环（64 B/块 × 16384 次）、超时重试、拼装写文件、解析 16 B 头、解压 zip、SHA256 校验；且 PS 解释执行比 Python 更慢。
- **手机扫码 ≠ PC 执行**，四个断点：① 扫码得到文本而非 `.ps1` 文件；② 需跨设备转移到 PC；③ 存 `.ps1` 需 UTF-8 BOM、网页下载带 MOTW；④ Windows 客户端默认 `ExecutionPolicy=Restricted`，双击只开记事本。
- 形态对比：**A 短链下载 exe（推荐）**／B 二维码放 `irm … \| iex`（⚠️ 无校验远程执行、企业环境常拦、贴纸被替换即中招）／C 放完整 ps1（物理不可能）／D 二维码给 PC 程序 + 应用级导出（能打破引导悖论，但要改固件）。
- ⚠️ **与卖点冲突**：二维码指向 URL ⇒ 必须联网，而 ROM 级方案卖点是离线恢复。二维码只替代「卡片 / 邮件」这个入口载体，不替代工具本体。坚持完全离线只能随货 U 盘 / SD 卡 / 预装，或换 S3 做真 U 盘。
- 安全落地：静态二维码印卡片 / 外壳（短链，全大写字母数字模式更省）→ HTTPS 固定域名 + HSTS → 下载页展示 exe 的 sha256 与版本 → exe 用 8.7 已有 Authenticode 签名 → 卡片另印明文短链备用；**不要放 `irm \| iex`**；页面给技术人员留手动命令。

## 10. 参考来源

- ESP-IDF《USB 串行/JTAG 控制器控制台》(ESP32-C3)：https://docs.espressif.com/projects/esp-idf/zh_CN/v5.5.2/esp32c3/api-guides/usb-serial-jtag-console.html
- 乐鑫《ESP USB 外设介绍》（芯片支持表）：https://docs.espressif.com/projects/esp-iot-solution/zh_CN/release-v2.0/usb/usb_overview/usb_overview.html
- esptool《Boot Mode Selection》(ESP32-C3)：https://documentation.espressif.com/projects/esptool/en/latest/esp32c3/advanced-topics/boot-mode-selection.html
- ESP32-C3-WROOM-02 Datasheet §4.1 Chip Boot Mode Control
- 乐鑫《TinyUSB 应用指南 · 芯片选型》：https://documentation.espressif.com/projects/esp-iot-solution/zh_CN/latest/usb/usb_overview/tinyusb_guide.html
- 项目内：`docs/phase3.md`（串口帧协议）、`docs/phase8.md`（α 交付包）、`.workbuddy/memory/MEMORY.md`（真机陷阱）
