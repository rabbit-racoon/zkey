/*
 * ble_hid.c — HID 设备层
 *
 * 使用 ESP-IDF 官方 esp_hidd 高层 API（NimBLE 后端），比手写裸 GATT 稳得多，
 * 且手机兼容性最好。本文件：
 *   1.3  定义标准键盘 Report Map 并通过 esp_hidd_dev_init 注册 GATT HID 服务；
 *   1.4  在 ESP_HIDD_START_EVENT / DISCONNECT_EVENT 中调用 ble_hid_adv_start()
 *        实现「上电即广播 + 断线自动重连」；
 *   1.5  hid_send_key()（按下→抬起双报）；
 *   2.1  Report Map 升级为「键盘(Report ID=1) + 鼠标(Report ID=2)」组合 map；
 *   2.2  hid_send_key() 适配 Report ID（report_id=1 + 可选 ID 前缀）；
 *   2.3  hid_send_mouse*() 鼠标报告发送（移动 / 点击 / 滚轮）。
 *
 * 关键约束（源码实证，见 docs/phase2.md §2.1）：
 *   - esp_hidd_dev_input_set() 内部用 find_report(id, ...) **只按 report_id 检索、
 *     不看 map_index**，故键鼠必须使用不同 Report ID，否则鼠标报告会误投到键盘特征。
 *   - 采用单一组合 Report Map（report_maps_len=1，map_index=0），不拆成两个 HID Service。
 *   - Report ID 是否作为报告首字节前缀有规范/官方示例之争，用 HID_REPORT_ID_PREFIX 做 A/B。
 */

#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "esp_hidd.h"            // esp_hidd_dev_init / esp_hidd_dev_input_set (NimBLE HID device API)
#include "esp_hid_common.h"      // esp_hid_parse_report_map / esp_hid_free_report_map（2.1 自检用）
#include "ble_hid_gap.h"
#include "ble_hid.h"

static const char *TAG = "BLE_HID_DEV";

static esp_hidd_dev_t *s_hid_dev = NULL;

/*
 * 2.1 键鼠组合 Report Map
 *
 * 单个 Report Map 内两个 Application Collection：
 *   键盘 (Report ID = 1)：modifier(1) + reserved(1) + 6 keycodes(6) = 8 字节输入
 *                        + LED 输出报告
 *   鼠标 (Report ID = 2)：buttons(1) + dx(1) + dy(1) + wheel(1) + wheel_h(1) = 5 字节输入（相对量）
 *                        wheel=纵向滚轮；wheel_h=横向滚轮(AC Pan，触控板两指左右滑动，阶段 8 新增）
 *
 * esp_hid_parse_report_map() 支持单 map 多 Application Collection（靠 Report ID 变化 /
 * Collection 结束来切分报告），故键鼠可共存于一份 map、共用一个 HID Service。
 */
static const uint8_t hid_combo_report_map[] = {
    /* ---------------- 键盘 (Report ID = 1) ---------------- */
    0x05, 0x01,        // Usage Page (Generic Desktop)
    0x09, 0x06,        // Usage (Keyboard)
    0xA1, 0x01,        // Collection (Application)
    0x85, 0x01,        //   Report ID (1)
    0x05, 0x07,        //   Usage Page (Key Codes)
    0x19, 0xE0,        //   Usage Min (224)
    0x29, 0xE7,        //   Usage Max (231) -> 8 个 modifier 位
    0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08,
    0x81, 0x02,        //   Input (Data,Var,Abs)  modifier
    0x95, 0x01, 0x75, 0x08,
    0x81, 0x03,        //   Input (Const)         reserved
    0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05,
    0x91, 0x02,        //   Output (LEDs)
    0x95, 0x01, 0x75, 0x03, 0x91, 0x03,   //   Output (Const)
    0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
    0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
    0x81, 0x00,        //   Input (Data,Array)    6 个 keycode
    0xC0,              // End Collection

    /* ---------------- 鼠标 (Report ID = 2) ---------------- */
    0x05, 0x01,        // Usage Page (Generic Desktop)
    0x09, 0x02,        // Usage (Mouse)
    0xA1, 0x01,        // Collection (Application)
    0x85, 0x02,        //   Report ID (2)
    0x09, 0x01,        //   Usage (Pointer)
    0xA1, 0x00,        //   Collection (Physical)
    0x05, 0x09,        //     Usage Page (Button)
    0x19, 0x01, 0x29, 0x03,                 //     Usage Min/Max (Button 1..3)
    0x15, 0x00, 0x25, 0x01,
    0x95, 0x03, 0x75, 0x01,
    0x81, 0x02,        //     Input (Data,Var,Abs) buttons
    0x95, 0x01, 0x75, 0x05,
    0x81, 0x03,        //     Input (Const)        padding
    0x05, 0x01,        //     Usage Page (Generic Desktop)
    0x09, 0x30,        //     Usage (X)
    0x09, 0x31,        //     Usage (Y)
    0x09, 0x38,        //     Usage (Wheel)   —— 纵向滚轮
    0x09, 0x3A,        //     Usage (AC Pan) —— 横向滚轮（触控板两指左右滑动，阶段 8 新增）
    0x15, 0x81, 0x25, 0x7F,                 //     Logical -127 .. 127
    0x75, 0x08, 0x95, 0x04,
    0x81, 0x06,        //     Input (Data,Var,Rel) X / Y / Wheel / AC Pan
    0xC0,              //   End Collection (Physical)
    0xC0               // End Collection (Application)
};

