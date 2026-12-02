# 阶段 2：增加鼠标 HID（固件）· 单步分解（phase2）

> 来源：`docs/plan.md` 第 6 节「阶段 2：增加鼠标 HID（固件）」
> 版本：v1.0　|　日期：2026-10-21
> 说明：本文件将「阶段 2」拆解为 **7 个可独立验证的单步**。每一步给出目标、具体操作、验收命令、前置依赖与本机实测要点，便于逐条执行、逐条打勾。
> 前置：阶段 1 全部 8 步已完成（手机已能发现 `PC-BT-Remote`（键盘）、配对并在输入框收到字符）。

---

## 2.0 总览

阶段 1 的固件是**纯键盘** BLE HID 设备（单一 Report Map、无 Report ID、`hid_send_key()` 已实测通过）。阶段 2 要把它升级为**键鼠组合设备**：同一份 Report Map 里同时描述键盘与鼠标，并实现鼠标报告发送与测试触发路径，使手机光标能随指令移动、点击生效。

本阶段的**核心风险是 Report Map 结构变化**（引入 Report ID、增加鼠标报告），它会同时影响：

1. 阶段 1 已验证的键盘发送路径（必须同步适配，且要做回归）；
2. 手机端缓存的 GATT/HOGP 数据库（改 Report Map 后**必须在手机上「忘记设备」重新配对**）。

