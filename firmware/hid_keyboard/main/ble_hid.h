#pragma once

#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ---- 阶段 2.1 报告标识常量（与 hid_combo_report_map 中的 0x85 严格对应）---- */
#define HID_MAP_INDEX          0        /* 单一组合 report map，恒为 0 */
#define HID_RPT_ID_KEYBOARD    1        /* 键盘 Report ID（map 中 0x85, 0x01） */
#define HID_RPT_ID_MOUSE       2        /* 鼠标 Report ID（map 中 0x85, 0x02） */
#define KEYBOARD_REPORT_LEN    8        /* modifier + reserved + 6 keycodes（不含 Report ID 前缀） */
#define MOUSE_REPORT_LEN       5        /* buttons + dx + dy + wheel(纵向) + wheel_h(横向/AC Pan)（不含 Report ID 前缀） */

/* 鼠标按键位（对应报告 buttons 字节 bit0/bit1/bit2） */
#define HID_BTN_LEFT           0x01
#define HID_BTN_RIGHT          0x02
#define HID_BTN_MIDDLE         0x04

/* 初始化 HID 设备（注册 GATT HID 服务 + 键鼠组合 Report Map → 1.3 / 2.1），
 * 并注册事件回调（START→广播，DISCONNECT→重启广播 → 1.4）。 */
esp_err_t ble_hid_init(void);

/* 2.1 自检：解析一次组合 Report Map 并打印报告项（键盘 id=1 / 鼠标 id=2）与链路状态。
 * 供串口诊断命令 '\i' 调用，便于随时复核 Report Map 是否被正确识别。 */
void ble_hid_dump_report_map(void);

/* ---- 阶段 3.5：键盘状态位图（帧驱动）----
 *
 * 阶段 1.5 的 hid_send_key() 是「按下→保持→抬起」一体式；帧协议下 KEY_DOWN/KEY_UP 是
 * 两个独立事件，故固件必须维护 8 字节键盘报告状态：
 *     s_kbd_report = [ modifier(1) | reserved(1) | keycode0..5(6) ]  （6KRO 上限）
 * 每次状态变化（按下或抬起）都要发一份完整报告，否则手机端会出现「键不释放/重复输入」。
 *
 * 门控：与 hid_send_key 一致（connected && encrypted）；门控不通过时**不修改状态**
 * （避免未连接期间残留幽灵按键）。
 *
 * 返回：ESP_OK / ESP_ERR_INVALID_STATE（门控未过或发送失败）/ ESP_ERR_NO_MEM（6 键槽满）。
 */
esp_err_t hid_key_down(uint8_t modifier, uint8_t keycode);
esp_err_t hid_key_up(uint8_t modifier, uint8_t keycode);
esp_err_t hid_key_release_all(void);   /* 清空并发送空报告（防卡键） */
void      hid_key_send_current(void);  /* 按当前状态立即发一份报告 */

/* 1.5 / 2.2 实现：发送一个键盘 HID 报告（modifier + 单个 keycode）。
 * 内部 = hid_key_down() → 保持 HID_KEY_HOLD_MS → hid_key_up()（一体式，供 ASCII/按钮路径）。
 * 注意：内含 vTaskDelay，只能从任务上下文调用（勿在 ISR / GAP 回调里调用）。 */
void hid_send_key(uint8_t modifier, uint8_t keycode);

/* ---- 阶段 2.3 鼠标报告发送 ----
 * 全部与键盘共用同一套门控（connected && encrypted），未就绪时丢弃并告警。
 * 除 hid_send_mouse_move() 外均含 vTaskDelay，只能从任务上下文调用。
 */

/* 底层：直接发一份完整鼠标报告（buttons 由调用方给定；dx/dy 会饱和钳位到 int8；
 * wheel=纵向滚轮；wheel_h=横向滚轮/AC Pan。阶段 8 新增 wheel_h 以支持触控板两指左右滑动）。 */
esp_err_t hid_send_mouse(uint8_t buttons, int16_t dx, int16_t dy, int8_t wheel, int8_t wheel_h);

/* 相对位移：单帧即完成（相对量无需「抬起」），函数内不做延时，适合高频调用。 */
esp_err_t hid_send_mouse_move(int16_t dx, int16_t dy);

/* 点击：按下 → 保持 HID_BTN_HOLD_MS → 抬起（button_mask 取 HID_BTN_*）。 */
esp_err_t hid_send_mouse_click(uint8_t button_mask);

/* 滚轮：发一帧 wheel=delta（正为前滚）。 */
esp_err_t hid_send_mouse_wheel(int8_t delta);
/* 横向滚轮：发一帧 wheel_h=delta（正为右滚；对应 HID AC Pan）。阶段 8 新增。 */
esp_err_t hid_send_mouse_wheel_h(int8_t delta);

/* ---- 阶段 3.6：鼠标按键位图（帧驱动）----
 * 维护 s_mouse_buttons 位图，使「拖拽」成立：BTN down 之后连发 MOVE 时按键位仍在。
 * MOUSE_MOVE 帧的 buttons 字段会与内部位图做 **OR** 后再发送。
 */
esp_err_t hid_mouse_btn_down(uint8_t mask);
esp_err_t hid_mouse_btn_up(uint8_t mask);
esp_err_t hid_mouse_move_with_buttons(uint8_t buttons, int16_t dx, int16_t dy);
esp_err_t hid_mouse_wheel_delta(int8_t delta);
esp_err_t hid_mouse_wheel_h_delta(int8_t delta);  /* 横向滚轮：累积 s_mouse_buttons 位图后发（阶段 8） */
esp_err_t hid_mouse_release_all(void);   /* 清位图并发 buttons=0 的一帧 */
uint8_t   hid_mouse_btn_state(void);

/* ---- 阶段 3.7：TX 自检模式（调试专用，默认关闭）----
 *
 * 开启后发送门控（connected && encrypted）被**绕过**：键鼠状态位图照常更新、报告照常合成，
 * 打印内容也与真实发送完全一致，但**不调用 esp_hidd_dev_input_set()**——
 * 无 BLE 链路时该函数会失败，且即便成功也会打扰正在调试的手机。
 *
 * 存在的理由：2.6 手机验收延后（§2.8），若报告内容的验证也必须连机，
 * 阶段 3 就永远卡在「等手机」上。有了它，3.5/3.6 的**报告合成正确性**可纯设备侧闭环；
 * 手机连上后关掉它（'\T'），同一套序列再跑一遍即可验证真实链路。
 *
 * 由串口 ASCII 调试命令 '\T' 开关；自检态的日志一律带 (SELFTEST) 后缀，绝不会与真实发送混淆。
 */
void ble_hid_set_tx_selftest(bool on);
bool ble_hid_tx_selftest(void);

#ifdef __cplusplus
}
#endif