static esp_hid_raw_report_map_t ble_report_maps[] = {
    {
        .data = hid_combo_report_map,
        .len = sizeof(hid_combo_report_map)
    }
};

static esp_hid_device_config_t hid_config = {
    .vendor_id          = 0x16C0,
    .product_id         = 0x05DF,
    .version            = 0x0100,
    .device_name        = "ZKey",
    .manufacturer_name  = "Espressif",
    .serial_number      = "1234567890",
    .report_maps        = ble_report_maps,
    .report_maps_len    = 1
};

/* 由 GAP 层 ENC_CHANGE 成功后调用（见 ble_hid_gap.c）。
 * 链路已加密/绑定，进入可发报告状态。
 * 注：按钮 / 串口测试任务的创建已在 app_main 完成（1.6 / 1.7），
 * 此处仅作「链路就绪」日志；实际发送门控在 hid_send_key()/hid_send_mouse() 内部。 */
void ble_hid_task_start_up(void)
{
    ESP_LOGI(TAG, "link encrypted & bonded; HID reports ready to send (1.6/1.7 input tasks already running)");
}

/*
 * 2.1 自检：把组合 Report Map 再解析一遍并打印解析结果。
 * 目的：设备上电即可从日志确认「键盘 id=1 / 鼠标 id=2」两个输入报告都被正确识别，
 * 而不必等手机连上才发现问题（esp_hidd_dev_init 内部解析失败也只会静默返回错误）。
 * 注：esp_hid_parse_report_map() 使用组件内静态状态、非线程安全，仅在初始化阶段单线程调用。
 */
void ble_hid_dump_report_map(void)
{
    esp_hid_report_map_t *rmap = esp_hid_parse_report_map(hid_combo_report_map,
                                                          sizeof(hid_combo_report_map));
    if (rmap == NULL) {
        ESP_LOGE(TAG, "report map self-check FAILED (parse returned NULL)");
        return;
    }
    ESP_LOGI(TAG, "report map self-check: bytes=%u, reports=%u, appearance=0x%04X",
             (unsigned)sizeof(hid_combo_report_map), rmap->reports_len, rmap->appearance);
    for (uint8_t i = 0; i < rmap->reports_len; i++) {
        esp_hid_report_item_t *r = &rmap->reports[i];
        ESP_LOGI(TAG, "  report[%u] id=%u type=%u(%s) proto=%u(%s) usage=%u len=%u",
                 i, r->report_id, r->report_type,
                 r->report_type == ESP_HID_REPORT_TYPE_INPUT  ? "IN" :
                 r->report_type == ESP_HID_REPORT_TYPE_OUTPUT ? "OUT" : "FEATURE",
                 r->protocol_mode,
                 r->protocol_mode == ESP_HID_PROTOCOL_MODE_BOOT ? "BOOT" : "REPORT",
                 (unsigned)r->usage, (unsigned)r->value_len);
    }
    esp_hid_free_report_map(rmap);
}