| 单步  | 一句话目标                                    | 关键验收                                        | 技术栈          |
| --- | --------------------------------------- | ------------------------------------------- | ------------ |
| 2.1 | 设计「键盘+鼠标」组合 Report Map（引入 Report ID）     | `esp_hidd_dev_init` 成功，解析出键盘(RID=1)/鼠标(RID=2) 两项输入报告 | NimBLE/GATT  |
| 2.2 | 键盘发送适配 Report ID（`hid_send_key` 回归）      | 串口发 `hi` → 手机仍出 `hi`                        | NimBLE/GATT  |
| 2.3 | 实现 `hid_send_mouse()`（移动 / 按键 / 滚轮）      | 调用后手机光标移动、点击生效                              | NimBLE/GATT  |
| 2.4 | 串口测试命令扩展（`\` 转义鼠标命令）                    | 发 `\d\d\d` / `\l` → 日志出现鼠标报告                 | UART/CDC     |
| 2.5 | 编译、烧录 + 设备侧验证（含 Report ID 前缀 A/B）        | build 通过、烧录 hash 校验通过、日志无 `dropped`           | 全链路（设备侧）     |
| 2.6 | 手机端人工验收（鼠标 + 键盘回归 + 重连）                 | 光标随指令移动；左键点击生效；键盘仍可输入                       | 全链路（手机侧）     |
| 2.7 | 阶段 2 完成判定（Check Matrix）                  | 上表 + plan 验收项全绿                              | —            |

> 验收汇总：本阶段全部完成 ⟺ 计划书「验收汇总表」阶段 2 标准满足——**手机光标随测试指令移动；左键点击生效**（同时键盘不得回归失败）。

---

## 2.1 设计「键盘 + 鼠标」组合 Report Map（引入 Report ID）

- **目标**：把 1.3 的「仅键盘」Report Map 换成「键盘(Report ID=1) + 鼠标(Report ID=2)」的**单一组合 Report Map**，确定报告字节布局与 `esp_hidd_dev_input_set(map_index, report_id, ...)` 的取值，为鼠标发送与键盘适配打底。
- **关键设计结论（已结合 ESP-IDF v6.1 源码实证，务必遵守）**：
  1. **必须引入 Report ID（`0x85`）**。原因：`nimble_hidd_dev_input_set()` 内部用 `find_report(id, INPUT, &mode)`（见 `components/esp_hid/src/nimble_hidd.c`）**按 report_id 全库检索、完全不看 map_index**——若键盘与鼠标都用 report_id=0，鼠标报告会误投到键盘 Report 特征上被静默错发。
  2. **采用单一组合 Report Map（`report_maps_len = 1`，`map_index = 0`）**，而不是拆成两个 report map。原因：esp_hid 会为每个 report map 注册一个独立 HID Service（`create_hid_db(device_index)`），手机端对「一个设备两个 HID Service」的兼容性明显差于「一个 HID Service 多个 Report」；且拆开后 `find_report` 仍只看 ID，Report ID 依旧不可省。
  3. **esp_hid 的解析器支持「一个 Map 内多个 Application Collection」**：`esp_hid_parse_report_map()` 在 `PARSE_WAIT_END_COLLECTION` 分支靠「Report ID 变化 / Collection 结束」切分报告（`components/esp_hid/src/esp_hid_common.c`），键盘 Collection 与鼠标 Collection 各带一个 `0x85` 即可被解析成两个独立报告项。
  4. **容量足够**：`REPORT_MAP_SIZE = 512`（组合 map 约 100 字节，远够）；`MAX_REPORTS = CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS`，v6.1 **默认 3**，恰好容纳本报告表的 3 个 report-mode 项（键盘输入 / 键盘 LED 输出 / 鼠标输入）。⚠️ 后续 plan §4.2 的 `CONSUMER`(0x06) 报告要加进来时，必须把该值改到 ≥4。
  5. **⚠️ Report ID 前缀的歧义（本阶段最大不确定点）**：按 USB HID / HOGP 规范，Map 里声明了 Report ID 后，**报告数据首字节必须是该 Report ID**；但官方示例 `examples/bluetooth/esp_hid_device` 的 `keyboardReportMap[]` 声明了 `0x85, 0x01` 却发送不带前缀的 8 字节。两种做法在本机均未实测。故本阶段用**编译期宏做 A/B**（见 2.5）：默认 `HID_REPORT_ID_PREFIX = 1`（带前缀，符合规范），若手机无反应则翻 `0` 重测。
- **操作**：
  1. 修改 `main/ble_hid.c`，用下列组合 Report Map 替换原 `keyboard_report_map[]`：
     ```c
     static const uint8_t hid_combo_report_map[] = {
         /* ---------- 键盘 (Report ID = 1) ---------- */
         0x05, 0x01,        // Usage Page (Generic Desktop)
         0x09, 0x06,        // Usage (Keyboard)
         0xA1, 0x01,        // Collection (Application)
         0x85, 0x01,        //   Report ID (1)
         0x05, 0x07,        //   Usage Page (Key Codes)
         0x19, 0xE0,        //   Usage Min (224)
         0x29, 0xE7,        //   Usage Max (231)
         0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08,
         0x81, 0x02,        //   Input (Data,Var,Abs)  modifier
         0x95, 0x01, 0x75, 0x08,
         0x81, 0x03,        //   Input (Const)         reserved
         0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05,
         0x91, 0x02,        //   Output (LEDs)
         0x95, 0x01, 0x75, 0x03, 0x91, 0x03,   //   Output (Const)
         0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
         0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
         0x81, 0x00,        //   Input (Data,Array)   6 keycodes
         0xC0,              // End Collection

         /* ---------- 鼠标 (Report ID = 2) ---------- */
         0x05, 0x01,        // Usage Page (Generic Desktop)
         0x09, 0x02,        // Usage (Mouse)
         0xA1, 0x01,        // Collection (Application)
         0x85, 0x02,        //   Report ID (2)
         0x09, 0x01,        //   Usage (Pointer)
         0xA1, 0x00,        //   Collection (Physical)
         0x05, 0x09,        //     Usage Page (Button)
         0x19, 0x01, 0x29, 0x03,             //     Button 1..3
         0x15, 0x00, 0x25, 0x01,
         0x95, 0x03, 0x75, 0x01,
         0x81, 0x02,        //     Input (Data,Var,Abs) buttons
         0x95, 0x01, 0x75, 0x05,
         0x81, 0x03,        //     Input (Const)        padding
         0x05, 0x01,        //     Usage Page (Generic Desktop)
         0x09, 0x30,        //     Usage (X)
         0x09, 0x31,        //     Usage (Y)
         0x09, 0x38,        //     Usage (Wheel)
         0x15, 0x81, 0x25, 0x7F,             //     -127 .. 127
         0x75, 0x08, 0x95, 0x03,
         0x81, 0x06,        //     Input (Data,Var,Rel) X/Y/Wheel
         0xC0,              //   End Collection (Physical)
         0xC0               // End Collection (Application)
     };
     ```
  2. 定义报告常量（供 2.2 / 2.3 使用）：
     ```c
     #define HID_RPT_ID_KEYBOARD   1
     #define HID_RPT_ID_MOUSE      2
     #define HID_MAP_INDEX         0        /* 单一组合 report map，恒为 0 */
     #define KEYBOARD_REPORT_LEN   8       /* modifier + reserved + 6 keycodes（不含 Report ID 前缀） */
     #define MOUSE_REPORT_LEN      4       /* buttons + dx + dy + wheel（不含 Report ID 前缀） */
     #define HID_REPORT_ID_PREFIX  1       /* 1=报告首字节带 Report ID（规范做法）；0=不带（A/B 用，见 2.5） */
     ```
  3. 在 `ble_hid_init()` 成功返回后加一行**解析结果日志**（强烈建议，便于 2.5 实证），打印每个报告的 `report_id / type / value_len`。可从 `ble_hid_gap.c`/`ble_hid.c` 侧无法直接拿到 esp_hid 内部结构，简化做法：用 `esp_hid_parse_report_map()` 临时解析一次并打印 `rmap->reports_len` 与 `rmap->reports[i]` 三元组，用完 `free`。
  4. `hid_config` 无需改结构（`report_maps_len` 仍为 1），只换 `.data/.len` 指向组合 map。
- **验收**：
  - `idf-env-hid.bat build` 通过；
  - `monitor` **不出现** `hid_parse_report_map[0](...) failed` / `Report map too large` / `Too many report-mode reports`；
  - 解析日志出现 3 个 report-mode 项：键盘 INPUT(id=1,len=8)、键盘 OUTPUT(id=1,len=1)、鼠标 INPUT(id=2,len=4)（另有 boot 项属正常，boot 项由栈自动注册）；
  - 手机端 BLE 调试 App（nRF Connect）可发现并读出 Report Map，长度等于组合 map 长度。
- **前置**：阶段 1 全部完成（尤其 1.3 Report Map 与 1.5 发送链路）。
- **风险 / 本机要点**：
  - ⚠️ **Report Map 一改，手机端必须「忘记此设备」重新配对**（手机缓存了旧 GATT DB 与 Report Map，否则表现为「连上但键鼠都没反应」）。设备侧 NVS 里的旧绑定不必手动清，重配对时 `BLE_GAP_EVENT_REPEAT_PAIRING` 会自动删旧绑新（1.2 已实现）。
  - Report Map 任一字段写错（尤其 `0x85` 缺失、Report Count/Size 不整字节）→ `esp_hid_parse_report_map` 返回 NULL → `esp_hidd_dev_init` 直接失败。
  - 两个 Collection 的 Usage Page/Usage 必须各自在 `A1 01` **之前**声明（Generic Desktop + Keyboard / Mouse），否则解析器在 `PARSE_WAIT_USAGE_PAGE` 阶段报错。
  - Appearance 仍保持 `0x03C1`（键盘）；esp_hid 由 map 推导的 appearance 在有 keyboard 位时也为 `0x03C1`，一致。若手机只认键盘、忽略鼠标报告，再考虑改 `0x03C0`(Generic HID) 作为兜底试验（非首选）。
- **已确认（2026-10-21 · 设备侧）**：✅ **2.1 完成并验证**。
  - `main/ble_hid.c` 已换成 `hid_combo_report_map[]`（**119 字节**），`hid_config.report_maps_len` 仍为 1（`map_index=0`），键盘 `0x85,0x01` / 鼠标 `0x85,0x02`。
  - 新增常量：`HID_RPT_ID_KEYBOARD=1` / `HID_RPT_ID_MOUSE=2` / `HID_MAP_INDEX=0` / `KEYBOARD_REPORT_LEN=8` / `MOUSE_REPORT_LEN=4` / `HID_BTN_LEFT|RIGHT|MIDDLE`（写在 `ble_hid.h`）。
  - 新增 `ble_hid_dump_report_map()`（自检：再解析一次 map 并打印报告项），上电自动打印一次，也可随时用串口命令 `\i` 触发。
  - **实测自检输出**（`\i` / 上电日志）：`report map self-check: bytes=119, reports=6, appearance=0x03C1`，其中
    `report[0] id=1 IN REPORT len=8`（键盘输入）、`report[2] id=1 OUT REPORT len=1`（LED 输出）、**`report[4] id=2 IN REPORT len=4`（鼠标输入，usage=2=MOUSE）**，其余 3 项为 BOOT 模式项（栈自动注册）。
    ⟹ 键鼠两个输入报告均被正确识别、Report ID 无冲突；3 个 report-mode 项**恰好等于 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS` 默认值 3**，未触发截断。
  - `build` 成功（`hid_keyboard.bin = 0x7eab0`，app 分区余 51%）；`esp_hidd_dev_init` 未报 parse 失败。
