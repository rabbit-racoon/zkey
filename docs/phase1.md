# 阶段 1：ESP32-C3 BLE HID 键盘（最小可用，固件）· 单步分解（phase1）

> 来源：`docs/plan.md` 第 6 节「阶段 1：ESP32-C3 BLE HID 键盘（最小可用，固件）」  
> 版本：v1.1　|　日期：2026-10-19  
> 说明：本文件将「阶段 1」拆解为 **8 个可独立验证的单步**。每一步都给出目标、具体操作、验收命令与前置依赖，便于逐条执行、逐条打勾，尽早暴露 ESP32-C3 BLE HID 固件与手机配对这两处高风险点（BLE-only 制式、iOS 强制 Bonding、广播/服务配置）。

---

## 1.0 总览

阶段 1 的本质是 **让固件独立成为一个可被手机识别、配对并收字符的 BLE HID 键盘**——此时 PC 端尚不存在（阶段 3 才接串口协议），测试输入走「板载按钮」或「串口测试命令」两条人工触发路径，论证「固件 → BLE HID 报告 → 手机」链路本身可用。

> **复用阶段 0 资产**：`firmware/blink/` 已验证编译/烧录链路；`firmware/idf-env-manual.bat` 已配好手动环境；烧录仍须 `--no-stub`（见 phase0 §0.4 / 附 2）。本阶段新建独立工程 `firmware/hid_keyboard/`，保留 `blink` 作冒烟样本。

| 单步  | 一句话目标                                  | 关键验收                                      | 技术栈        |
| --- | -------------------------------------- | ----------------------------------------- | ---------- |
| 1.1 | 创建 HID 键盘固件工程 + NimBLE menuconfig 配置    | 工程可 `idf.py set-target esp32c3` 且 BLE/NimBLE 已开启 | ESP-IDF/CMake |
| 1.2 | 配置 GAP/HID 设备标识与配对安全（NVS/名/Appearance/Bonding） | 设备名 `PC-BT-Remote`、Appearance `0x03C1` 配置就绪    | NimBLE/GAP |
| 1.3 | 实现 GATT HID 键盘服务与 Report Map（仅键盘）       | HID Service(0x1812) + 键盘 Report Map 注册成功          | NimBLE/GATT |
| 1.4 | 实现 GAP 事件处理与广播/重连逻辑                   | 上电即广播；连上/断线/配对回调正确；断线自动重启广播              | NimBLE/GAP |
| 1.5 | 实现键盘 HID 报告发送（`hid_send_report`）       | 给定 modifier+keycode → 手机收到对应字符                  | NimBLE/GATT |
| 1.6 | 实现板载按钮测试输入                           | 按下按钮 → 手机输入框出现字符（无需 PC）                     | GPIO/ISR   |
| 1.7 | 实现串口测试命令（ASCII→HID keycode）            | 串口发 `A` → 手机出 `A`（注意：非阶段 3 二进制帧协议）          | UART/CDC   |
| 1.8 | 编译、烧录 + 手机端配对/输入验证                    | 手机蓝牙列表出现 `PC-BT-Remote`(键盘) 并配对收字符            | 全链路       |

> 验收汇总：本阶段全部完成 ⟺ 计划书「验收汇总表」阶段 1 标准满足——**手机蓝牙列表出现 `PC-BT-Remote`(键盘) + 配对后在输入框出现字符**。

---

## 1.1 创建 HID 键盘固件工程与 NimBLE 配置

- **目标**：在 `firmware/` 下新建 `hid_keyboard` 工程，设置目标芯片为 `esp32c3`，并通过 `menuconfig` 开启 Bluetooth + NimBLE 主机栈（BLE-only），为后续 HID 服务与广播打底。
- **操作**：
  1. 新建工程骨架（保留 `blink` 不动；新建 `idf-env-hid.bat` 提供本工程专用环境）：
     ```bash
     cd /c/Users/rachuawei/WorkBuddy/zkey/firmware
     mkdir -p hid_keyboard/main
     # 写入 hid_keyboard/CMakeLists.txt（project(hid_keyboard)）
     # 写入 hid_keyboard/main/CMakeLists.txt（idf_component_register SRCS hid_keyboard_main.c）
     # 写入 hid_keyboard/main/hid_keyboard_main.c（阶段 1.1 占位：仅 printf，不引蓝牙 API）
     # 写入 hid_keyboard/sdkconfig.defaults（固化 BT/NimBLE 配置，见下；v6.1 仅 base 文件会被 build 自动加载）
     # 写入 firmware/idf-env-hid.bat（镜像 idf-env-manual.bat，cd 目标改为 hid_keyboard）
     cmd //c "idf-env-hid.bat set-target esp32c3"   # 从 firmware/ 调用，bat 内部切到 hid_keyboard
     ```
  2. 用 `sdkconfig.defaults`（base 文件）固化配置（本机已采用，免每次手点 menuconfig；详见本步「风险/本机要点」）。如需交互确认，也可：
     ```bash
     firmware\idf-env-hid.bat menuconfig
     ```
     必开项：
     - `Component config → Bluetooth → Bluetooth` = **Enabled**
     - `Bluetooth controller → Bluetooth controller mode` = **BLE Only**（C3 本就仅 BLE）
     - `Bluetooth → NimBLE — BLE host stack` = **Enabled**（v6.1 路径；v5.x 同在此处）
     - `Bluetooth → NimBLE → (可选) Increase GATT/ATT MTU`、`Support GATT Service Changed`
  3. 参考实现（**版本差异注意**）：
     - 本机 ESP-IDF **v6.1**：用 `examples/bluetooth/esp_hid_device`（NimBLE HID 设备示例）。
     - plan.md 写的是 v5.x 路径 `examples/bluetooth/nimble/hid_device`（v6.1 已重组，该路径不存在）。