static void hidd_event_callback(void *handler_args, esp_event_base_t base,
                               int32_t id, void *event_data)
{
    esp_hidd_event_t event = (esp_hidd_event_t)id;
    esp_hidd_event_data_t *param = (esp_hidd_event_data_t *)event_data;

    switch (event) {
    case ESP_HIDD_START_EVENT:
        ESP_LOGI(TAG, "HID START -> advertising");
        ble_hid_adv_start();
        break;
    case ESP_HIDD_CONNECT_EVENT:
        ESP_LOGI(TAG, "HID CONNECT");
        break;
    case ESP_HIDD_DISCONNECT_EVENT:
        ESP_LOGI(TAG, "HID DISCONNECT (reason=%d) -> restart advertising",
                 param->disconnect.reason);
        ble_hid_adv_start();
        break;
    case ESP_HIDD_CONTROL_EVENT:
        ESP_LOGI(TAG, "HID CONTROL suspend=%d", param->control.control);
        break;
    case ESP_HIDD_OUTPUT_EVENT:
        ESP_LOGI(TAG, "HID OUTPUT report_id=%d len=%d",
                 param->output.report_id, param->output.length);
        break;
    default:
        break;
    }
}

esp_err_t ble_hid_init(void)
{
    ble_hid_dump_report_map();

    esp_err_t ret = esp_hidd_dev_init(&hid_config, ESP_HID_TRANSPORT_BLE,
                                      hidd_event_callback, &s_hid_dev);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "esp_hidd_dev_init failed: %d", ret);
        return ret;
    }
    ret = esp_hidd_dev_battery_set(s_hid_dev, 90);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "battery set failed: %d", ret);
    }
    return ret;
}

/* ------------------------------------------------------------------ *
 * 发送公共部分（2.2 / 2.3 共用）                                        *
 * ------------------------------------------------------------------ */

/* 按键「按下」保持时间（毫秒）。
 * 必须 ≥ 2 个 BLE 连接间隔（手机通常 30–45ms），否则手机会在同一轮轮询里
 * 只采样到「抬起（全 0）」状态而把这次按键吞掉——表现为「报告已发但手机不收字」。
 * 100ms 留足余量（阶段 1 实测修复值，勿改小）。 */
#define HID_KEY_HOLD_MS      100

/* 鼠标按键保持时间：与键盘同理由，≥ 2 个连接间隔，否则点击被吞。 */
#define HID_BTN_HOLD_MS      100

/* Report ID 前缀开关（阶段 2.5/2.6 A/B 已决）：
 *   0 = 不带前缀 —— **最终判定值**。
 * 源码实证：nimble_hidd_dev_input_set() 原样发送 buffer、不补 ID、不裁剪长度；
 * 而 Android HID 主机按 Report Reference 描述符（已知 RID）解析、首字节不当作 Report ID，
 * 且键盘输入对长度校验严格（预期 8 字节，收到带前缀的 9 字节直接拒收）。
 * 故必须发「无前缀」报告：键盘 8 字节 / 鼠标 4 字节，RID 仅用于 find_report() 路由定位特征。
 * 佐证：官方 esp_hid_device 示例键盘 map 有 0x85,0x01 却发不带前缀 8 字节、在 Android 正常。
 * （1 = 带前缀，仅作对照，已在实机验证为不可用，勿启用。） */
#define HID_REPORT_ID_PREFIX 0

/* 统一封装「是否带 Report ID 前缀」，避免键盘/鼠标两处各写一遍出错。 */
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

/* 阶段 3.7：TX 自检模式标志。默认关闭；开启后绕过链路门控，只合成并打印报告、不真发。
 * 由串口 ASCII 命令 '\T' 切换（见 cdc_rx.c）。仅用于设备侧验证，不参与生产路径。 */
static bool s_tx_selftest = false;

void ble_hid_set_tx_selftest(bool on)
{
    s_tx_selftest = on;
}

bool ble_hid_tx_selftest(void)
{
    return s_tx_selftest;
}

/* 发送门控：必须「已连接 且 已加密/绑定」（iOS 未加密会直接拒收）。
 * 状态来自 ble_hid_gap.c 的 hid_dev_connected / hid_dev_encrypted。
 * 例外：TX 自检模式（s_tx_selftest）下直接放行，由调用方改为「只打印不发送」。 */
