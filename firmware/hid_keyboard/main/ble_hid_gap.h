#pragma once

#include <stdint.h>
#include <stdbool.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* SIG HID Appearance: Keyboard = 0x03C1。
 * 注：plan 阶段1 写的「键盘+鼠标组合」是笔误，0x03C1 即标准「键盘」外观，
 * 本期（阶段1）为纯键盘，使用 0x03C1 即可被手机识别为键盘。 */
#define HID_APPEARANCE_KEYBOARD  0x03C1

/* 连接 / 加密状态，供 1.5 发送门控使用 */
extern bool hid_dev_connected;
extern bool hid_dev_encrypted;

/* 由 HID 层在加密完成后启动发送任务（1.5 实现；此处先声明） */
void ble_hid_task_start_up(void);

/* 初始化 BT 控制器 + NimBLE 主机栈（不启动广播；广播由 HID 层 START 事件触发） */
esp_err_t ble_hid_gap_init(uint8_t mode);

/* 配置广播数据（设备名 / Appearance / HID UUID）+ 安全 / Bonding 参数（1.2 核心） */
esp_err_t ble_hid_adv_init(uint16_t appearance, const char *device_name);

/* 开始 / 重启广播（上电 START 事件与断线重连都走这里 → 1.4） */
esp_err_t ble_hid_adv_start(void);

#ifdef __cplusplus
}
#endif