- **状态**：✅ 完成（设备侧）

---

## 2.2 键盘发送适配 Report ID（`hid_send_key` 回归）

- **目标**：把 1.5 的 `hid_send_key()` 从「report_id=0、8 字节」改为「report_id=1、带/不带 Report ID 前缀」，**保证阶段 1 已验证的键盘链路不回归**。
- **操作**（`main/ble_hid.c`）：
  ```c
  void hid_send_key(uint8_t modifier, uint8_t keycode)
  {
      /* 门控不变：connected && encrypted */
      ...
      uint8_t body[KEYBOARD_REPORT_LEN] = { modifier, 0x00, keycode, 0,0,0,0,0 };
      uint8_t report[1 + KEYBOARD_REPORT_LEN];
      size_t  len = hid_pack_report(report, HID_RPT_ID_KEYBOARD, body, KEYBOARD_REPORT_LEN);

      /* 1) 按下 */
      esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX, HID_RPT_ID_KEYBOARD, report, len);
      vTaskDelay(pdMS_TO_TICKS(HID_KEY_HOLD_MS));      /* 100ms，勿改小（phase1 时序坑） */

      /* 2) 抬起：body 全 0 —— 注意 Report ID 字节必须保留！ */
      memset(body, 0, sizeof(body));
      len = hid_pack_report(report, HID_RPT_ID_KEYBOARD, body, KEYBOARD_REPORT_LEN);
      esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX, HID_RPT_ID_KEYBOARD, report, len);
  }

  /* 统一处理「Report ID 前缀」的 A/B 开关，避免 2.2/2.3 两处各写一遍 */
  static size_t hid_pack_report(uint8_t *out, uint8_t report_id,
                                const uint8_t *body, size_t body_len)
  {
  #if HID_REPORT_ID_PREFIX
      out[0] = report_id;
      memcpy(&out[1], body, body_len);
      return body_len + 1;
  #else
      memcpy(out, body, body_len);
      (void)report_id;
      return body_len;
  #endif
  }
  ```
  要点：
  1. **`esp_hidd_dev_input_set` 的第 3 参数 `report_id` 由 `0` 改为 `1`**（键盘），`map_index` 保持 `0`；
  2. 带前缀时**「抬起」报告也要带 `0x01`**，只是后面 8 字节全 0（漏了会被手机当成 Report ID=0 的未知报告丢弃 → 表现「按下后键不释放 / 重复输入」）；
  3. `HID_KEY_HOLD_MS` 维持 **100**（阶段 1 的吞键修复，勿改小）。
- **验收**：串口（COM3）发 `hi` → 手机输入框出现 `hi`；`monitor` 无 `dropped`、无 notify 失败。此为**键盘回归判定**，须在 2.5/2.6 各跑一次。
- **前置**：2.1。
- **风险**：
  - 只改 send 的 report_id、忘了改 Report Map（或反之）→ 两者不一致，报告被丢弃且**无报错**，只能靠手机实测发现。改动后先核对 `HID_RPT_ID_KEYBOARD` 与 map 里的 `0x85, 0x01` 一致。
  - 门控（connected/encrypted）与「仅任务上下文调用」两条约束不变，2.3/2.4 新增代码同样遵守。
- **已确认（2026-10-21 · 设备侧）**：✅ **2.2 代码完成**。
  - `hid_send_key()` 改为 `esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX=0, HID_RPT_ID_KEYBOARD=1, report, len)`；`len` 由 `hid_pack_report()` 统一给出（`HID_REPORT_ID_PREFIX=1` → 9 字节；`=0` → 8 字节）；**「抬起」帧 body 全 0 但保留 `0x01` 前缀**；`HID_KEY_HOLD_MS` 维持 100。
  - 门控统一收敛到 `hid_link_ready()`（键盘/鼠标共用），日志 `dropped key: not connected / not encrypted/bonded`。
  - 设备侧实测：串口发 `hi` → `recv 'h' -> keycode 0x0b, sending` + `recv 'i' -> keycode 0x0c, sending`（映射与调用链正确）。当前无手机连接，故落在 `dropped key: not connected` 门控分支（符合预期）。
  - ⏳ **手机侧回归（发 `hi` 出字）属 2.6 人工验收**，尚未执行。
- **状态**：✅ 完成（代码 + 设备侧链路；手机出字待 2.6）

---

## 2.3 实现 `hid_send_mouse()`（移动 / 按键 / 滚轮）