static bool hid_link_ready(const char *what)
{
    if (s_hid_dev == NULL) {
        ESP_LOGE(TAG, "HID device not initialized; cannot send %s", what);
        return false;
    }
    if (s_tx_selftest) {
        return true;
    }
    if (!hid_dev_connected) {
        ESP_LOGW(TAG, "dropped %s: not connected", what);
        return false;
    }
    if (!hid_dev_encrypted) {
        ESP_LOGW(TAG, "dropped %s: not encrypted/bonded", what);
        return false;
    }
    return true;
}

static int8_t clamp_to_i8(int16_t v)
{
    if (v > 127) {
        return 127;
    }
    if (v < -127) {
        return -127;
    }
    return (int8_t)v;
}

/*
 * 阶段 3.5：键盘状态位图（帧驱动）
 *
 * 8 字节键盘报告布局（与组合 map 中键盘部分严格对应）：
 *     [ modifier(1) | reserved(1) | keycode0..5(6) ]   —— 6KRO 上限
 * 带 Report ID 前缀时实际发送 9 字节：[ 0x01 | 上述 8 字节 ]。
 *
 * 与 1.5 一体式的区别：KEY_DOWN / KEY_UP 是两个**独立**帧事件，固件只维护状态并在
 * 每次变化后发一份完整报告——这样组合键（Ctrl+C）与长按才能正确表达。
 * 节奏由 PC 端按真实按键时序驱动，本文件**不额外加保温延时**。
 */
static uint8_t s_kbd_report[KEYBOARD_REPORT_LEN];   /* [0]=modifier [1]=reserved [2..7]=keycodes */

static bool kbd_has_keycode(uint8_t kc)
{
    for (int i = 2; i < KEYBOARD_REPORT_LEN; i++) {
        if (s_kbd_report[i] == kc) {
            return true;
        }
    }
    return false;
}

/* 插入 keycode 到第一个空槽；返回 false 表示 6 个槽已满（6KRO） */
static bool kbd_add_keycode(uint8_t kc)
{
    if (kc == 0) {
        return true;                       /* 纯修饰键帧：只改 modifier */
    }
    if (kbd_has_keycode(kc)) {
        return true;                       /* 去重：重复 DOWN 不占槽 */
    }
    for (int i = 2; i < KEYBOARD_REPORT_LEN; i++) {
        if (s_kbd_report[i] == 0) {
            s_kbd_report[i] = kc;
            return true;
        }
    }
    return false;
}

static void kbd_del_keycode(uint8_t kc)
{
    if (kc == 0) {
        return;
    }
    for (int i = 2; i < KEYBOARD_REPORT_LEN; i++) {
        if (s_kbd_report[i] == kc) {
            s_kbd_report[i] = 0;
        }
    }
}

/* 打印当前键盘报告内容。suffix 用于区分「已发送」与「自检（未发送）」。
 * 注意与 3.7 验收清单里的预期字符串保持一致，改动会影响 test_3_7.py 的断言。 */
static void hid_log_keyboard_report(size_t len, const char *suffix)
{
    ESP_LOGI(TAG, "keyboard report id=%d len=%u mod=0x%02x kc=[%02x %02x %02x %02x %02x %02x]%s",
             HID_RPT_ID_KEYBOARD, (unsigned)len, s_kbd_report[0],
             s_kbd_report[2], s_kbd_report[3], s_kbd_report[4],
             s_kbd_report[5], s_kbd_report[6], s_kbd_report[7], suffix);
}

/* 按当前 s_kbd_report 发一份报告（8 字节，或带前缀 9 字节） */
void hid_key_send_current(void)
{
    if (!hid_link_ready("keyboard report")) {
        return;
    }

    uint8_t report[1 + KEYBOARD_REPORT_LEN];
    size_t len = hid_pack_report(report, HID_RPT_ID_KEYBOARD, s_kbd_report, KEYBOARD_REPORT_LEN);

    if (s_tx_selftest) {
        /* 自检模式：合成完成即可，跳过 esp_hidd_dev_input_set()（无链路时它必然失败） */
        hid_log_keyboard_report(len, " (SELFTEST, not transmitted)");
        return;
    }

    esp_err_t ret = esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX, HID_RPT_ID_KEYBOARD,
                                           report, len);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "send keyboard report failed: %d", ret);
        return;
    }
    hid_log_keyboard_report(len, "");
}