- **验收**：`idf.py set-target esp32c3` 成功；`sdkconfig` 经 `build`/`menuconfig` 重配置后 `CONFIG_BT_ENABLED=y`、`CONFIG_BT_NIMBLE_ENABLED=y`、`CONFIG_BT_CONTROLLER_ENABLED=y` 生效（**注意**：`set-target` 本身不会合并 `sdkconfig.defaults`，配置在首次 `build`/menuconfig 时才写入 sdkconfig；本机用 `sdkconfig.defaults`(base) 固化，避免每次手点）；工程可进入下一步代码编写。
- **前置**：阶段 0（0.4 烧录链路可用、`idf-env-hid.bat` 就绪）。
- **风险 / 本机要点**：
  - 误选 Bluetooth controller mode 为 Dual/BR/EDR → C3 不支持，编译或运行异常；**必须 BLE Only**（C3 控制器隐式为 BLE-only，无需单独设 mode）。
  - ⚠️ **`set-target` 不应用 `sdkconfig.defaults`**：实测两次 `set-target esp32c3` 后 `sdkconfig` 中 `CONFIG_BT_ENABLED` 仍为 `is not set`；必须经一次 `build`（或 `menuconfig`）触发 cmake 重配置，配置才真正写入。**不要在 set-target 后就判定配置生效**，以 `build` 后的 sdkconfig 为准。
  - ⚠️ **v6.1 仅加载 base `sdkconfig.defaults`**：per-target 文件 `sdkconfig.defaults.esp32c3` 在 `build` 阶段**不会被自动加载**（已实测：仅放 per-target 文件时 BT 始终未写入）。配置务必写进 `sdkconfig.defaults`（base 文件）。这也是为何本工程只用 base 文件、不再保留 per-target 文件。
  - ⚠️ **符号名以 v6.1 为准**：`CONFIG_BT_NIMBLE_CONTROLLER_MODE` 在 v6.1 不存在（勿写入）；参考示例用 `examples/bluetooth/esp_hid_device`（plan 写的 `nimble/hid_device` 是 v5.x 旧路径）。
  - 示例工程路径因版本不同而异（见上）→ 以本机 v6.1 的 `esp_hid_device` 为准。

- **已确认（2026-10-20）**：✅ **1.1 完成并验证**。
  - 工程已建于 `firmware/hid_keyboard/`（CMakeLists.txt / main/CMakeLists.txt / main/hid_keyboard_main.c 占位 / `sdkconfig.defaults` base 文件）。本工程专用环境脚本 `firmware/idf-env-hid.bat` 就绪（从 `firmware/` 调用，内部 `cd` 到 hid_keyboard）。
  - `set-target esp32c3` 成功；**关键修正**：配置必须写进 base `sdkconfig.defaults`（per-target `sdkconfig.defaults.esp32c3` 在 v6.1 build 阶段不被加载，已删除）。删除旧 sdkconfig 后 `build` 触发的 cmake 重配置才把 `CONFIG_BT_ENABLED=y` / `CONFIG_BT_NIMBLE_ENABLED=y` / `CONFIG_BT_CONTROLLER_ENABLED=y` 写入 sdkconfig。
  - `build` 成功：`Project build complete`，生成 `build/hid_keyboard.bin`（0x25ed0）；`libbt.a` 与 NimBLE 各 `.obj` 已编译，确认 BT/NimBLE 组件纳入构建。当前 `main.c` 为占位（未调用 NimBLE API），故 `.elf` 中无 nimble 符号属正常（链接器死代码剔除），NimBLE 实际调用从 1.2 开始。

---

## 1.2 配置 GAP/HID 设备标识与配对安全

- **目标**：初始化 NVS（配对信息持久化所需），在 NimBLE 中设置设备名 `PC-BT-Remote`、Appearance `0x03C1`（Keyboard+Mouse 组合设备，本期仅键盘但预留），并开启 LE Security / Bonding（iOS 必需，Android 多数版本也要求）。
- **操作**（在 `main/` 源码中，典型于 `app_main` 或 `ble_hid_init`）：
  1. 初始化 NVS 与 NimBLE 主机：
     ```c
     nvs_flash_init();              // 配对/绑定信息持久化
     nimble_port_init();
     ```
  2. 设置 GAP 设备参数：
     ```c
     ble_hs_cfg.store_status_cb = 0;           // 使用默认存储
     ble_svc_gap_init();
     ble_svc_gap_device_name_set("PC-BT-Remote");
     // Appearance 在 GATT Device Info / GAP 中体现
     ```
  3. 开启安全/Bonding（计划书 §3.1 / §4.1）：
     - `ble_hs_cfg.sm_bonding = 1;`（允许绑定）
     - `ble_hs_cfg.sm_mitm = 0;` / 或按需求设 `1`（MITM/Passkey）；iOS 多数情况需 bonding 即可。
     - `ble_hs_cfg.sm_io_cap = BLE_HS_IO_DISPLAY_ONLY;` 或 `BLE_HS_IO_NO_INPUT_OUTPUT;`（视是否需要 Passkey）。
- **验收**：编译期无 `ble_hs_cfg` 未定义报错；烧录后 `idf.py monitor` 能看到设备以 `PC-BT-Remote` 名义启动；配对信息可在 NVS 持久化。
- **前置**：1.1。
- **风险**：
  - 未初始化 NVS → 配对/绑定无法保存，每次重连需重新配对（违背计划 §1「再 K 免重配对」的长期目标）。
  - iOS 不配对直接连 → 连上但收不到输入；**必须广播为「需配对」的 HID**（计划 §7 风险项）。
  - `sm_mitm=1` 但无 IO 能力 → 配对失败；按需选择 IO Cap。