- **目标**：新增鼠标报告发送能力：相对位移（X/Y）、左/右/中键按下抬起、滚轮增量；复用与键盘相同的状态门控。
- **操作**（`main/ble_hid.c` + `main/ble_hid.h`）：
  1. 报告布局（不含 Report ID 前缀，共 4 字节）：
     ```
     [ buttons(1) | dx(int8) | dy(int8) | wheel(int8) ]
       buttons: bit0=左键 bit1=右键 bit2=中键（bit3..7 保留/填充，恒 0）
       dx/dy  : 相对位移，有符号（-127..127），右/下为正
       wheel  : 滚轮增量，有符号（+ 为向前/上滚）
     ```
  2. 对外 API（签名用 `int16` 与 plan §4.2 的 `MOUSE_MOVE` 帧对齐，内部钳位到 `int8`）：
     ```c
     /* 相对位移：单帧即完成，无「保持」概念，函数内不做延时 */
     esp_err_t hid_send_mouse_move(int16_t dx, int16_t dy);
     /* 点击：按下 -> 保持 HID_BTN_HOLD_MS -> 抬起；buttons 用 HID_BTN_LEFT/RIGHT/MIDDLE */
     esp_err_t hid_send_mouse_click(uint8_t button_mask);
     /* 滚轮：发一帧 wheel=delta */
     esp_err_t hid_send_mouse_wheel(int8_t delta);
     /* 底层：直接发一份完整鼠标报告（buttons 由调用方给定） */
     esp_err_t hid_send_mouse(uint8_t buttons, int16_t dx, int16_t dy, int8_t wheel);
     ```
  3. 实现要点：
     - `hid_send_mouse()` 内部 `hid_pack_report(..., HID_RPT_ID_MOUSE, body, 4)` → `esp_hidd_dev_input_set(s_hid_dev, 0, HID_RPT_ID_MOUSE, report, len)`；
     - `int16 → int8` **饱和钳位**（>127 取 127，<-127 取 -127）；本阶段不拆分多帧（阶段 3/4 由 PC 端 `hid-translator` 量化与拆分，见附 1）；
     - 点击保持时间 `HID_BTN_HOLD_MS = 100`（与键盘同理由：≥ 2 个 BLE 连接间隔，否则手机采样不到「按下」状态）；
     - **移动不加延时**：相对位移是累加量，无需「抬起」，发完立即返回；连续移动由调用方按 10–20ms 节奏连发多帧（阶段 6 的鼠标钩子会高频调用）；
     - 与 `hid_send_key` 相同的两条约束：`hid_dev_connected && hid_dev_encrypted` 门控；含 `vTaskDelay` 故**只能任务上下文调用**（点击/滚轮会阻塞，移动不会）。
  4. `main/CMakeLists.txt` 无需改（仍在 `ble_hid.c` 内）；头文件补声明与 `HID_BTN_LEFT/RIGHT/MIDDLE` 宏。
- **验收（设备侧，2.5 完成）**：调用 `hid_send_mouse_move(10,0)` → `monitor` 打印 `BLE_HID_DEV: mouse report id=2 len=4/5 buttons=0x00 dx=+10 dy=0 wheel=0`，无 `dropped`、notify 无失败。手机侧响应见 2.6。
- **前置**：2.1（2.2 可并行，但共享 `hid_pack_report`，建议先合入 2.2）。
- **风险**：
  - **移动若误加 100ms 延时** → 鼠标手感极卡（每帧 100ms）。只有「按键状态变化」需要保持，位移不需要。
  - `dx/dy` 超 `int8` 未钳位 → 位移方向翻转（补码回绕），表现为光标往反方向乱跳。
  - 鼠标报告长度写错（写成 5 或 8）→ 手机解析错位，表现为光标乱飞或无反应。
  - Android 上「鼠标指针」是否可见取决于系统版本/厂商；iOS 需走辅助触控的指针设备支持（见 2.6 风险）。
- **已确认（2026-10-21 · 设备侧）**：✅ **2.3 代码完成并跑通调用链**。
  - `main/ble_hid.c` 新增 `hid_send_mouse(buttons, dx, dy, wheel)`（底层，带 `clamp_to_i8()` 饱和钳位）+ `hid_send_mouse_move()`（**无延时**）+ `hid_send_mouse_click()`（按下→`HID_BTN_HOLD_MS=100`→抬起）+ `hid_send_mouse_wheel()`；声明见 `ble_hid.h`。
  - 发送成功时打印 `mouse report id=2 len=5 buttons=0x.. dx=.. dy=.. wheel=..`，便于对照。
  - 点击语义：按下帧 `buttons=mask` → 保持 → 释放帧 `buttons=0`；本阶段不维护并发按键位图（阶段 3 由帧协议状态位驱动，已在代码注释标注）。
- **状态**：✅ 完成（代码 + 设备侧链路；手机响应待 2.6）

---

## 2.4 串口测试命令扩展（`\` 转义鼠标命令）

