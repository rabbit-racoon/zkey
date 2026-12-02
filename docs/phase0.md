# 阶段 0：环境与工具链 · 单步分解（phase0）

> 来源：`docs/plan.md` 第 6 节「阶段 0：环境与工具链」  
> 版本：v1.1　|　日期：2026-10-18  
> 说明：本文件将「阶段 0」拆解为 **8 个可独立验证的单步**。每一步都给出目标、具体操作、验收命令与前置依赖，便于逐条执行、逐条打勾，尽早暴露 ESP-IDF 与 Rust 工具链的安装风险。

---

## 0.0 总览

阶段 0 的本质是 **打通两条工具链**：① ESP32-C3 能编译+烧录固件（ESP-IDF）；② Rust 工具链就绪且 `pc-app/` Cargo workspace 骨架可编译（Cargo）。两者**互不依赖**，可并行推进，但都须在阶段 1 之前完成。

| 单步  | 一句话目标                            | 关键验收                            | 工具链        |
| --- | -------------------------------- | ------------------------------- | ---------- |
| 0.1 | 安装 ESP-IDF 工具链                   | `idf.py --version` 可用           | ESP-IDF    |
| 0.2 | 连接并识别 ESP32-C3（COM 口）            | 设备管理器出现 COM 口                   | ESP-IDF/驱动 |
| 0.3 | 获取并准备 blink 示例固件                 | `blink` 工程可打开                   | ESP-IDF    |
| 0.4 | 编译并烧录 blink 验证                   | LED 闪烁 / 串口有输出                  | ESP-IDF    |
| 0.5 | 安装 Rust 工具链                      | `cargo --version` 可用            | Rust       |
| 0.6 | 创建 `pc-app/` Cargo workspace 根骨架 | `Cargo.toml` 含 8 个成员            | Rust       |
| 0.7 | 创建各 crate 最小可编译骨架                | 各 crate 有 `Cargo.toml`+`lib.rs` | Rust       |
| 0.8 | 跑通 `cargo build` / `cargo test`  | 空 workspace 全绿                  | Rust       |

> 验收汇总：本阶段全部完成 ⟺ 计划书「验收汇总表」阶段 0 的两项标准同时满足——**ESP32 出现 COM 口** + **`cargo build` 空 workspace 通过**。

---

## 0.1 安装 ESP-IDF 工具链

- **目标**：在 Windows 上装好 ESP-IDF（含 Python 依赖、工具链、CMake/Ninja），使 `idf.py` 可在终端调用。
- **操作**：
  1. 确认已装 **Python 3.8+**、**Git**、**CMake 3.16+**、**Ninja**。
  2. 推荐用官方 **ESP-IDF Tools Installer**（Windows 一键安装，自动配置环境变量）；或手动：
     ```bash
     git clone -b v5.3 --recursive https://github.com/espressif/esp-idf.git %USERPROFILE%/esp/esp-idf
     cd %USERPROFILE%/esp/esp-idf
     install.bat          # 安装工具链与 Python 依赖
     export.bat           # 注入环境变量（每次新终端需执行，或装器已写入）
     ```
  3. 验证：
     ```bash
     idf.py --version
     ```
- **验收**：`idf.py --version` 正常输出版本号，无 `command not found` 或 Python 报错。
- **前置**：无（但 0.2 依赖本步的环境变量）。
- **风险**：
  - 未执行 `export.bat` / 未用装器终端 → `idf.py` 找不到；解决：重新 `export.bat` 或用 ESP-IDF Command Prompt。
  - 国内网络克隆慢 → 设置 `git config --global url."https://ghproxy.com/https://github.com".insteadOf https://github.com` 或用镜像。

---

## 0.2 连接并识别 ESP32-C3（驱动 + COM 口）

- **目标**：通过 USB 连接开发板，系统识别为串口设备并分配 COM 口（ESP32-C3 原生 USB CDC-ACM）。
- **操作**：
  1. 用 **USB 数据线**（非仅供电线）连接 ESP32-C3 到 PC。
  2. 打开「设备管理器 → 端口 (COM 和 LPT)」，确认出现如 `USB-Enhanced-SERIAL CH910x` / `Silicon Labs` / `Espressif USB JTAG/serial` 等条目，记下 **COMx**（如 `COM3`）。
  3. 若显示黄色感叹号（缺驱动），安装对应 VID/PID 驱动（常见 CH343/CH9102：`COM` 用 CDC 驱动；ESP32-C3 内置 USB 用 Espressif 的 USB 驱动）。命令行可查：
     ```powershell
     # PowerShell：列出当前串口
     Get-CimInstance Win32_SerialPort | Select-Object DeviceID, Name, PNPDeviceID
     ```
