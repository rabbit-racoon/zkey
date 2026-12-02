#pragma once

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* 1.6 板载按钮测试输入初始化。
 * 配置 GPIO（内部上拉、下降沿中断），注册 ISR，并创建按钮处理任务。
 * ISR 仅向队列投递一个 dummy 字节；真正的发送（hid_send_key）在任务上下文执行，
 * 严格遵守「BLE 发送不能在中断里做」的约束（见 phase1 §1.6）。
 * 多次调用安全（内部幂等）。 */
esp_err_t button_input_init(void);

#ifdef __cplusplus
}
#endif