- **目标**：在 1.7 的 ASCII 测试通道上扩展一组鼠标测试命令，使鼠标路径能像键盘一样用串口助手快速触发，无需 PC 端程序（阶段 3 才接二进制帧）。
- **操作**（`main/serial_test.c`）：
  1. **保持原有「单字符 → keycode」路径不变**（键盘回归入口），仅新增转义前缀 `\`（0x5C）：
     - 读到 `\` → 置位 `s_esc = true`，下一字符按**鼠标命令**解释；
     - `\` 后再读 `\` → 发送字面字符 `\`（退化为普通打字）；
     - 其余字符在 `s_esc` 时查鼠标命令表，未知命令打印 `unknown mouse cmd` 并清除 `s_esc`。
  2. 建议命令表（大小写区分，便于用小步/大步两档位移）：

     | 串口串 | 动作                     | 调用                                        |
     | --- | ---------------------- | ----------------------------------------- |
     | `\a` / `\d` / `\w` / `\s` | 左 / 右 / 上 / 下移动 10px | `hid_send_mouse_move(∓10, 0)` / `(0, ∓10)` |
     | `\A` / `\D` / `\W` / `\S` | 左 / 右 / 上 / 下移动 50px | 同上，步长 50                                  |
     | `\l` / `\r` / `\m` | 左键 / 右键 / 中键单击           | `hid_send_mouse_click(HID_BTN_LEFT/RIGHT/MIDDLE)` |
     | `\+` / `\-` | 滚轮 +1 / -1            | `hid_send_mouse_wheel(±1)`                  |
     | `\\` | 发送字面 `\`                | `hid_send_key(0, 0x31)`（`\`/`|` 键位，按键盘布局取 0x31） |
     | `\i` | **诊断**：打印 Report Map 解析结果 + `connected/encrypted` 状态 | `ble_hid_dump_report_map()` |
     | `\R` | **诊断**：重启设备（便于从串口抓完整启动日志）        | `esp_restart()`                           |
  3. 每条命令打印日志，例如：`SERIAL_TEST: mouse cmd 'd' -> move dx=+10`、`SERIAL_TEST: mouse cmd 'l' -> click left`。
  4. PC 端发送沿用 `firmware/serial_send_test.ps1`：
     ```powershell
     powershell -ExecutionPolicy Bypass -File firmware\serial_send_test.ps1 -Send '\d\d\d'
     powershell -ExecutionPolicy Bypass -File firmware\serial_send_test.ps1 -Send '\l'
     ```
     ⚠️ PowerShell 里 `\` 不是转义符，用**单引号**字符串即可原样发送；连续移动建议加 `-CharDelayMs 30`（默认 300ms 太慢，会让人误以为卡顿）。
  5. **按钮路径（1.6）保持不变**，继续作「键盘 A→B→C」的回归基线；本阶段不给按钮加鼠标语义（避免两条路径互相污染，也省得长按判定影响阶段 1 的验证结论）。
- **验收**：发 `\d\d\d` → 手机光标右移；发 `\l` → 桌面图标/文本被选中或点击生效；`monitor` 出现对应鼠标日志且无 `dropped`。
- **前置**：2.3。
- **风险**：
  - 转义状态机漏处理（如 `\` 后收到非命令字符）→ 卡在转义态，后续普通字符全被吞 → 必须在未知命令/第二字节处理完**无条件清除** `s_esc`。
  - 与阶段 3 的二进制帧协议混淆：本通道仍是临时人工通道，阶段 3 会把 `serial_test.c` 整体替换为 `cdc_rx` 帧解析，鼠标命令届时由 `MOUSE_MOVE(0x03)` / `MOUSE_BTN(0x04)` / `WHEEL(0x05)` 帧驱动同一个 `hid_send_mouse()`。
  - 人手输入两个转义字节间隔过长无妨，但脚本 `-Send` 的 `CharDelayMs` 要调小。
- **已确认（2026-10-21 · 设备侧）**：✅ **2.4 完成并实测**。
  - `main/serial_test.c` 新增转义状态机（`SERIAL_ESC_CHAR='\\'`，收到未知命令也**无条件退出**转义态）+ `handle_mouse_cmd()`；启动日志会打印可用鼠标命令表。
  - 实测（`firmware\serial_capture.py -Send '\d\d\l\+\z'`）：
    ```
    SERIAL_TEST: mouse cmd 'd': move dx=10 dy=0   → BLE_HID_DEV: dropped mouse report: not connected
    SERIAL_TEST: mouse cmd 'l': click left        → （同上，门控丢弃）
    SERIAL_TEST: mouse cmd '+': wheel +1          → （同上）
    SERIAL_TEST: unknown mouse cmd 0x7a ('z') ignored
    ```
    注：点击只打印一次 `dropped`，因为按下帧被门控丢弃后 `hid_send_mouse_click()` 直接返回（不会白等 100ms）。
  - 转义回归实测：`\\` → `escaped literal '\' -> keycode 0x31` → `dropped key: not connected`；随后普通字符 `A` 正常走打字路径（`recv 'A' -> keycode 0x04`），证明转义态已正确清除、不会误吞后续输入。
  - 新增抓取工具 `firmware/serial_capture.py`（pyserial 读写 COM3，可 `-Send` 注入测试串），用 IDF 的 python env 运行：
    ```bash
    "C:/Users/rachuawei/.espressif/python_env/idf6.1_py3.11_env/Scripts/python.exe" firmware/serial_capture.py -Seconds 10 -Send 'hi'
    ```
- **状态**：✅ 完成（设备侧）

---

## 2.5 编译、烧录与设备侧验证（含 Report ID 前缀 A/B）

- **目标**：整体编译、烧录，在设备侧确认「组合 Report Map 解析成功 + 键鼠报告均发出 + 无丢弃」，并**用 A/B 开关确定 Report ID 前缀的正确语义**。
- **操作**：
  1. 编译（从 `firmware/` 目录调用专用环境脚本，bat 内部切到 `hid_keyboard`）：
     ```bash
     cd /c/Users/rachuawei/WorkBuddy/zkey/firmware
     firmware\idf-env-hid.bat build
     ```
  2. 烧录（⚠️ 本机 USB Serial/JTAG 必须 `--no-stub`，见 phase1 附 2）：
     ```bash
     python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub \
       --before default-reset --after hard-reset \
       write-flash --flash-mode dio --flash-freq 80m --flash-size 4MB \
       0x0      build/bootloader/bootloader.bin \
       0x8000   build/partition_table/partition-table.bin \
       0x10000  build/hid_keyboard.bin
     ```
  3. 设备侧日志核对清单（`firmware\idf-env-hid.bat -p COM3 monitor`）：
     - `init HID device (combo keyboard+mouse report map)` → **无** parse 失败；
     - 解析项打印：键盘 INPUT(id=1,len=8) / 键盘 OUTPUT(id=1,len=1) / 鼠标 INPUT(id=2,len=4)；
     - `advertising started (name=PC-BT-Remote, appearance=0x03C1)`；
     - 手机连接后 `ENC_CHANGE` 成功 → `link encrypted & bonded`；
     - 串口发 `hi` → `recv 'h' -> keycode 0x0b, sending` 且**无** `dropped`；
     - 串口发 `\d` → `mouse cmd 'd' -> move dx=+10` → `mouse report id=2 len=4/5 ...`，**无** `dropped`、无 `Write Input Report Failed`。
  4. **A/B 判定（关键）**：若日志显示 notify 成功但手机**光标不动 / 键鼠都无反应**：
     - 大概率是 Report ID 前缀语义与手机预期相反 → 把 `ble_hid.c` 的 `HID_REPORT_ID_PREFIX` 改为 `0`，重编译重烧，手机端「忘记设备」重配对后再测；
     - 记录最终结论到本步「已确认」，并同步写进 `.workbuddy/memory/` 与 `MEMORY.md`（这是长期有用的坑位信息）。
  5. **重配对**：手机上「忽略/忘记 `PC-BT-Remote`」→ 重新扫描 → 配对（Report Map 已变，必须重来）。