esp_err_t hid_key_down(uint8_t modifier, uint8_t keycode)
{
    if (!hid_link_ready("key down")) {
        return ESP_ERR_INVALID_STATE;
    }

    s_kbd_report[0] |= modifier;                 /* modifier 是位图：|= */
    if (!kbd_add_keycode(keycode)) {
        ESP_LOGW(TAG, "keyboard report full (6KRO): dropped keycode 0x%02x", keycode);
        return ESP_ERR_NO_MEM;
    }
    hid_key_send_current();
    return ESP_OK;
}

esp_err_t hid_key_up(uint8_t modifier, uint8_t keycode)
{
    if (!hid_link_ready("key up")) {
        return ESP_ERR_INVALID_STATE;
    }

    s_kbd_report[0] &= (uint8_t)~modifier;       /* 只清该帧涉及的位 */
    kbd_del_keycode(keycode);
    hid_key_send_current();                      /* 抬起也必须发报告，否则键不释放 */
    return ESP_OK;
}

esp_err_t hid_key_release_all(void)
{
    memset(s_kbd_report, 0, sizeof(s_kbd_report));
    if (!hid_link_ready("key release all")) {
        return ESP_ERR_INVALID_STATE;
    }
    hid_key_send_current();
    return ESP_OK;
}

/*
 * 1.5 / 2.2 一体式按键（ASCII 打字 / 板载按钮路径，阶段 3.5 后复用状态位图实现）
 *
 * 发送策略：先发「按下」，间隔 ≥2 个连接间隔后发「抬起」，
 * 避免手机在同一轮轮询里只采样到「抬起」而把按键吞掉（见 phase1 §1.5 时序坑）。
 *
 * 约束：本函数内含 vTaskDelay，只能从「任务上下文」调用；
 *      禁止在 ISR 或 GAP 事件回调（运行于 NimBLE host task）里调用。
 */
void hid_send_key(uint8_t modifier, uint8_t keycode)
{
    if (hid_key_down(modifier, keycode) != ESP_OK) {
        return;
    }

    /* 保持按键「按下」足够久（≥ 2 个 BLE 连接间隔），确保手机 HID 主机采样到按下状态 */
    vTaskDelay(pdMS_TO_TICKS(HID_KEY_HOLD_MS));

    hid_key_up(modifier, keycode);
}

/*
 * 2.3 鼠标 HID 报告发送
 *
 * 4 字节鼠标报告布局（与组合 map 中鼠标部分严格对应）：
 *     [ buttons(1) | dx(int8) | dy(int8) | wheel(int8) ]
 * 带 Report ID 前缀时实际发送 5 字节：[ 0x02 | 上述 4 字节 ]。
 *
 * 语义：dx/dy/wheel 都是**相对量**，无需「抬起」配对报告，发完即返回、不延时，
 *       适合阶段 6 的鼠标钩子高频调用；只有按键状态变化才需要「保持」后再发释放帧。
 */
/* 打印鼠标报告内容；clamped 标记 dx/dy 是否发生过饱和钳位（3.7 第 9 条验收项据此判定）。 */
static void hid_log_mouse_report(size_t len, uint8_t buttons, int8_t dx8, int8_t dy8,
                                 int8_t wheel, int8_t wheel_h, bool clamped,
                                 const char *suffix)
{
    ESP_LOGI(TAG, "mouse report id=%d len=%u buttons=0x%02x dx=%+d dy=%+d wheel=%+d wheel_h=%+d%s%s",
             HID_RPT_ID_MOUSE, (unsigned)len, buttons,
             (int)dx8, (int)dy8, (int)wheel, (int)wheel_h,
             clamped ? " (clamped)" : "", suffix);
}

