# ZKEY ESP32-C3 固件 α 交付包

本包用于把 **BLE HID 键鼠固件**烧录到 ESP32-C3 开发板。解压后双击 `flash.bat` 即可，无需 ESP-IDF 工程、无需编译。

> 一句话区分两个交付包：本包 **只有固件**；`pc-app/zkey-alpha.zip` 是 **PC 端控制程序**（`zkey.exe`），两者配套使用，但互不包含。PC 端程序不能用来烧录，本包也不能代替 PC 端程序。

---

## 1. 包内文件

| 文件 | 大小 (B) | 说明 |
| --- | ---: | --- |
| `bootloader.bin` | 21232 | 二级 bootloader，写入 `0x0` |
| `partition-table.bin` | 3072 | 分区表，写入 `0x8000` |
| `hid_keyboard.bin` | 523312 | 应用程序（BLE HID 键鼠），写入 `0x10000` |
| `flash.bat` | — | 一键烧录脚本（自动找端口、自动找 Python、带自检模式） |
| `find_port.ps1` | — | `flash.bat` 调用的端口探测辅助脚本，勿删 |
| `SHA256SUMS.txt` | — | 完整性校验清单 |
| `README.md` | — | 本文档 |

固件来源：`firmware/hid_keyboard/build/`，ESP-IDF v6.1 / ESP32-C3 构建，应用 bin 日期 2026-11-23。

**固件三件套 SHA256**

```
c5619bfaf6f0fcb2d89170f068828e054e06bcf2ebbe6bfa031a0d7975b527c7  bootloader.bin
7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820  partition-table.bin
dd6a8fcdf9f4722323da36eecdc3c5cf4bdfeea5a7f6c704fa23ce156d52a591  hid_keyboard.bin
```

**固件能力**：BLE HID 组合键鼠；广播名 `ZKey`，Appearance `0x03C1`；组合 Report Map 119 B（键盘输入 id=1 / 键盘 LED 输出 / 鼠标输入 id=2）；`MAX_REPORTS=3` 已占满，**不含 Consumer Control（媒体键）**，鼠标仅 3 个按键位，**X1/X2 侧键不转发**。串口侧接收 `0xAA | CMD | LEN | PAYLOAD | CHK` 帧（CHK 为逐字节 XOR，多字节小端，不转义）。这些是 v1 的既定边界，不要按"媒体键/侧键无效"报缺陷。

---

## 2. 适用硬件与环境

- **芯片**：Espressif ESP32-C3，**4 MB flash**，板载**原生 USB Serial/JTAG**（`USB\VID_303A&PID_1001`）。Windows 10/11 自带 `usbser.sys` 驱动，一般不需要装 CH340/CP210x 驱动。
- **Python**：任意 Python 3 且装有 `esptool`（脚本会自动检查）。若本机装有 ESP-IDF v6.1，脚本优先用它的 Python 环境（内含 esptool），**无需额外安装**。
- **无 ESP-IDF 的电脑**：
  ```bash
  python -m pip install esptool
  ```
- 若板子是 UART 桥接（CH340/CP210x）而非原生 USB，需先装对应驱动，端口不会是 `VID_303A`，此时**必须显式指定 COM 号**（见第 4 节）。
- 若板子 flash 不是 4 MB，把 `flash.bat` 里的 `FLASH_SIZE` 改成 `detect` 或实际容量后保存。

---

## 3. 烧录前必做

1. **关闭所有占用串口的程序**：`idf.py monitor`、`zkey.exe`、串口助手、Arduino 串口监视器等。COM 口是独占的。
2. 插上板子，在设备管理器「端口 (COM 和 LPT)」确认端口出现；若没有，换数据线，或**按住 `BOOT` 再点一下 `RESET`** 手动进入下载模式。
3. 确认上面"包内文件"里三个 bin 与 `flash.bat`、`find_port.ps1` 在**同一个目录**（不要只拷 `flash.bat` 出来单独跑）。

---

## 4. 一键烧录

在解压目录里：

| 用法 | 效果 |
| --- | --- |
| 双击 `flash.bat` | 自动探测 `VID_303A/PID_1001` 的 COM 口并烧录 |
| `flash.bat COM5` | 手动指定端口（自动探测不到 / 端口不对时用） |
| `flash.bat --check` | **只自检**：检查文件、Python、esptool、端口，打印将要执行的命令，**不连硬件、不复位、不写入** |
| `flash.bat --check COM5` | 自检 + 指定端口 |
| `flash.bat --help` | 查看用法 |

脚本执行流程：检查三个 bin → 定位 Python（优先 IDF 环境，其次 PATH）→ 确认 esptool 可用 → 探测端口（找不到则回退 `COM3` 并标注）→ 打印完整命令 → 执行烧录 → 报告结果。