- **已确认（2026-10-20）**：✅ **1.2 完成并验证（编译/链接通过）**。
  - 采用 ESP-IDF v6.1 官方 **`esp_hidd` 高层 HID 设备 API**（NimBLE 后端，`components/esp_hid`），比手写裸 GATT 更稳、手机兼容性更好；参考示例 `examples/bluetooth/esp_hid_device`。
  - 新增模块：
    - `main/ble_hid_gap.c` / `ble_hid_gap.h`：GAP 层。BT 控制器 + NimBLE 初始化；`ble_hid_adv_init()` 设置广播数据（设备名 `PC-BT-Remote`、Appearance `0x03C1`(键盘)、HID UUID `0x1812`）+ 安全/Bonding 配置；`ble_hid_adv_start()` 启动广播（交由 HID 层 START 事件与断线重连调用）。
    - `main/ble_hid.c` / `ble_hid.h`：HID 设备层。`esp_hidd_dev_init()` 注册 GATT HID 服务 + 键盘 Report Map；事件回调在 `ESP_HIDD_START_EVENT` / `ESP_HIDD_DISCONNECT_EVENT` 中调用 `ble_hid_adv_start()`（上电即广播 + 断线自动重连）。
    - `main/hid_keyboard_main.c`：串联 `nvs_flash_init → ble_hid_gap_init → ble_hid_adv_init(0x03C1,"PC-BT-Remote") → ble_hid_init → ble_store_config_init + store_status_cb → nimble_port_freertos_init(host_task)`。
  - **Bonding 配置**：本设备无显示屏/键盘输入能力 → `sm_io_cap = BLE_SM_IO_CAP_NO_IO`（Just Works）+ `sm_bonding=1` + `sm_sc=1`；绑定信息经 `ble_store_config_init()` + `ble_hs_cfg.store_status_cb = ble_store_util_status_rr` 持久化到 NVS（满足 plan §1「再连免重配对」）。
  - `sdkconfig.defaults` 新增 `CONFIG_BT_NIMBLE_HID_SERVICE=y`（v6.1 默认关闭；`esp_hidd` 的 NimBLE 后端依赖此符号。已按 1.1 经验：删 `sdkconfig` 后 `build` 使其生效）。
  - `build` 成功（`Project build complete`，`hid_keyboard.bin` = `0x7d210` ≈ 500 KB）；map 确认 `esp_hidd_dev_init` / `ble_svc_hid` / `nimble_hidd` / `ble_gap_adv_start` / `ble_store_config_init` 均已链入。
  - ⚠️ **API 耦合说明**：`esp_hidd` 高层 API 把「设备启动 + HID 服务注册 + 广播启动」强耦合——不注册键盘 Report Map 则 `esp_hidd_dev_init` 无法完成，不启动 NimBLE 主机任务则设备不会广播。因此 **1.3（键盘 Report Map 注册）与 1.4（广播 + 断线重连）已在本步同一模块中实现**（代码见 `ble_hid.c` / `ble_hid_gap.c`），运行时「以 `PC-BT-Remote` 名义启动 / 配对持久化」验证随 **1.8** 烧录后用手机 / `idf.py monitor` 完成。

---

## 1.3 实现 GATT HID 键盘服务与 Report Map（仅键盘）

> **注（2026-10-20）**：本步的键盘 Report Map 注册已随 **1.2** 通过 `esp_hidd_dev_init()` 一并实现（代码见 `main/ble_hid.c` 的 `keyboard_report_map[]` 与 `hid_config`），本步不再单独写代码；运行时验证见 1.8。

- **目标**：注册 **HID Service (0x1812)**，含 HID Information、HID Control Point、Report Map（键盘专用）、Report（Keyboard Input / Keyboard Output-LED / Feature，各带 Report Reference 描述符）；并按计划 §4.1 可选加入 Battery(0x180F) 与 Device Information(0x180A) 提升兼容性。
- **操作**：
  1. 定义 **键盘 Report Map**（标准 6-key rollover 键盘描述符，与 ESP-IDF `esp_hid_device` 示例同款）：
     ```c
     static const uint8_t hid_keyboard_report_map[] = {
         0x05, 0x01,        // Usage Page (Generic Desktop)
         0x09, 0x06,        // Usage (Keyboard)
         0xA1, 0x01,        // Collection (Application)
         0x05, 0x07,        //   Usage Page (Key Codes)
         0x19, 0xE0,        //   Usage Min (224)
         0x29, 0xE7,        //   Usage Max (231)  -> 8 modifier bits
         0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08,
         0x81, 0x02,        //   Input (Data,Var,Abs)  modifier
         0x95, 0x01, 0x75, 0x08,
         0x81, 0x03,        //   Input (Const)        reserved
         0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05,
         0x91, 0x02,        //   Output (LEDs)
         0x95, 0x01, 0x75, 0x03, 0x91, 0x03,  //   Output (Const)
         0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
         0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
         0x81, 0x00,        //   Input (Data,Array)  6 keycodes
         0xC0               // End Collection
     };
     ```
  2. 用 NimBLE GATT 接口注册 HID 服务（特征 + 0x2908 Report Reference 描述符，区分 Report ID）：
     - `Report Map (0x2A4B)`：读，返回上述 map；
     - `HID Information (0x2A4A)`：读，bcdHID/Country/Flags；
     - `HID Control Point (0x2A4C)`：写（Suspend/Resume）；
     - `Report (0x2A4D) Keyboard Input`：notify（Report ID=1）；
     - `Report (0x2A4D) Keyboard Output(LED)`：读/写（Report ID=2）；
     - `Report (0x2A4D) Feature`：读/写（Report ID=3，可选）。
  3. 参考 `examples/bluetooth/esp_hid_device` 中的 `gatt_svr_register()` / `hid_init()` 落地上述 GATT 表。