- **验收（设备侧）**：上述日志清单全绿；build/烧录 hash 校验通过；键盘 `hi` 与鼠标 `\d` 两条路径日志均无 `dropped`。
- **前置**：2.1–2.4 全部完成。
- **风险 / 本机要点**：
  - 手机搜不到 / 连上无反应 → 先查是否真的 `advertising`，再查是否在手机上忘了旧配对。
  - 烧录报 `Failed to start stub flasher` → 忘了 `--no-stub`。
  - 串口被 `monitor` 占用 → 先关 monitor 再跑 PS1 脚本（COM3 独占）。
  - 若 `HID_REPORT_ID_PREFIX` 两种取值手机都无反应，退路是把鼠标拆成**第二个 report map**（`report_maps_len=2`，mouse map 带 `0x85,0x02`，`map_index=1`），此时会产生两个 HID Service（`BT_NIMBLE_SVC_HID_MAX_INSTANCES` 默认 2，容量够）——属兜底方案，仅在 A/B 均失败时启用，并在此处记录。
- **已确认（2026-10-21 · 设备侧全绿）**：✅ **2.5 设备侧执行完毕**。
  - `build`：`Project build complete`，`hid_keyboard.bin = 0x7eab0`（518832 B，app 分区余 51%）。
  - 烧录（`--no-stub`，COM3，4MB，460800）：bootloader `0x0` / partition `0x8000` / app `0x10000` 三段均 `Hash of data verified`，hard reset 成功。
  - **启动链完整（用诊断命令 `\R` 重启后抓取）：**
    - `init BLE HID GAP (mode=BLE)` → BT 控制器初始化成功（MAC `80:53:e0:9f:08:ee`）；
    - `config adv: name=PC-BT-Remote, appearance=0x03C1, bonding on`；
    - `init HID device (combo keyboard+mouse report map)` → **Report Map 自检通过（119 字节 / 6 报告项，含 `id=2 IN len=4` 鼠标输入）**；
    - `BTN_INPUT: button input ready on GPIO9`（1.6 任务常驻）→ `SERIAL_TEST: serial test task started ... mouse cmds: \a\d\w\s ...`（1.7/2.4 任务常驻）；
    - `HID START -> advertising` → `BLE_HID_GAP: advertising started (name=PC-BT-Remote, appearance=0x03C1)`。
  - ⏳ **A/B 判定（`HID_REPORT_ID_PREFIX` 取 1 还是 0）与手机侧响应，均需手机连上才能判定 → 归到 2.6 人工验收**。当前固件烧的是 **`=1`（带 Report ID 前缀）**；若手机键鼠都无反应，把 `ble_hid.c` 的该宏改 `0`、重新 `build` + 烧录、手机「忘记设备」重配对后再测。
  - 新增两个串口诊断命令便于复现上述日志：`\i`（打印 Report Map 解析 + 链路状态）、`\R`（重启设备）。
- **状态**：✅ 完成（设备侧；A/B 与手机响应待 2.6）

---

## 2.6 手机端人工验收（鼠标 + 键盘回归 + 重连）

> 设备侧 2.5 全绿后，以下为在真实手机上执行的人工验收。每步给出**预期设备日志**，PC 端 monitor 可对照。

1. **清旧配对**：手机蓝牙设置里「忽略/忘记 `PC-BT-Remote`」（Report Map 变了，旧 GATT 缓存必须清）。
2. **发现与配对**：重新扫描 → 出现 `PC-BT-Remote` → 点击配对（Just Works，无 PIN）。
   - 预期日志：`connection established; status=0` → `ENC_CHANGE` → `link encrypted & bonded`。
3. **键盘回归（关键）**：手机聚焦输入框，串口发 `hi` → 出现 `hi`。
   - 预期日志：`recv 'h' -> keycode 0x0b, sending`，无 `dropped`。
4. **鼠标移动**：退出输入框回到桌面/文件管理器，串口发 `\d\d\d`（右移 30px）→ 手机光标/指针右移；再发 `\s\s` → 下移。
   - 预期日志：`mouse cmd 'd' -> move dx=+10` ×3。
5. **左键点击**：把指针移到某个图标或一段文本上，串口发 `\l` → 图标被打开 / 文本出现选择手柄；再发 `\r` → 出现右键菜单（Android 部分 ROM 无右键菜单，属系统差异，能左键即可判定通过）。
6. **滚轮**：打开可滚动页面，串口发 `\+` → 页面上滚；发 `\-` → 下滚。
7. **重连**：关手机蓝牙（断线）→ 设备自动重广播 → 再开蓝牙重连（无需重启板子）→ 重复第 3/4 步，键鼠均正常。
- **验收（阶段 2 总判定）**：
  - ✅ 手机光标随测试指令移动；
  - ✅ 左键点击生效；
  - ✅ 键盘输入不回归（`hi` 仍能出字）；
  - ✅ 断线重连后键鼠均可用（绑定存 NVS，免重配对）。
- **风险**：
  - **Android 指针可见性**：部分 ROM 需开「开发者选项 → 指针位置」才能看到光标；也可直接用「能否点开图标」判定点击是否生效。
  - **iOS 指针支持**：iOS 需「辅助功能 → 触控 → 辅助触控 → 设备」接入蓝牙指针设备，且系统版本较新；iOS 上鼠标验收门槛高于 Android，建议**优先用 Android 完成本阶段验收**，iOS 仅作补充。
  - 若手机只识别键盘、完全忽略鼠标报告 → 见 2.5 风险里的「两个 report map」兜底方案，或试把广播 Appearance 改 `0x03C0`（Generic HID）。

### 2.6 执行要点（2026-10-22 引导实测复盘）

> 以下是在真实引导过程中踩出的坑，执行前必读，否则会反复卡在「连上→几秒后掉线」。

