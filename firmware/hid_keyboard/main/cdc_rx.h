#pragma once

#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/*
 * 阶段 3.4：USB CDC(COM3) 接收 —— 二进制帧解析（替代 1.7 的 serial_test.c）
 *
 * 协议规格的**单一事实来源**在 PC 端 crate：`pc-app/serial-protocol/src/lib.rs` 顶部文档注释。
 * 改协议必须同步三处：①该 crate 文档注释 ②`docs/phase3.md` 附 1 ③本文件宏。
 *
 * 帧： 0xAA | CMD | LEN | PAYLOAD | CHK
 * CHK = XOR(0xAA, CMD, LEN, PAYLOAD)   // 含 sync、含 LEN
 */

#define CDC_SYNC            0xAA
#define CDC_MAX_PAYLOAD     8

/* ---- 命令字 ---- */
#define CMD_KEY_DOWN        0x01
#define CMD_KEY_UP          0x02
#define CMD_MOUSE_MOVE      0x03
#define CMD_MOUSE_BTN       0x04
#define CMD_WHEEL           0x05
#define CMD_WHEEL_H         0x08   /* 横向滚轮（AC Pan，触控板两指左右滑动，阶段 8 新增） */
#define CMD_CONSUMER        0x06
#define CMD_RELEASE_ALL     0x07
#define CMD_NACK            0x7C
#define CMD_PING            0x7E
#define CMD_PONG            0x7F

/* ---- NACK 错误码 ---- */
#define ERR_UNKNOWN_CMD     0x01
#define ERR_BAD_CHKSUM      0x02
#define ERR_LEN_TOO_LONG    0x03    /* LEN > MAX_PAYLOAD 或 LEN 与 CMD 语义不符 */
#define ERR_UNSUPPORTED_CMD 0x04    /* 命令已定义但本阶段未实现（如 CONSUMER） */
#define ERR_KBD_FULL        0x05    /* 6 键槽满（6KRO 上限） */

/* ---- PONG status 位 ---- */
#define PONG_CONNECTED      0x01
#define PONG_ENCRYPTED      0x02

/* 启动接收任务：从 USB CDC(COM3) 逐字节读取，解析二进制帧；
 * 非 0xAA 字节仍走 1.7/2.4 的 ASCII 人工调试通道（双模并存）。 */
esp_err_t cdc_rx_init(void);

#ifdef __cplusplus
}
#endif