- **验收**：编译通过；`idf.py monitor` 启动无 GATT 注册报错；用手机 BLE 调试 App（如 nRF Connect）可发现 `PC-BT-Remote` 并读出 HID Service 与 Report Map。
- **前置**：1.2。
- **风险**：
  - Report Reference 描述符 (0x2908) 缺失 → 手机无法区分多个 Report；键盘/鼠标后续阶段会混淆。
  - Report Map 字节数或字段写错 → 手机识别为「未知 HID」或拒绝；严格按上表。
  - 本期**只做键盘**，鼠标 Report 留到阶段 2，避免 Report Map 引入未实现特征导致握手失败。

---

## 1.4 实现 GAP 事件处理与广播/重连逻辑

> **注（2026-10-20）**：本步的广播启动与断线重连已随 **1.2** 在 `main/ble_hid_gap.c`（`ble_hid_adv_start`）+ `main/ble_hid.c`（`ESP_HIDD_DISCONNECT_EVENT → ble_hid_adv_start()`）一并实现，本步不再单独写代码；运行时验证见 1.8。

- **目标**：实现 `ble_gap_event` 回调，处理连接、断开、配对/绑定事件；**上电即开始广播**，连接断开后自动重启广播，保证手机可反复连接。
- **操作**：
  1. 广播数据结构（Advertising Data）：包含 `Flags`（LE General Discoverable）、`Appearance (0x03C1)`、`Complete Local Name = "PC-BT-Remote"`、`16-bit UUID = 0x1812 (HID)`。
  2. `ble_gap_event` 处理要点：
     ```c
     switch (event->type) {
       case BLE_GAP_EVENT_CONNECT:       // 连接成功
       case BLE_GAP_EVENT_DISCONNECT:    // 断开 → 重新 ble_gap_adv_start()
       case BLE_GAP_EVENT_PASSKEY:       // 配对 Passkey（若启用 MITM）
       case BLE_GAP_EVENT_ENC_CHANGE:    // 加密/绑定完成 → 进入可发报告状态
     }
     ```
  3. 上电流程：`nimble_port_run()` 前调用 `ble_gap_adv_start()`；断线回调里再次 `ble_gap_adv_start()`。
- **验收**：烧录后 `monitor` 显示 `advertising started`；手机能搜到设备；连上后断线（关手机蓝牙），设备自动重新广播，可再次连接，无需重启板子。
- **前置**：1.3。
- **风险**：
  - 断线未重启广播 → 只能连一次；务必在 `BLE_GAP_EVENT_DISCONNECT` 中重启。
  - 广播数据不含 HID UUID/Appearance → 手机不把它当键盘，配对后无输入设备；Advertising Data 须带 0x1812 与 Appearance。
  - 未等 `BLE_GAP_EVENT_ENC_CHANGE`（加密完成）就发报告 → iOS 拒绝；发送报告前应检查已加密/已绑定。

---

## 1.5 实现键盘 HID 报告发送（`hid_send_report`）

- **目标**：实现 `hid_send_report(report_id, data, len)`，将 8 字节键盘报告（modifier + reserved + 6 keycodes）经 `ble_gatts_notify` / NimBLE HID 发送接口推给已连接手机。
- **操作**：
  1. 8 字节键盘报告布局：`[modifier(1), reserved(1), keycode0..5(6)]`。
  2. 发送函数骨架：
     ```c
     void hid_send_key(uint8_t modifier, uint8_t keycode) {
         uint8_t report[8] = { modifier, 0x00, keycode, 0,0,0,0,0 };
         // 先发「按下」
         ble_hid_send_report(REPORT_ID_KEYBOARD, report, 8);
         vTaskDelay(pdMS_TO_TICKS(20));   // 至少一帧间隔
         // 再发「抬起」（全 0）
         memset(report, 0, 8);
         ble_hid_send_report(REPORT_ID_KEYBOARD, report, 8);
     }
     ```
  3. `keycode` 取 HID Usage ID（字母 A = `0x04`、B=`0x05`…；数字 1=`0x1E`；完整表见 plan §5.1 `hid-translator` 阶段 4 的 VK→HID 映射，本期先用最小常量表验证）。
- **验收**：调用 `hid_send_key(0, 0x04)` → 手机输入框出现 `a`（或 `A` 取决于 shift）；`monitor` 无 notify 报错。
- **前置**：1.4。
- **风险**：
  - 只发按下不发抬起 → 手机认为键一直按住（重复输入）；**必须配对发送「按下→抬起」**。
  - 未等连接/加密完成就 send → 失败；加状态门控（见 1.4）。
  - 报告长度 ≠ 8 字节 → 手机解析错位；严格 8 字节。

- **已确认（2026-10-20）**：✅ **1.5 完成并验证（编译/链接通过）**。
  - 在 `main/ble_hid.c` 实现 `hid_send_key(uint8_t modifier, uint8_t keycode)`：
    - 组装 8 字节键盘报告 `[modifier, 0x00, keycode, 0,0,0,0,0]`（`KEYBOARD_REPORT_LEN=8`，与 1.3 Report Map 严格对应）；
    - **先发「按下」** 经 `esp_hidd_dev_input_set(s_hid_dev, 0, 0, report, 8)`，**间隔 20ms（≥1 帧）后发「抬起」**（全 0 报告），规避手机把同键当持续按住产生重复字符；
    - **状态门控**：必须 `hid_dev_connected && hid_dev_encrypted`（来自 `ble_hid_gap.c` 的 GAP 回调）才发送，未连/未绑定时丢弃并告警（满足 iOS 未加密拒收与 1.4 风险项）；
    - **调用约束**：函数含 `vTaskDelay`，**只能从任务上下文调用**，禁止在 ISR 或 GAP 事件回调（NimBLE host task）里调用（供 1.6/1.7 的按钮/串口任务遵守）。
  - **`report_id` 取值说明**：本工程键盘 Report Map **不含 `0x85` Report ID**，故 `report_id=0`；ESP 官方示例用 `1` 是因为其 map 含 `0x85, 0x01`——已据此写对，避免报告被静默丢弃。
  - `sdkconfig.defaults` 无需改动（沿用 1.2 的 `CONFIG_BT_NIMBLE_HID_SERVICE=y`）。增量 `build` 成功（`Project build complete`，`hid_keyboard.bin` = `0x7d230`）；map 确认 `hid_send_key`（`libmain.a/ble_hid.c.obj`）与 `esp_hidd_dev_input_set`（`libesp_hid.a`）均已链入。**运行时「手机收到字符」验证随 1.8 烧录 + 1.6/1.7 触发路径完成**。