1. **连接必须保持活跃，否则手机很快踢掉链路**（本阶段最大拦路虎）。
   - 现象：手机点连上后 `connection established → ENC_CHANGE → link encrypted & bonded` 都正常，
     但只要**息屏 / 闲置 / 退出蓝牙设置去干别的**，过不一会儿设备侧 `connected` 就变回 0，
     此时所有测试命令都落在 `dropped ... not connected` 分支（属预期，不是固件 bug）。
   - 解法：**连上后立刻连续做完 3–7 步，全程保持手机亮屏、别让蓝牙闲置**；不要在「连上」和「发测试命令」之间留出长空窗。
2. **不要反复开/关 COM3 抓日志**——每次开端口之间若连接掉了，再开时已经是 `connected=0`。
   改用 `firmware/test_2_6.py`：**同一个打开的串口会话内**先每 3 秒轮询 `\i`，
   一旦 `connected=1 encrypted=1` 就**自动连发** `\d\d\d\s\s\l\r\+\-\hi` 并抓 8 秒日志，
   彻底消灭「重开端口空窗导致掉线」的问题。运行：`...python.exe test_2_6.py`，期间在手机上连上并保持亮屏即可。
3. **设备侧已验证（2026-10-22）**：
   - 板子健康：重启后 `HID START -> advertising` / `advertising started (name=PC-BT-Remote, appearance=0x03C1)` 正常。
   - 键盘路径：连接态下串口发 `hi` → `recv 'h' -> keycode 0x0b, sending` / `recv 'i' -> keycode 0x0c, sending`，**无 `dropped`**（报告已成功发出；手机是否显示 `hi` 待你肉眼确认）。
   - 鼠标路径：`\d` 等命令解析正确（`mouse cmd 'd': move dx=10 dy=0`），门控与键盘共用 `hid_link_ready()`，逻辑一致。
   - 唯一**未决点仍是手机侧视觉确认**（光标动没动、点击生不生效）与 `HID_REPORT_ID_PREFIX` 的 A/B——
     因键盘 `hi` 在 `prefix=1` 下已成功送出，鼠标大概率同样 OK；若键鼠都无反应再把 `ble_hid.c` 里该宏翻 `0` 重烧。
- **状态**：🟡 **延后（deferred，未判定通过）**。设备侧全绿 + 工具就绪；手机侧肉眼验收在 2026-10-22~24 多轮实测中**未通过（情况 B：鼠标与键盘均无反应）**，根因未 100% 坐实（疑似手机 GATT 缓存 与/或 组合 map 手机端兼容性，二者皆可能）。**决议（2026-10-24）：不在此单独死磕，手机链路坐实合并到阶段 7–8 端到端验收**——届时 `PC 发 KEY_DOWN A → 手机出 A`、`MOUSE_MOVE → 光标移动` 本就必须验收，2.6 的手机项在其中一次性闭环。详见 §2.8。

---

## 2.7 阶段 2 完成判定（Check Matrix）

