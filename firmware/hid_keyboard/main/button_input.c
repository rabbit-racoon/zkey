/*
 * button_input.c — 阶段 1.6 板载按钮测试输入
 *
 * 目标：用开发板 GPIO 按钮作为「无需 PC」的测试输入。
 * 每次按下（去抖后）发送一个字母：A→B→C… 循环，便于肉眼确认不丢键、无重复。
 *
 * 设计要点（见 phase1 §1.6 风险项）：
 *   - BLE/NimBLE 发送绝不能在中断里做；ISR 仅向队列投递一个 dummy 字节，
 *     真正调用 hid_send_key() 放在任务里。
 *   - 机械按键有抖动：ISR 可能连续触发多次。任务侧做两段去抖：
 *       (1) 收到事件后延迟 ~30ms 躲过抖动前沿；
 *       (2) 排空队列里同一次抖动带来的多余事件；
 *       (3) 确认引脚仍为低电平（按下态，按键按下=接地=低）；
 *       (4) 150ms 最小间隔门控，防长按/尾抖重复发送。
 *   - hid_send_key() 内部已门控「已连接 + 已加密」，未配对时仅告警不发送。
 */

#include <stdint.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "freertos/queue.h"
#include "driver/gpio.h"
#include "esp_log.h"
#include "ble_hid.h"

static const char *TAG = "BTN_INPUT";

/* 板载按钮 GPIO。默认用 ESP32-C3 开发板上的 BOOT 键（GPIO9，按下=低电平）。
 * 注意：BOOT 键在「复位时按住」会进入下载模式；本逻辑只在运行时短按，
 * 不影响下载。若你的板子用户键接在其它引脚，改这里即可。 */
#ifndef BUTTON_GPIO_NUM
#define BUTTON_GPIO_NUM  9
#endif

#define BTN_DEBOUNCE_MS       30
#define BTN_MIN_INTERVAL_MS   150
#define BTN_TASK_STACK_WORDS  2560

static QueueHandle_t s_button_q = NULL;
static bool s_button_started = false;
static uint8_t s_key_index = 0;
static TickType_t s_last_send_tick = 0;

static void IRAM_ATTR button_isr_handler(void *arg)
{
    uint8_t dummy = 1;
    BaseType_t higher_woken = pdFALSE;
    /* ISR 内禁止任何阻塞 / BLE 调用，仅投递事件到队列 */
    xQueueSendFromISR(s_button_q, &dummy, &higher_woken);
    if (higher_woken) {
        portYIELD_FROM_ISR();
    }
}

static void button_task(void *arg)
{
    uint8_t dummy;
    (void)arg;

    for (;;) {
        if (xQueueReceive(s_button_q, &dummy, portMAX_DELAY) != pdTRUE) {
            continue;
        }
        /* (1) 躲过抖动前沿 */
        vTaskDelay(pdMS_TO_TICKS(BTN_DEBOUNCE_MS));
        /* (2) 排空同一次抖动产生的多余事件 */
        while (xQueueReceive(s_button_q, &dummy, 0) == pdTRUE) {
            /* discard */
        }
        /* (3) 确认确实处于按下态（按键有效=低电平） */
        if (gpio_get_level(BUTTON_GPIO_NUM) != 0) {
            continue;
        }
        /* (4) 最小间隔门控：防长按自重复 / 尾抖 */
        TickType_t now = xTaskGetTickCount();
        if ((now - s_last_send_tick) < pdMS_TO_TICKS(BTN_MIN_INTERVAL_MS)) {
            continue;
        }
        s_last_send_tick = now;

        /* 循环发 A..Z */
        uint8_t ch = (uint8_t)('A' + (s_key_index % 26));
        s_key_index++;
        uint8_t keycode = (uint8_t)(0x04 + (ch - 'A'));  /* A = HID Usage 0x04 */
        ESP_LOGI(TAG, "button press -> send '%c' (keycode 0x%02x)", ch, keycode);
        hid_send_key(0, keycode);
    }
}

esp_err_t button_input_init(void)
{
    if (s_button_started) {
        return ESP_OK;   /* 幂等：避免重复创建任务 / 重复注册 ISR */
    }

    gpio_config_t io_conf = {
        .pin_bit_mask = (1ULL << BUTTON_GPIO_NUM),
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_NEGEDGE,   /* 按下（高->低）触发 */
    };
    esp_err_t ret = gpio_config(&io_conf);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "gpio_config failed: %d", ret);
        return ret;
    }

    s_button_q = xQueueCreate(10, sizeof(uint8_t));
    if (s_button_q == NULL) {
        ESP_LOGE(TAG, "button queue create failed");
        return ESP_FAIL;
    }

    ret = gpio_install_isr_service(0);   /* v6.1 起 ESP_INTR_FLAG_DEFAULT 已移除，0 即默认 */
    if (ret != ESP_OK && ret != ESP_ERR_INVALID_STATE) {
        /* ESP_ERR_INVALID_STATE 表示 ISR 服务已安装过（例如后续其它模块也装过），可忽略 */
        ESP_LOGE(TAG, "gpio_install_isr_service failed: %d", ret);
        return ret;
    }

    ret = gpio_isr_handler_add(BUTTON_GPIO_NUM, button_isr_handler, NULL);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "gpio_isr_handler_add failed: %d", ret);
        return ret;
    }

    BaseType_t tret = xTaskCreate(button_task, "button_task", BTN_TASK_STACK_WORDS,
                                 NULL, 10, NULL);
    if (tret != pdPASS) {
        ESP_LOGE(TAG, "button task create failed");
        return ESP_FAIL;
    }

    s_button_started = true;
    ESP_LOGI(TAG, "button input ready on GPIO%d (active-low, falling edge)", BUTTON_GPIO_NUM);
    return ESP_OK;
}