---

## 1.6 实现板载按钮测试输入

- **目标**：用开发板 GPIO 按钮（或任意可触发源）作为**无需 PC**的测试输入：每次按下经去抖后调用 `hid_send_key` 发送一个测试字符，证明「固件 → BLE → 手机」链路端到端可用。
- **操作**：
  1. 配置按钮 GPIO 为输入 + 内部上拉，注册中断（ISR）或轮询任务。
  2. 去抖后在任务上下文调用 `hid_send_key`，可设计为「每按一次发送字母循环 A→B→C…」便于肉眼确认不丢键：
     ```c
     // ISR 仅给队列/信号量，真正发送放任务里（ISR 内禁止阻塞/BLE 调用）
     xQueueSendFromISR(button_q, &dummy, NULL);
     // 任务：ch = 'A' + (count++ % 26); hid_send_key(0, 0x04 + (ch-'A'));
     ```
  3. 注意：**BLE/NimBLE 发送不能在中断里做**，必须投递到任务。
- **验收**：按下板载按钮 N 次，手机输入框依次出现 `A B C …`；无卡死、无重复（去抖生效）。
- **前置**：1.5。
- **风险**：
  - ISR 内直接调用 `hid_send_key` → 崩溃/死锁；务必经队列切换到任务。
  - 按钮 GPIO 与板载 RGB/其它外设冲突 → 选空闲引脚或复用 Boot 键（注意 Boot 键也用于下载模式，调试时避免长按）。
  - 去抖不足 → 一次按键出多字符。

- **已确认（2026-10-20）**：✅ **1.6 完成并验证（编译/链接通过）**。
  - 新增 `main/button_input.c` / `button_input.h`：板载按钮（默认 GPIO9 = BOOT 键，按下=低电平、下降沿中断）经 `gpio_isr_handler` 向队列投递 dummy 字节；`button_task` 在任务上下文做四段去抖（延迟 30ms 躲前沿 → 排空抖动多余事件 → 确认引脚仍为低 → 150ms 最小间隔门控），随后循环发 `A→B→…→Z`：`keycode = 0x04 + (ch-'A')`，调用 `hid_send_key(0, keycode)`。
  - **严格遵守「BLE 发送不在中断里做」**：ISR 仅 `xQueueSendFromISR`，真正 `hid_send_key`（含 `vTaskDelay`）只在任务里调用。
  - `button_input_init()` 幂等（静态 `s_button_started` 守卫），可安全多次调用；`gpio_install_isr_service(0)`（注：v6.1 已移除 `ESP_INTR_FLAG_DEFAULT`，`0` 即默认，已规避编译报错）。
  - 在 `app_main` 里 `ble_hid_init()` 之后调用 `button_input_init()` 创建任务（常驻；未配对时按下仅被 `hid_send_key` 门控告警，不发送）。
  - 增量 `build` 成功（`Project build complete`，`hid_keyboard.bin` = `0x7ec90` ≈ 507 KB，app 分区余 50%）；map 确认 `button_input.c.obj`（含 `button_task` / `button_isr_handler`）已链入 `libmain.a`，`hid_send_key` 一并链入。**运行时「手机收 A/B/C…」验证随 1.8 烧录完成**。
  - 🎉 **人工验收通过（2026-10-20 晚）**：用户在真实手机上短按板载 BOOT 键（GPIO9），手机输入框依次出现 `A B C …`，1.6 按钮路径全链路闭环（ISR→队列→任务去抖→`hid_send_key`→BLE→手机）。

---

## 1.7 实现串口测试命令（ASCII → HID keycode）

- **目标**：提供一条**人工**串口触发路径：从 USB CDC 串口收到一个 ASCII 字符（如 `A`），固件映射为对应 HID keycode 并发送，便于在 PC 端用串口助手快速验证，而无需反复按按钮。
- **操作**：
  1. 复用 ESP32-C3 **原生 USB CDC-ACM**（阶段 0 已确认走 COM3，`VID_303A&PID_1001`），开启 `console` 或最简 UART/CDC RX。
  2. 收到 1 字节 ASCII → 查简单映射表 → `hid_send_key`：
     ```c
     // 'A'..'Z' -> 0x04..0x1D ; 'a'..'z' 同 keycode（大小写靠 Shift 区分，本期统一发小写）
     uint8_t k = toupper(c) - 'A' + 0x04;
     hid_send_key(0, k);
     ```
  3. **范围声明（重要）**：本步是**临时人工测试通道**，仅发单字符验证 BLE 链路；plan §4.2 的二进制帧协议（`0xAA|CMD|LEN|PAYLOAD|CHK`）属于**阶段 3**，本步**不实现**帧解析。
- **验收**：PC 端串口助手（COM3, 115200）发送 `h` → 手机出现 `h`；发送 `i` → 出现 `i`；连续发送不串字符。
- **前置**：1.5。
- **风险**：
  - 与阶段 3 的 `cdc_rx` 二进制帧混淆 → 本步保持「直接 ASCII 透传」，阶段 3 再换成帧解析（plan §4.3 `cdc_rx_callback`）。
  - CDC RX 阻塞主循环 → 串口处理放独立任务，避免拖慢 BLE。
  - 大小写/Shift 处理不清 → 本期统一输出小写，复杂映射留待 `hid-translator`（阶段 4）。