esp_err_t hid_send_mouse(uint8_t buttons, int16_t dx, int16_t dy, int8_t wheel, int8_t wheel_h)
{
    if (!hid_link_ready("mouse report")) {
        return ESP_ERR_INVALID_STATE;
    }

    uint8_t body[MOUSE_REPORT_LEN];
    int8_t dx8 = clamp_to_i8(dx);
    int8_t dy8 = clamp_to_i8(dy);
    bool clamped = (dx != (int16_t)dx8) || (dy != (int16_t)dy8);
    body[0] = buttons;
    body[1] = (uint8_t)dx8;
    body[2] = (uint8_t)dy8;
    body[3] = (uint8_t)wheel;
    body[4] = (uint8_t)wheel_h;

    uint8_t report[1 + MOUSE_REPORT_LEN];
    size_t len = hid_pack_report(report, HID_RPT_ID_MOUSE, body, sizeof(body));

    if (s_tx_selftest) {
        hid_log_mouse_report(len, buttons, dx8, dy8, wheel, wheel_h, clamped,
                             " (SELFTEST, not transmitted)");
        return ESP_OK;
    }

    esp_err_t ret = esp_hidd_dev_input_set(s_hid_dev, HID_MAP_INDEX, HID_RPT_ID_MOUSE,
                                           report, len);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "send mouse report failed: %d", ret);
        return ret;
    }
    hid_log_mouse_report(len, buttons, dx8, dy8, wheel, wheel_h, clamped, "");
    return ESP_OK;
}

/*
 * 阶段 3.6：鼠标按键位图（帧驱动）
 *
 * 拖拽语义：MOUSE_BTN(down) 置位后，后续 MOUSE_MOVE 帧即使 buttons=0，
 * 发出的报告里仍要带上按住的键，故 MOVE 的 buttons 字段与内部位图做 **OR**。
 */
static uint8_t s_mouse_buttons = 0;

uint8_t hid_mouse_btn_state(void)
{
    return s_mouse_buttons;
}

esp_err_t hid_mouse_btn_down(uint8_t mask)
{
    if (!hid_link_ready("mouse btn down")) {
        return ESP_ERR_INVALID_STATE;
    }
    s_mouse_buttons |= mask;
    return hid_send_mouse(s_mouse_buttons, 0, 0, 0, 0);
}

esp_err_t hid_mouse_btn_up(uint8_t mask)
{
    if (!hid_link_ready("mouse btn up")) {
        return ESP_ERR_INVALID_STATE;
    }
    s_mouse_buttons &= (uint8_t)~mask;
    return hid_send_mouse(s_mouse_buttons, 0, 0, 0, 0);
}

esp_err_t hid_mouse_move_with_buttons(uint8_t buttons, int16_t dx, int16_t dy)
{
    /* OR 内部位图：拖拽时移动帧不能把按键状态清成 0 */
    return hid_send_mouse((uint8_t)(buttons | s_mouse_buttons), dx, dy, 0, 0);
}

esp_err_t hid_mouse_wheel_delta(int8_t delta)
{
    return hid_send_mouse(s_mouse_buttons, 0, 0, delta, 0);
}

esp_err_t hid_mouse_wheel_h_delta(int8_t delta)
{
    /* 横向滚轮（AC Pan）：纵向 wheel 字段保持 0，仅填 wheel_h。 */
    return hid_send_mouse(s_mouse_buttons, 0, 0, 0, delta);
}

esp_err_t hid_mouse_release_all(void)
{
    s_mouse_buttons = 0;
    if (!hid_link_ready("mouse release all")) {
        return ESP_ERR_INVALID_STATE;
    }
    return hid_send_mouse(0, 0, 0, 0, 0);
}

/* 相对位移（ASCII / 按钮路径）：不带动的按键位 */
esp_err_t hid_send_mouse_move(int16_t dx, int16_t dy)
{
    return hid_mouse_move_with_buttons(0, dx, dy);
}

/* 点击（ASCII 路径）：按下 → 保持 ≥2 连接间隔 → 抬起 */
esp_err_t hid_send_mouse_click(uint8_t button_mask)
{
    esp_err_t ret = hid_mouse_btn_down(button_mask);
    if (ret != ESP_OK) {
        return ret;
    }
    vTaskDelay(pdMS_TO_TICKS(HID_BTN_HOLD_MS));
    return hid_mouse_btn_up(button_mask);
}

esp_err_t hid_send_mouse_wheel(int8_t delta)
{
    return hid_mouse_wheel_delta(delta);
}

esp_err_t hid_send_mouse_wheel_h(int8_t delta)
{
    return hid_mouse_wheel_h_delta(delta);
}