烧录完成后窗口会暂停等待按键，方便查看输出。

---

## 5. 等价的手动命令

想自己敲或者排查脚本时，用这条（在解压目录、Git Bash 下）：

```bash
IDFPY="/c/Users/rachuawei/.espressif/python_env/idf6.1_py3.11_env/Scripts/python.exe"
# 没有 ESP-IDF 时把 IDFPY 换成 python

"$IDFPY" -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub \
  --before default-reset --after hard-reset \
  write-flash --flash-mode dio --flash-freq 80m --flash-size 4MB \
  0x0      bootloader.bin \
  0x8000   partition-table.bin \
  0x10000  hid_keyboard.bin
```

可选预检（只读芯片信息）：`"$IDFPY" -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub chip-id`

---

## 6. 关键参数为什么这么写

| 参数 | 原因 |
| --- | --- |
| `--no-stub` | **必加**。本机 ESP32-C3 原生 USB Serial/JTAG 在 Windows `usbser.sys` 下无法上传 flasher stub，不加会报 `Failed to start stub flasher`。 |
| `--flash-mode dio --flash-freq 80m` | 与工程 `sdkconfig` 编译配置一致。 |
| `--flash-size 4MB` | 板子实际 4 MB，项目所有真机验收均以此通过。注意：ESP-IDF 工程里 `sdkconfig` / `build/flasher_args.json` 写的是 **2MB**（IDF 默认配置），两者不一致是已知事实；**照本包用 4MB**，不要改成 2MB。 |
| `--before default-reset --after hard-reset` | 烧录前复位进下载模式，烧完硬复位直接跑应用。 |
| 三个偏移 `0x0 / 0x8000 / 0x10000` | 三个 bin **必须一起烧**，缺任何一个都无法启动；本包没有合并的单文件镜像。 |

---

## 7. 成功判据

烧录输出应依次出现三段 `Wrote ... bytes at 0x...`，每段跟 `Hash of data verified`，最后 `Hard resetting...`。

之后可用 `firmware/idf-env-hid.bat -p COM3 monitor`（源码工程内）看启动日志，应出现：

```
init HID device (combo keyboard+mouse report map)
advertising started (name=ZKey, appearance=0x03C1)
```

---

## 8. 烧录后必做（很容易漏）

1. **手机上「取消配对 / 忘记此设备」`ZKey`，再重新搜索配对**。只点连接不够 —— 旧 GATT 缓存和绑定密钥会导致"连上就掉"或键鼠无反应。
2. **验证 BLE 时串口要保持常开**：串口「打开→发帧→关闭」会复位 ESP32-C3 并断掉 BLE。要连机和发帧在同一个会话里完成。
3. 跑 `zkey.exe` 期间不要再并行跑任何串口脚本（COM3 独占）。
4. 固件里的 TX 自检 `\T` 默认关闭，正式使用前不要打开（它绕过发送门控，只打印不发送）。

---

## 9. 故障排查

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| `Failed to start stub flasher` | 漏了 `--no-stub` | 用本包 `flash.bat`（已内置）；手敲时补上 |
| `Failed to connect` / 端口打不开 | COM 号不对，或被 `monitor` / `zkey.exe` / 串口助手占用 | 关掉占用程序；`flash.bat COM5` 指定正确端口；按住 `BOOT` 再点 `RESET` |
| 设备管理器没有 COM 口 | 未插线 / 用了充电线 / 未进下载模式 | 换数据线；手动进下载模式 |
| `esptool is not installed` | 该 Python 没装 esptool | `python -m pip install esptool` |
| 烧录成功但手机搜不到 / 连上就掉 | 旧配对缓存 | 手机忘记设备 → 重新配对 |
| 手机连上但按键无反应 | 未重配对，或 PC 端未进入捕获态 | 先重配对，再在 PC 端按 `K` 接管、`Q` 释放 |
| 三段只写了其中一两段 | 中途断开 | 整条命令重跑一次即可（会全量覆盖） |

---

## 10. 完整性校验

```bash
# Git Bash / Linux
sha256sum -c SHA256SUMS.txt
```

Windows PowerShell：

```powershell
Get-FileHash .\hid_keyboard.bin -Algorithm SHA256
```

与 `SHA256SUMS.txt` 中的值逐项比对。

---

## 11. 与 PC 端联调

烧录并重配对后，运行 `pc-app/dist/zkey.exe`（或 `zkey-alpha.zip` 解压出的 exe）。正常日志判据：

```
opened COM3 (baud 460800)
Link(BleLink c=true e=true)      # 手机已连接且已加密，等价于 PONG status=0x03
...
state=Released frames=... lost_writes=0 dropped=0
```

按 `Alt+Shift+Z` 接管手机、`Alt+Shift+Q` 释放。详细验收清单见 `docs/phase8.md` 附 3。