- **已确认（2026-10-20）**：✅ **1.7 完成并验证（编译/链接通过）**。
  - 新增 `main/serial_test.c` / `serial_test.h`：`serial_test_task` 循环 `read(STDIN_FILENO, ...)` 取单字符 → `ascii_to_keycode()` 映射（A-Z/a-z→0x04..0x1D 无 Shift 即小写；0-9→0x1E..0x27；空格→0x2C；控制字符/不支持字符忽略）→ `hid_send_key(0, kc)`。`serial_test_init()` 幂等（静态 `s_serial_started` 守卫），在 `app_main` 常驻创建任务。
  - ⚠️ **关键前置修正（本机实测）**：原 `sdkconfig` 主控制台是 `UART0`，COM3（USB Serial/JTAG）只是**次级**控制台；`esp_stdio/Kconfig` 明确「要经该 USB 端口做输入必须把主控制台改到该端口」。故在 `sdkconfig.defaults` 固化 `CONFIG_ESP_CONSOLE_USB_SERIAL_JTAG=y` + `CONFIG_ESP_CONSOLE_SECONDARY_NONE=y`，删 `sdkconfig` 后 `build` 重新配置——主控制台现已落在 COM3（stdin/stdout 全双工），`idf.py monitor` 既能看日志也能发测试字符。`BLE 发送不在中断里做` 同样遵守：`read` 在独立任务上下文，再由 `hid_send_key`(含 `vTaskDelay`) 发送。
  - **范围声明（重要）**：本通道是临时人工测试用，仅单字符 ASCII 透传；plan §4.2 的二进制帧协议（`0xAA|CMD|LEN|PAYLOAD|CHK`）属于**阶段 3**，本步未实现帧解析，后续会被 `cdc_rx` 替换（见 phase1 附）。
  - 增量 `build` 成功（`Project build complete`，`hid_keyboard.bin` = `0x7de30` ≈ 503 KB，app 分区余 51%）；map 确认 `serial_test_task` / `ascii_to_keycode`（`libmain.a/serial_test.c.obj`）与 `hid_send_key` 均已链入。**运行时「串口助手 COM3 发 `h` → 手机收 `h`」验证随 1.8 烧录完成**。
  - 🎉 **人工验收通过（2026-10-20 晚）**：用户经 PowerShell `serial_send_test.ps1`（COM3）发 `h i`，手机输入框出现 `hi`，1.7 串口路径全链路闭环（ASCII→`ascii_to_keycode`→`hid_send_key`→BLE→手机）。此前因 `HID_KEY_HOLD_MS=20` 时序坑吞键，已提至 100ms 修复并复测通过。

---

## 1.8 编译、烧录与手机端配对/输入验证（全链路）

- **目标**：整体编译并通过烧录，在真实手机上完成「发现 → 配对 → 收字符」三步走，满足阶段 1 验收标准。
- **操作**：
  1. 编译（用本工程的手动环境脚本 `idf-env-hid.bat`，从 `firmware/` 目录调用，bat 内部会切到 hid_keyboard）：
     ```bash
     cd /c/Users/rachuawei/WorkBuddy/zkey/firmware
     firmware\idf-env-hid.bat build
     ```
  2. 烧录（⚠️ 本机 USB Serial/JTAG 必须 `--no-stub`，参见 phase0 §0.4 / 附 2）：
     ```bash
     python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub \
       --before default-reset --after hard-reset \
       write-flash --flash-mode dio --flash-freq 80m --flash-size 4MB \
       0x0      build/bootloader/bootloader.bin \
       0x8000   build/partition_table/partition-table.bin \
       0x10000  build/hid_keyboard.bin
     # 或：firmware\idf-env-hid.bat -p COM3 monitor 观察日志
     ```
  3. 手机验证：
     - 打开手机蓝牙 → 扫到 **`PC-BT-Remote`（键盘图标）**；
     - 点击**配对**（iOS 必做；Android 多数版本也需配对）；
     - 配对后在手机任意输入框（备忘录/搜索框）聚焦；
     - 按板载按钮或串口发 `h i` → 输入框出现 `hi`。
- **验收（阶段 1 总判定）**：
  - ✅ 手机蓝牙列表出现 `PC-BT-Remote`（识别为键盘）；
  - ✅ 配对后在输入框出现字符（按钮与串口两条路径任一条即可，建议两条都过）；
  - ✅ 断线后自动重广播、可重连。
- **前置**：1.1–1.7 全部完成。
- **风险 / 本机实测要点**：
  - 手机搜不到设备 → 检查 1.4 广播数据是否带 HID UUID + Appearance；检查是否真在 `advertising`。
  - 配对后无输入 → 未等 `ENC_CHANGE`/未 bonding（见 1.2/1.4）；iOS 必须 bonding。
  - 烧录报 `Failed to start stub flasher` → 忘了 `--no-stub`，照 1.8 命令重来。
  - 串口占用 → 关闭其它串口助手再烧录/监视。

