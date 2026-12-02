/*
 * hid_keyboard_main.c — 阶段 1.2 入口（ESP32-C3 BLE HID 键盘固件）
 *
 * 启动流程：
 *   1) NVS 初始化（配对 / 绑定信息持久化所需，见 1.2）
 *   2) BLE HID GAP 初始化（控制器 + NimBLE 主机栈）
 *   3) 配置广播数据：设备名 "ZKey"、Appearance 0x03C1(键盘)、
 *      HID UUID(0x1812)，并开启 LE Security / Bonding（1.2 核心）
 *   4) 初始化 HID 设备：注册 GATT HID 服务 + 键盘 Report Map（1.3）
 *   5) 配置绑定信息持久化到 NVS
 *   6) 启动 NimBLE 主机任务 → 触发 ESP_HIDD_START_EVENT → 开始广播（1.4）
 */

#include <stdio.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "nvs_flash.h"
#include "esp_bt.h"
#include "host/ble_hs.h"
#include "host/ble_store.h"
#include "nimble/nimble_port.h"
#include "nimble/nimble_port_freertos.h"
#include "ble_hid_gap.h"
#include "ble_hid.h"
#include "button_input.h"
#include "cdc_rx.h"

static const char *TAG = "HID_KB_MAIN";

/* ble_store_config_init 在 NimBLE 头里未暴露原型，按示例手动声明 */
void ble_store_config_init(void);

static void ble_hid_host_task(void *param)
{
    ESP_LOGI(TAG, "BLE Host Task Started");
    /* 仅在 nimble_port_stop() 后才返回 */
    nimble_port_run();
    nimble_port_freertos_deinit();
}

void app_main(void)
{
    esp_err_t ret;

    /* 1) NVS：配对 / 绑定持久化 */
    ret = nvs_flash_init();
    if (ret == ESP_ERR_NVS_NO_FREE_PAGES || ret == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        ret = nvs_flash_init();
    }
    ESP_ERROR_CHECK(ret);

    ESP_LOGI(TAG, "init BLE HID GAP (mode=BLE)");
    ret = ble_hid_gap_init(ESP_BT_MODE_BLE);
    ESP_ERROR_CHECK(ret);

    /* 2) 配置广播：设备名 / Appearance / HID UUID + Bonding（1.2 核心） */
    ESP_LOGI(TAG, "config adv: name=ZKey, appearance=0x03C1, bonding on");
    ret = ble_hid_adv_init(HID_APPEARANCE_KEYBOARD, "ZKey");
    ESP_ERROR_CHECK(ret);

    /* 3) 初始化 HID 设备（注册 GATT HID 服务 + 键鼠组合 Report Map，1.3 / 2.1） */
    ESP_LOGI(TAG, "init HID device (combo keyboard+mouse report map)");
    ret = ble_hid_init();
    ESP_ERROR_CHECK(ret);

    /* 3.1) 初始化板载按钮测试输入（1.6）：GPIO 中断 + 任务，按下循环发 A→B→C…
     * 发送能力由 hid_send_key() 内部「已连接 + 已加密」门控，未配对时仅告警。 */
    ESP_LOGI(TAG, "init on-board button test input (1.6)");
    ret = button_input_init();
    ESP_ERROR_CHECK(ret);

    /* 3.2) 初始化 CDC 接收（3.4 取代 1.7 的 serial_test）：从 USB CDC (COM3) 读字节，
     * 0xAA 开头按二进制帧解析，其余走 ASCII 调试通道（打字 + '\' 鼠标命令）。
     * 复用控制台 stdin（与日志同端点，全双工）；发送门控在 hid_key_* / hid_mouse_* 内部。 */
    ESP_LOGI(TAG, "init cdc rx (binary frames + ascii debug) (3.4)");
    ret = cdc_rx_init();
    ESP_ERROR_CHECK(ret);

    /* 4) 绑定信息持久化到 NVS */
    ble_store_config_init();
    ble_hs_cfg.store_status_cb = ble_store_util_status_rr;

    /* 5) 启动 NimBLE 主机任务 → START 事件 → 开始广播（1.4） */
    ESP_LOGI(TAG, "starting NimBLE host task");
    nimble_port_freertos_init(ble_hid_host_task);
}