- **验收**：设备管理器中有一个稳定的 COM 口对应开发板；`Get-CimInstance Win32_SerialPort` 能列出该 COM 口。
- **已确认（2026-10-18）**：设备管理器「端口 (COM 和 LPT)」下出现 `USB 串行设备 (COM3)`，无黄色感叹号，驱动正常。**后续烧录统一使用 `-p COM3`。**
- **前置**：0.1（装器环境）；开发板与数据线。
- **风险**：
  - 用了充电线 → 只供电不通信；换数据线。
  - 板载 USB 需进入下载模式才能识别烧录：多数 C3 开发板自动进；若烧录失败，按住 `BOOT` 再点 `RESET` 手动进入。

---

## 0.3 获取并准备 blink 示例固件

- **目标**：拿到一个最小可烧录的 `blink` 工程，作为 ESP-IDF 链路可用的「冒烟样本」。
- **操作**：
  1. 复制官方示例到工作区：


     ```bash
     idf.py create-project --path firmware/blink blink
     # 或手动：copy %IDF_PATH%/examples/get-started/blink 到 firmware/blink
     ```
  2. 进入工程并设置目标芯片：
     ```bash
     cd firmware/blink
     idf.py set-target esp32c3
     ```
  3. 确认 `blink` 示例默认使用 `CONFIG_BLINK_GPIO`（多数 C3 开发板内置 GPIO 或地址 LED；若板载为 WS2812 RGB，可改用官方 `blink` 变体或自行改 GPIO）。
- **验收**：`firmware/blink/` 下存在 `CMakeLists.txt`、`main/blink_example_main.c`、`sdkconfig`；`idf.py set-target esp32c3` 成功。
- **已确认（2026-10-19）**：工程已建于 `firmware/blink/`（从 `C:\esp\v6.1\esp-idf\examples\get-started\blink` 复制）。ESP32-C3 走 `sdkconfig.defaults.esp32c3`，默认 `CONFIG_BLINK_LED_STRIP=y`（板载 WS2812）。
- **前置**：0.1、0.2（COM 口已知）。
- **风险**：不同开发板 LED GPIO 不同 → 烧录后不闪属正常，以 0.4 串口输出为准。

---

## 0.4 编译并烧录 blink 验证 ESP-IDF 可用

- **目标**：完整走通「编译 → 烧录 → 监视」，证明 ESP-IDF 工具链 + 硬件链路端到端可用。
- **操作**：
  1. 编译：
     ```bash
     cd firmware/blink
     idf.py build
     ```
  2. 烧录（将 `COM3` 换成 0.2 记下的端口；`-b 921600` 提速）：
     ```bash
     idf.py -p COM3 -b 921600 flash
     ```
  3. 监视输出，确认启动日志与 LED 行为：
     ```bash
     idf.py -p COM3 monitor
     ```
- **验收**：
  - `build` 成功生成 `blink.bin` 等产物；
  - `flash` 无报错，开发板板载 LED 周期性闪烁（或 monitor 中看到 `Blinking` 打印、芯片复位日志正常）。
- **前置**：0.2（COM 口）、0.3。
- **已确认（2026-10-19）**：✅ **0.4 完成并验证**。
  - `idf.py build` → `Project build complete`（生成 `build/bootloader/bootloader.bin`、`build/blink.bin` 等）。
  - 烧录成功：`Wrote 151264 bytes at 0x00010000`，`Hash of data verified`，`Hard resetting`。
  - 串口抓到固件运行日志，LED 每 1000 ms 切换一次：
    ```
    I (20264) example: Turning the LED OFF!
    I (21264) example: Turning the LED ON!
    ```
- **风险 / 本机实测要点（重要）**：
  - 本机开发板是 **ESP32-C3 原生 USB Serial/JTAG**（`USB\VID_303A&PID_1001`，Espressif 自有 VID），**不是** UART 桥。
  - ⚠️ **烧录必须加 `--no-stub`**。该 USB Serial/JTAG 在 Windows `usbser.sys` 下无法上传 flasher stub，默认会报 `Failed to start stub flasher`；加 `--no-stub` 后 115200 / 460800 均正常。
    ```
    esptool --chip esp32c3 -p COM3 -b 460800 --no-stub --before default-reset --after hard-reset \
      write-flash --flash-mode dio --flash-freq 80m --flash-size 2MB \
      0x0 bootloader\bootloader.bin 0x8000 partition_table\partition-table.bin 0x10000 blink.bin
    ```
  - ⚠️ **`export.bat` 目前不可用**：工具 `esp-clangd` 的版本目录处于「存在但 Access Denied」的损坏状态，导致 `idf_tools.py export` 校验失败。esp-clangd 只是 IDE 语言服务器，与编译烧录无关，因此改为**手动搭建环境**（见下）。
  - `flash` 报 `Failed to connect` → 进入下载模式（见 0.2 风险）或换线/换口。
  - 权限/端口占用 → 关闭占用 COM 的其它程序（如串口助手）。