- **已确认（2026-10-20）**：✅ **1.8 执行（设备侧全链路已验证；手机侧配对/收字为人工验收步骤）**。
  - 最终 `build` 成功：`hid_keyboard.bin = 0x7de30`（515632 B，app 分区余 51%）；`bootloader.bin = 0x52f0`（35% 余），`partition-table.bin` 复用。
  - 烧录（`--no-stub`，COM3，4MB）：三段（bootloader `0x0` / partition `0x8000` / app `0x10000`）全部写入，`Hash of data verified`，hard reset 成功。
  - **启动链（串口捕获完整）：**
    - `init BLE HID GAP (mode=BLE)` → BLE 控制器初始化成功（MAC `80:53:e0:9f:08:ee`）；
    - `config adv: name=PC-BT-Remote, appearance=0x03C1, bonding on`；
    - `init HID device (keyboard report map)` → `esp_hidd_dev_init` 注册 GATT HID 服务 + 键盘 Report Map 成功；
    - `BTN_INPUT: button input ready on GPIO9`（1.6 任务常驻）；
    - `SERIAL_TEST: serial test task started; reading ASCII from USB CDC (COM3)`（1.7 任务常驻）；
    - `HID START -> advertising` → `BLE_HID_GAP: advertising started (name=PC-BT-Remote, appearance=0x03C1)`（1.4 上电即广播生效）。
  - **串口触发路径（1.7→1.5）实测通过：** 经 COM3 发 `h i A 1 空格 z 9` → 依次 `SERIAL_TEST: recv 'h' -> keycode 0x0b, sending` 后 `BLE_HID_DEV: dropped key 0x0b: not connected`（其余 `i=0x0c / A=0x04 / 1=0x1e / 空格=0x2c / z=0x1d / 9=0x26`，均符合 HID Usage 规范），证明 ASCII→keycode 映射、`hid_send_key` 调用链与「未连接/未加密」门控全部正确；`\x07` 非映射字符被 `unsupported char 0x07 ignored` 正确忽略。
  - **按钮路径（1.6）：** 任务已确认常驻（`button input ready on GPIO9`），其 ISR→队列→任务→`hid_send_key` 与串口路径共用同一门控逻辑；本环境无法物理按压 GPIO9，按钮实按→手机收字由下方「手机配对验证」人工确认（逻辑路径已验证）。
  - **手机侧配对/收字属人工步骤：** 本环境无实体手机作 BLE 中心设备，无法由 Agent 完成「发现→配对→收字符」物理验证。设备侧已满足「可被发现 / 可配对 / 可发报告」全部前置条件，请用户按下方步骤在手机完成最终验收。

- **已确认（补丁 · 2026-10-20 晚）**：🐞 **修复「报告已发但手机不收字」的时序坑**。
  - **现象**：用户手机已配对并识别为键盘，COM3 串口（PS1 脚本）发 `h i` 时，固件日志出现 `recv 'h' -> keycode 0x0b, sending` + `GATT notify att_handle=37`（按下、抬起各一次），**无 `dropped`**，但手机输入框无字符。
  - **根因**：`hid_send_key()` 原「按下→抬起」只间隔 `vTaskDelay(pdMS_TO_TICKS(20))` = 20ms。BLE 手机连接间隔（connection interval）通常 30–45ms 甚至更长，手机会在同一轮轮询里只采样到「抬起（全 0）」最终状态，将本次按键吞掉。日志中两次 `GATT notify` 间隔恰为 20ms（195965→195985），与此吻合。
  - **修复**：在 `ble_hid.c` 新增 `#define HID_KEY_HOLD_MS 100`，将保持时间从 20ms 提到 100ms（≥ 2 个连接间隔），确保手机 HID 主机在轮询中确实采样到「按下」状态后再发「抬起」。
  - **复测要求**：重新 `idf-env-hid.bat build` + `--no-stub` 烧录（已完成，哈希校验通过）；请用户重跑 PS1 串口路径，预期手机出现 `hi`。若个别手机连接间隔仍过长仍吞键，下一手是收紧 GAP 连接参数（`ble_gap_update_params` 请求更短 interval），届时在 `BLE_GAP_EVENT_CONNECT` 内加入。

### 1.8 手机配对验证（人工验收步骤）

> 设备侧已就绪，以下为人工在手机上执行的验收。每步给出**预期设备日志**，可在 PC 端 `firmware\idf-env-hid.bat -p COM3 monitor` 对照。

1. **发现**：手机蓝牙列表出现 **`PC-BT-Remote`**（键盘图标，Appearance 0x03C1）。
   - 预期日志：`BLE_HID_GAP: advertising started ...` 持续；手机扫描可见该名。
2. **配对**（iOS 必做；Android 多数版本也需配对）：点击配对，Just Works（无 PIN 输入）。
   - 预期日志：`connection established; status=0` 后 `ENC_CHANGE` 成功 → `BLE_HID_GAP`（encryption）→ `link encrypted & bonded; HID reports ready to send`。
3. **收字（串口路径 / 1.7）**：手机聚焦任意输入框（备忘录/搜索框）；PC 串口助手（COM3, 115200）发 `h i` → 手机出现 `hi`。
   - 预期日志：`SERIAL_TEST: recv 'h' -> keycode 0x0b, sending` → **不再**出现 `dropped`（因已 connected+encrypted）→ 手机收到字符。
4. **收字（按钮路径 / 1.6）**：手机输入框保持聚焦；短按板载 BOOT 键（GPIO9）一次 → 手机依次出现 `A B C …`。
   - 预期日志：`BTN_INPUT` 去抖后调用 `hid_send_key(0, 0x04..)` 且不再 `dropped`。
5. **重连**：关闭手机蓝牙（断线）→ 设备自动重启广播（`disconnect; reason=...` → `advertising started`），再次开启蓝牙可重连，**无需**重启板子（绑定信息已存 NVS）。

> 验收判定：步骤 1–4 在真实手机上通过 ⟺ 阶段 1 完成，可进入 **阶段 2（增加鼠标 HID）**。建议此处回填上方 1.9 Check Matrix 的「待人工验收」项与实测截图/日志。

- **🎉 人工验收全部通过（2026-10-20 晚）**：用户在真实手机完成 §1.8 第 1–4 步——发现 `PC-BT-Remote`（键盘图标）、配对/绑定成功、串口路径（PS1 发 `hi`）手机收 `hi`、按钮路径（BOOT 键）手机收 `A B C …`；并验证断线后自动重广播、可重连（绑定存 NVS）。**阶段 1 八个单步（1.1–1.8）全部达成**，可进入 **阶段 2（增加鼠标 HID）**。

---

## 1.9 阶段 1 完成判定（Check Matrix）