| 单步  | 目标简述                              | 状态                        |
| --- | --------------------------------- | ------------------------- |
| 2.1 | 组合 Report Map（键盘 RID=1 + 鼠标 RID=2） | ✅ 完成（设备侧自检通过）             |
| 2.2 | 键盘发送适配 Report ID + 回归              | ✅ 代码完成（手机出字待 2.6）         |
| 2.3 | `hid_send_mouse()` 移动/点击/滚轮         | ✅ 代码完成（手机响应待 2.6）         |
| 2.4 | 串口 `\` 转义鼠标测试命令                    | ✅ 完成（含 `\i` / `\R` 诊断命令）  |
| 2.5 | 编译/烧录 + 设备侧验证（含前缀 A/B）             | ✅ 设备侧全绿（A/B 需手机，随 2.6 判定） |
| 2.6 | 手机端人工验收（鼠标 + 键盘回归 + 重连）            | 🟡 **延后**：设备侧全绿；手机肉眼验收未过，合并至阶段 7–8 端到端 |

> **当前进度（2026-10-24 更新）**：2.1–2.5 设备侧全绿并烧录在板（固件当前在板版本 `hid_keyboard.bin = 0x7ec90`，`HID_REPORT_ID_PREFIX=0`、`sm_our_key_dist=ENC`/`sm_their_key_dist=ID|ENC` 不对称分发、`\c` 清绑定命令）；2.6 手机侧多轮实测**未通过（B：键鼠均无反应）**，根因未坐实。
> - **决议：2.6 延后，手机链路合并至阶段 7–8 端到端验收**（见 §2.8）。阶段 2 固件侧（2.1–2.5）已具备全部能力，可进阶段 3。
> - 历史残留风险（务必带进阶段 7–8）：组合 map 下手机端从未真正确认「键盘+鼠标同时可用」。阶段 1 键盘单独 map 时 `hi` 出过字；阶段 2 组合 map 后连键盘都不出字——既可能是手机 GATT 缓存（阶段 1→2 map 变更未清），也可能是组合 map 手机端兼容性（如 Report ID / Appearance / 单 HID Service 多 Report 的 ROM 差异）。二者在阶段 7–8 端到端会一次性暴露，届时据现象定位（清缓存优先；仍不行则评估拆第二个 report map 或改 Appearance `0x03C0` 兜底，见 2.5 风险）。

| 验收项（来自 plan.md 阶段 2）            | 对应单步        | 状态               |
| ------------------------------- | ----------- | ---------------- |
| 手机光标随测试指令移动                     | 2.1+2.3+2.4+2.6 | ⬜ 待验收（需手机）   |
| 左键点击生效                          | 2.3+2.4+2.6 | ⬜ 待验收（需手机）       |
| 交付：键鼠组合设备（HID Service 含鼠标报告）     | 2.1         | ✅ 已交付（自检 id=2 len=4） |
| 交付：鼠标报告发送逻辑（`hid_send_mouse`）    | 2.3         | ✅ 已交付（设备侧调用链跑通）   |
| 阶段 1 键盘能力不回归（`hi` 仍能出字）          | 2.2+2.6     | ⬜ 待验收（需手机）       |

> **判定规则**：plan 阶段 2 的两条主验收项（光标移动 + 左键点击）在真实手机上通过 **且** 键盘不回归 ⟺ 阶段 2 完成，可进入 **阶段 3：`serial-protocol` crate + 固件 `cdc_rx` 帧解析**。建议在 2.6 执行后回填本表状态与实测日志。

---

## 2.8 阶段 2 收口决策（2026-10-24 · 延后 2.6）

> **决策**：阶段 2 固件侧（2.1–2.5）已完成并烧录在板，能力齐备；**2.6 手机端人工验收不在此单独闭环**，延后至 **阶段 7–8 端到端验收** 一并处。

**理由**
1. 阶段 3–7 的编码工作（Rust 纯逻辑 + Windows 绑定 + 托盘编排）**不依赖 2.6 通过**，可独立推进；反复在手机侧折腾缓存边际收益低。
2. 阶段 3 自身验收（`PC 发 KEY_DOWN A → 手机出 A`、`MOUSE_MOVE → 光标移动`）与 2.6 是**同一件事**——手机端验证无法被消除，只是被推迟，且本就在 7–8 端到端必做。
3. 当前 2.6 失败根因未坐实（缓存 vs 组合 map 兼容性），继续在手机端单测无法低成本区分；而阶段 7–8 端到端若仍不通，现象会更完整、定位更快。

**风险与对策**
- ⚠️ **残留风险**：组合 map 下手机端从未真正确认键鼠同时可用。若根因实为固件（组合 map ROM 兼容性），则阶段 3–7 全部建在其上，到 7–8 才爆、回头查更贵。
- ✅ **对策**：阶段 7–8 端到端验收首件事即复测手机链路；若仍 B（键鼠都不动），按此优先级排查：
  1. 手机「核弹级蓝牙重置」（重置网络设置，彻底清 GATT 缓存）后重配对；
  2. 改广播 Appearance 为 `0x03C0`（Generic HID）兜底；
  3. 启用 2.5 风险里的「两个 report map」兜底（`report_maps_len=2`，`BT_NIMBLE_SVC_HID_MAX_INSTANCES` 默认 2 够用）。
- 📌 在 2.6 正式闭环前，阶段 2 标记为「**固件完成 / 手机验收延后**」，不计入「全绿」。

**阶段 2 最终状态（2026-10-24）**

| 维度 | 状态 |
|---|---|
| 固件能力（2.1–2.5） | ✅ 设备侧全绿、烧录在板 |
| 手机侧验收（2.6） | 🟡 延后至阶段 7–8 端到端 |
| 结论 | 可进入阶段 3；2.6 残留风险登记入 7–8 验收清单 |

---

## 附 1：与计划书其它阶段的衔接

- **阶段 3（`serial-protocol` crate + 固件 `cdc_rx`）**：把 1.7/2.4 的 ASCII 透传通道整体替换为 plan §4.2 的二进制帧（`0xAA|CMD|LEN|PAYLOAD|CHK`）。帧到本阶段接口的映射已确定：
  - `0x01/0x02 KEY_DOWN/KEY_UP` → `hid_send_key(modifier, keycode)`（2.2）；
  - `0x03 MOUSE_MOVE`(buttons+dx int16+dy int16) → `hid_send_mouse(buttons, dx, dy, 0)`；
  - `0x04 MOUSE_BTN`(buttons+state) → 维护鼠标按键位图后 `hid_send_mouse(bitmap,0,0,0)`；
  - `0x05 WHEEL`(int8) → `hid_send_mouse_wheel(delta)`；
  - `0x06 CONSUMER` → 需再加一个 Consumer Control 报告项，**届时必须把 `CONFIG_BT_NIMBLE_SVC_HID_MAX_RPTS` 从默认 3 提到 ≥4**（2.1 已预留说明）。
- **阶段 4（`hid-translator`）**：PC 端负责 `VK_*`→HID Usage、鼠标位移量化与超过 `int8` 时的多帧拆分；本阶段固件只做饱和钳位，不做拆分（职责在 PC 端）。
- **阶段 6（`input-hook`）**：`WH_MOUSE_LL` 捕获到的相对位移将高频调用 `hid_send_mouse_move()`（本函数**无延时**，适合高频调用）；本阶段已明确「位移不加保持、点击才加保持」的语义，直接沿用即可。
- **阶段 8**：鼠标高频报告下的 BLE 吞吐与连接间隔优化（必要时在 `BLE_GAP_EVENT_CONNECT` 里 `ble_gap_update_params` 请求更短连接间隔）。

---

## 附 2：本机 ESP-IDF 环境备忘（沿用 phase1 §附 2）

| 项目 | 值 |
|---|---|
| ESP-IDF | **v6.1.0**，位于 `C:\esp\v6.1\esp-idf` |
| 芯片 | ESP32-C3 (QFN32, rev v0.4)，Embedded Flash **4MB**，40MHz |
| 串口 | **COM3**，`USB\VID_303A&PID_1001`（Espressif **原生 USB Serial/JTAG**） |
| Python 环境 | `C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env`（Python 3.11.15） |
| 参考示例 | `examples/bluetooth/esp_hid_device`（v6.1；plan 写的 `nimble/hid_device` 为 v5.x 旧路径） |

**必须记住的约定：**

1. **不要用 `export.bat`**（esp-clangd 版本目录损坏）；用 `firmware/idf-env-hid.bat`（从 `firmware/` 目录调用）：
   ```bat
   firmware\idf-env-hid.bat build
   firmware\idf-env-hid.bat menuconfig
   firmware\idf-env-hid.bat -p COM3 monitor
   ```
2. **烧录必须 `--no-stub`**（命令见 2.5）；诊断：`python -m esptool --chip esp32c3 -p COM3 -b 460800 --no-stub chip-id`。
3. **`sdkconfig.defaults`（base 文件）是唯一会被 build 自动加载的配置文件**；改完配置要删 `sdkconfig` 后重新 `build` 才生效（per-target `sdkconfig.defaults.esp32c3` 不生效）。
4. 现有 `main/` 模块：`hid_keyboard_main.c`(入口) / `ble_hid_gap.c`(GAP 层) / `ble_hid.c`(HID 设备层) / `button_input.c`(1.6 按钮) / `serial_test.c`(1.7 串口)；本阶段主要在 `ble_hid.c/.h` 与 `serial_test.c` 内改动，`main/CMakeLists.txt` 无需新增源文件。