---

## 0.5 安装 Rust 工具链（rustup stable + cargo）

- **当前状态（2026-10-18 已完成）**：✅ 已安装 **rustc/cargo 1.99.1**（`stable-x86_64-pc-windows-msvc`，profile=minimal），位于 `~/.cargo` + `~/.rustup`。
  - 同时补齐了 Windows 链接器：**VS Build Tools 2022 v17.14.42** + **MSVC 14.44.35207** + **Windows SDK 10.0.26100.0**（无 MSVC 则 `cargo build` 报 `LNK1181: 无法打开输入文件"kernel32.lib"`）。
  - ⚠️ 安装程序提示**需重启电脑**完成安装。
- **目标**：在 Windows 上装好 Rust stable 工具链，使 `cargo`/`rustc` 可用。
- **操作**：
  1. 下载并运行 [rustup-init.exe](https://rustup.rs)（默认安装 stable + cargo + rustc，勾选加入 PATH）。
  2. 验证：
     ```bash
     rustc --version
     cargo --version
     ```
  3. （可选）确认默认工具链为 stable：
     ```bash
     rustup show
     ```
- **验收**：`cargo --version` 与 `rustc --version` 均输出版本号。
- **前置**：无（与 ESP-IDF 无关，可并行）。
- **风险**：
  - 网络安装慢 → 设置 `RUSTUP_DIST_SERVER`/`RUSTUP_UPDATE_ROOT` 国内镜像，或用 `cargo` 镜像 `mirrors.tuna.tsinghua.edu.cn`。
  - Windows 需 **Visual Studio Build Tools（含 C++ 桌面开发 workload）** 或 **MinGW-w64** 作为链接器后端；装 rustup 时若提示缺 linker，先装 VS Build Tools。

---

## 0.6 创建 `pc-app/` Cargo workspace 根骨架

- **目标**：建立 Cargo workspace 根 `Cargo.toml`，聚合计划书 §5.1 列出的 8 个 crate 成员，目录结构就绪。
- **操作**：
  1. 在仓库根创建 `pc-app/` 目录与 workspace 根清单：
     ```
     /project
      └─ pc-app/
          └─ Cargo.toml        # [workspace] 聚合下列成员
     ```
  2. 写入 `pc-app/Cargo.toml`（仅声明 workspace，不写 `[package]`）：
     ```toml
     [workspace]
     resolver = "2"
     members = [
         "serial-protocol",
         "hid-translator",
         "state-machine",
         "serial-com",
         "input-hook",
         "hotkey",
         "tray",
         "pc-remote",
     ]

     [workspace.package]
     edition = "2021"
     version = "0.1.0"

     [workspace.dependencies]
     # 统一锁版本，供各 crate 引用
     ```
- **验收**：`pc-app/Cargo.toml` 存在且 `members` 列出 8 个 crate 名称（此时目录尚未创建，cargo 会报找不到成员——属预期，下一步创建后即解决）。
- **前置**：0.5。
- **风险**：workspace 与成员 crate 的 `edition` 须一致（均用 `2021`）。

---

## 0.7 创建各 crate 最小可编译骨架

- **目标**：为 8 个成员 crate 各建立最小可编译骨架（`Cargo.toml` + `lib.rs` 或 `main.rs`），使 `cargo build` 能整体通过。
- **操作**：每个 crate 下建 `Cargo.toml` 与源码空壳。示例（以 `serial-protocol` 为例）：
  - `serial-protocol/Cargo.toml`：
    ```toml
    [package]
    name = "serial-protocol"
    edition.workspace = true
    version.workspace = true

    [dependencies]
    ```
  - `serial-protocol/src/lib.rs`：
    ```rust
    // 阶段 0 占位：阶段 3 实现帧编解码 + 校验
    #[cfg(test)]
    mod tests {
        #[test]
        fn skeleton_compiles() {
            assert!(true);
        }
    }
    ```
  - 其余 6 个纯逻辑/Windows 绑定 crate（`hid-translator`、`state-machine`、`serial-com`、`input-hook`、`hotkey`、`tray`）同样建 `lib.rs` 占位。
  - 二进制 crate `pc-remote` 用 `src/main.rs`：
    ```rust
    fn main() {
        println!("pc-remote skeleton");
    }
    ```
- **验收**：所有 8 个 crate 目录均含 `Cargo.toml` + `src/lib.rs`（或 `main.rs`）；占位测试可被识别。
- **前置**：0.6。
- **风险**：
  - `pc-remote` 是 bin 须有 `main.rs`；其余为 lib 须有 `lib.rs`，否则 `cargo build` 报错。
  - Windows 绑定 crate（`serial-com`/`input-hook`/`hotkey`/`tray`）阶段 0 暂不引入 `windows`/`serialport` 等依赖，避免空骨架编译失败；相关依赖在阶段 5、6 再加入。

---

## 0.8 跑通 `cargo build` / `cargo test`（空 workspace 全绿）

- **目标**：整体编译并通过占位测试，满足计划书阶段 0 验收「`cargo build` 空 workspace 通过」。
- **操作**（在 `pc-app/` 目录内）：
  ```bash
  cd pc-app
  cargo build --workspace      # 编译全部成员
  cargo test  --workspace      # 跑占位测试
  ```
- **验收**：
  - `cargo build --workspace` 成功，无编译错误；
  - `cargo test --workspace` 显示各 crate 的占位测试 `test result: ok`，全绿。
- **前置**：0.7。
- **已确认（2026-10-18）**：`cargo build --workspace` 与 `cargo test --workspace` 均通过，7 个 lib crate 的 `skeleton_compiles` 测试全部 `ok`（`pc-remote` 为 bin，0 tests）。**0.8 完成。**
- **风险 / Windows 环境要点**：
  - 若 `cargo` 找不到成员 → 检查 0.6 `members` 路径与 0.7 实际目录名是否一致。
  - 首次编译会拉取 registry，需联网；可配国内镜像加速。
  - ⚠️ **MSVC 目标必须在「VS 开发者环境」中构建**。普通终端里 `link.exe` 与 `LIB` 不在 PATH，会报 `LNK1181: 无法打开输入文件"kernel32.lib"`。两种正确做法：
    1. 使用开始菜单的 **「x64 Native Tools Command Prompt for VS 2022」**；
    2. 或在普通终端先执行
       `"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"` 再跑 cargo。

---

## 0.9 阶段 0 完成判定（Check Matrix）

| 验收项（来自 plan.md 阶段 0）                            | 对应单步            | 状态 |
| ----------------------------------------------- | --------------- | -- |
| ESP32 出现 COM 口                                  | 0.2 + 0.4       | ✅ COM3  |
| `cargo build` 空 workspace 通过                    | 0.6 + 0.7 + 0.8 | ✅  |
| 交付：`blink` 固件                                   | 0.3 + 0.4       | ✅  |
| 交付：`pc-app/Cargo.toml`(workspace) + 各 crate 空骨架 | 0.6 + 0.7       | ✅  |
| 交付：本地 `cargo test` 跑通                           | 0.8             | ✅  |

> **状态（2026-10-19）：阶段 0 全部完成 ✅** —— 5 项验收全部打勾，可进入 **阶段 1：ESP32-C3 BLE HID 键盘**。

---

## 附：与计划书其它阶段的衔接

- **阶段 1/2（固件）** 复用 0.4 建立的 `firmware/` 工程与烧录流程。
- **阶段 3（`serial-protocol`）** 在 0.7 的 `serial-protocol` 骨架上实现帧编解码，并把 0.8 的占位测试替换为真实单元测试。
- **阶段 4（`hid-translator`/`state-machine`）**、**阶段 5（`serial-com`）**、**阶段 6（`input-hook`/`hotkey`）**、**阶段 7（`tray`/`pc-remote`）** 依次在对应骨架上填充实现，每阶段独立 `cargo test`。

---

## 附 2：本机 ESP-IDF 环境备忘（阶段 1–3 会反复用到）

| 项目 | 值 |
|---|---|
| ESP-IDF | **v6.1.0**，位于 `C:\esp\v6.1\esp-idf` |
| 芯片 | ESP32-C3 (QFN32, rev v0.4)，Embedded Flash **4MB**，40MHz |
| 串口 | **COM3**，`USB\VID_303A&PID_1001`（Espressif **原生 USB Serial/JTAG**，非 UART 桥） |
| Python 环境 | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env`（Python 3.11.15） |
| 编译器 | `riscv32-esp-elf-gcc` 15.2.0（crosstool-NG esp-15.2.0_20251204） |

**两条必须记住的约定：**

1. **不要用 `export.bat`**：`esp-clangd` 版本目录损坏（存在但 Access Denied），会让 `idf_tools.py export` 失败。改用项目内脚本 `firmware/idf-env-manual.bat`（已手动配好 `IDF_PATH`/`ESP_IDF_VERSION`/PATH 等）：
   ```bat
   firmware\idf-env-manual.bat build
   firmware\idf-env-manual.bat menuconfig
   firmware\idf-env-manual.bat -p COM3 monitor
   ```
2. **烧录必须 `--no-stub`**：USB Serial/JTAG 在 Windows `usbser.sys` 下无法上传 flasher stub。用 esptool 直接烧（命令见 0.4 风险段或 `idf-env-manual.bat` 头部注释）。
   - 诊断可用：`python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub chip-id`