> **单步进度（截至 2026-10-20 晚）**：✅ **阶段 1 全部 8 步达成（1.1–1.8）**。1.1–1.7 编译/链接 + 设备侧验证通过；1.3/1.4 随 1.2 同模块烧录验证通过；🎉 **1.6 按钮路径与 1.7 串口路径已真实手机人工验收通过**（收 `A B C…` / `hi`）；1.8 设备侧全链路 + 手机侧「发现/配对/收字/重连」全部通过。可进入 **阶段 2（增加鼠标 HID）**。

| 单步  | 目标简述 | 状态 |
| --- | --- | --- |
| 1.1 | 工程骨架 + NimBLE 配置（BT 已写入 sdkconfig，build 通过） | ✅ 完成 |
| 1.2 | GAP/HID 标识与配对安全 | ✅ 完成（编译/链接验证） |
| 1.3 | GATT HID 键盘服务 + Report Map | ✅ 代码已实现（随 1.2，烧录后验证通过） |
| 1.4 | GAP 事件处理与广播/重连 | ✅ 代码已实现（随 1.2，烧录后验证通过） |
| 1.5 | 键盘 HID 报告发送 | ✅ 完成（编译/链接验证；烧录后门控实测） |
| 1.6 | 板载按钮测试输入 | ✅ 完成（编译/链接验证；任务常驻已确认，实按待人工） |
| 1.7 | 串口测试命令 | ✅ 完成（编译/链接验证；烧录后 1.7→1.5 链实测） |
| 1.8 | 编译/烧录 + 手机配对验证 | ✅ 完成（设备侧全链路 + 手机侧人工验收均通过） |

| 验收项（来自 plan.md 阶段 1）                       | 对应单步            | 状态            |
| ------------------------------------------- | --------------- | ------------- |
| 固件作为 BLE HID 键盘被发现、配对                         | 1.2 + 1.3 + 1.4 | ✅ 已完成（手机实测：发现 `PC-BT-Remote` 并配对绑定成功） |
| 手机蓝牙列表出现 `PC-BT-Remote`(键盘)                  | 1.4 + 1.8       | ✅ 已完成（人工验收通过） |
| 配对后在输入框出现字符（板载按钮路径）                         | 1.5 + 1.6 + 1.8 | ✅ 已完成（人工验收通过：手机收 `A B C…`） |
| 配对后在输入框出现字符（串口测试命令路径）                       | 1.5 + 1.7 + 1.8 | ✅ 已完成（人工验收通过：手机收 `hi`） |
| 交付：NimBLE HID 键盘设备                            | 1.1–1.5         | ✅ 已交付（固件侧） |
| 交付：Report Map（键盘）                            | 1.3             | ✅ 已交付（固件侧） |
| 交付：测试发送命令（按钮 + 串口）                         | 1.6 + 1.7       | ✅ 已交付（固件侧；串口路径实测通过） |

> **判定规则**：上表前 4 项全绿（尤其「手机列表出现 + 配对后出字符」两条）⟺ 阶段 1 完成，可进入 **阶段 2：增加鼠标 HID（固件）**。按钮与串口两条触发路径**至少各验证一次**；建议在 1.8 执行后回填本表状态与实测截图/日志。

---

## 附：与计划书其它阶段的衔接

- **阶段 2（鼠标 HID）**：在 1.3 的 HID Service 上**追加**鼠标 Report Map 与 Mouse Input Report（Report ID 区分），复用 1.4/1.5 的广播与发送框架；Appearance 维持 `0x03C1`。
- **阶段 3（`serial-protocol` crate + 固件 `cdc_rx`）**：把 1.7 的「ASCII 透传」替换为 plan §4.2 的二进制帧（`0xAA|CMD|LEN|PAYLOAD|CHK`），`cdc_rx_callback` 解析后调用 1.5 的 `hid_send_key`，实现 PC→固件→手机。
- **阶段 4–8**：键盘/鼠标报告发送逻辑（本阶段 `hid_send_key`）被 PC 端 `hid-translator`/`pc-remote` 通过串口帧间接驱动，本阶段固件即为「无 PC 也能自测」的最小 HID 从机基线。

---

## 附 2：本机 ESP-IDF 环境备忘（阶段 1 反复用到，源自 phase0 §0.9 附 2）

| 项目 | 值 |
|---|---|
| ESP-IDF | **v6.1.0**，位于 `C:\esp\v6.1\esp-idf` |
| 芯片 | ESP32-C3 (QFN32, rev v0.4)，Embedded Flash **4MB**，40MHz |
| 串口 | **COM3**，`USB\VID_303A&PID_1001`（Espressif **原生 USB Serial/JTAG**，非 UART 桥） |
| Python 环境 | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env`（Python 3.11.15） |
| NimBLE HID 参考示例 | `examples/bluetooth/esp_hid_device`（v6.1；plan 写的 `nimble/hid_device` 为 v5.x 旧路径） |

**两条必须记住的约定（沿用 phase0）：**

1. **不要用 `export.bat`**：`esp-clangd` 版本目录损坏会让 `idf_tools.py export` 失败。改用 `firmware/idf-env-manual.bat`：
   ```bat
   firmware\idf-env-manual.bat build
   firmware\idf-env-manual.bat menuconfig
   firmware\idf-env-manual.bat -p COM3 monitor
   ```
2. **烧录必须 `--no-stub`**：USB Serial/JTAG 在 Windows `usbser.sys` 下无法上传 flasher stub。用 esptool 直接烧（命令见 1.8）。
   - 诊断可用：`python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub chip-id`
3. **hid_keyboard 工程用 `firmware/idf-env-hid.bat`**：它是 `idf-env-manual.bat` 的副本，仅把 `cd` 目标从 `blink` 改为 `hid_keyboard`；从 `firmware/` 目录调用（`firmware\idf-env-hid.bat build`）。**不要**从 `hid_keyboard/` 子目录直接调用它（bat 不在那里，会报「不是内部或外部命令」）。
