/*
 * cdc_rx.c — 阶段 3.4：USB CDC(COM3) 接收与二进制帧解析
 *
 * 取代 1.7/2.4 的 serial_test.c（ASCII 人工通道），但**保留 ASCII 通道作为调试后门**：
 *   - 收到 0xAA               → 进入二进制帧解析状态机（WAIT_SYNC → CMD → LEN → PAYLOAD → CHK）；
 *   - 收到非 0xAA 且可打印    → 走旧的 ASCII 路径（单字符打字 + '\' 转义鼠标命令 + \i \R \c 诊断）。
 * 双模安全性：0xAA 不是可打印 ASCII、也不是转义前缀 '\'(0x5C)，且 ASCII 只在 WAIT_SYNC 态被调用，
 * 因此帧中间的字节绝不会漏进 ASCII 通道（已实测：发 PING 到旧固件只回 "unsupported char 0xaa ignored"）。
 *
 * 与 PC 端 crate 的一致性约定（**极易写歪，改动前先读 lib.rs 顶部契约**）：
 *   - CHK = XOR(0xAA, CMD, LEN, PAYLOAD)，**含 sync 与 LEN**；
 *   - 校验失败 / 长度非法 / 未知 CMD：**只丢 1 字节回到 WAIT_SYNC**，绝不丢整段（否则吃掉后随真帧）；
 *   - 未知 CMD 在收到该字节瞬间即 NACK（早判，与 Rust Decoder 行为一致）。
 *
 * 上行（DEV→PC）与 ESP_LOG 共用 COM3 的 stdout：帧以 0xAA 开头，PC 端按同一状态机解析即可，
 * 日志文本会因 CHK 不匹配被自动丢弃（阶段 5 的 serial-com 同样如此）。
 */

#include <string.h>
#include <stdio.h>
#include <unistd.h>
#include <errno.h>
#include <sys/types.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "esp_system.h"      // esp_restart()（诊断命令 '\R'）
#include "esp_vfs_common.h"  // esp_line_endings_t（关闭 RX 行结束转换，见 cdc_rx_init）
#include "driver/usb_serial_jtag_vfs.h"  // usb_serial_jtag_vfs_set_rx_line_endings()
#include "host/ble_store.h"  // ble_store_clear（命令 '\c' 清绑定）
#include "ble_hid.h"
#include "ble_hid_gap.h"     // hid_dev_connected / hid_dev_encrypted（PONG status / 诊断 '\i'）
#include "cdc_rx.h"

static const char *TAG = "CDC_RX";

/* ---- ASCII 调试通道（1.7 / 2.4 保留）---- */
#define SERIAL_ESC_CHAR   '\\'
#define MOUSE_STEP_SMALL  10
#define MOUSE_STEP_LARGE  50

/* ---- 帧解析状态机 ---- */
typedef enum {
    WAIT_SYNC,
    RX_CMD,
    RX_LEN,
    RX_PAYLOAD,
    RX_CHK
} rx_state_t;

static rx_state_t s_state = WAIT_SYNC;
static uint8_t    s_cmd   = 0;
static uint8_t    s_len   = 0;
static uint8_t    s_idx   = 0;
static uint8_t    s_chk   = 0;
static uint8_t    s_payload[CDC_MAX_PAYLOAD];
static bool       s_esc   = false;      /* ASCII 转义态（'\' 已收到） */
static bool       s_started = false;

/* 前向声明 */
static void cdc_tx_frame(uint8_t cmd, const uint8_t *payload, size_t len);
static void cdc_nack(uint8_t err, uint8_t orig_cmd);
static void cdc_frame_dispatch(uint8_t cmd, const uint8_t *payload, uint8_t len);
static void ascii_feed(char c);
static void handle_mouse_cmd(char c);

/* ------------------------------------------------------------------ *
 * 上行：DEV → PC                                                      *
 * ------------------------------------------------------------------ */

static void cdc_tx_frame(uint8_t cmd, const uint8_t *payload, size_t len)
{
    uint8_t buf[4 + CDC_MAX_PAYLOAD];
    buf[0] = CDC_SYNC;
    buf[1] = cmd;
    buf[2] = (uint8_t)len;
    if (len > 0) {
        memcpy(&buf[3], payload, len);
    }
    uint8_t chk = CDC_SYNC ^ cmd ^ (uint8_t)len;
    for (size_t i = 0; i < len; i++) {
        chk ^= payload[i];
    }
    buf[3 + len] = chk;

    /* 与 ESP_LOG 同一端点（COM3 stdout）；PC 端按 0xAA 前缀辨认帧。
     *
     * ⚠️⚠️ 必须 fsync：**fflush(stdout) 对这里无效**（我们绕过了 stdio 直接用 write）。
     * 本机是 ESP32-C3 原生 USB Serial/JTAG 控制台，其 VFS 写路径为
     * usb_serial_jtag_tx_char_no_driver()：逐字节写进硬件 TX FIFO，
     * **只有遇到 '\n' 才调用 usb_serial_jtag_ll_txfifo_flush() 把它推给主机**
     * （见 esp_driver_usb_serial_jtag/src/usb_serial_jtag_vfs.c）。
     * 二进制帧里通常没有 '\n'，于是帧字节会一直卡在 TX FIFO，
     * 直到下一条 ESP_LOG 的换行符顺手把它们带出来——表现为「响应延迟一整拍」：
     * 日志文本准时到，帧字节却迟到好几条命令。
     * fsync(STDOUT_FILENO) → usb_serial_jtag_fsync() → usb_serial_jtag_ll_txfifo_flush()，
     * 这才是把短包真正推出去的正确 API。阶段 3.7 实测定位。
     */
    ssize_t w = write(STDOUT_FILENO, buf, 4 + len);
    int fs = fsync(STDOUT_FILENO);
    if (w < 0) {
        ESP_LOGW(TAG, "tx frame failed (cmd=0x%02x)", cmd);
    } else if (fs != 0) {
        ESP_LOGW(TAG, "tx frame not flushed (cmd=0x%02x)", cmd);
    }
}

static void cdc_nack(uint8_t err, uint8_t orig_cmd)
{
    uint8_t p[2] = { err, orig_cmd };
    ESP_LOGW(TAG, "NACK err=0x%02x for cmd=0x%02x", err, orig_cmd);
    cdc_tx_frame(CMD_NACK, p, sizeof(p));
}

/* PING → PONG(status)：bit0=connected, bit1=encrypted */
static void cdc_send_pong(void)
{
    uint8_t status = 0;
    if (hid_dev_connected) {
        status |= PONG_CONNECTED;
    }
    if (hid_dev_encrypted) {
        status |= PONG_ENCRYPTED;
    }
    ESP_LOGI(TAG, "PING -> PONG status=0x%02x (connected=%d encrypted=%d)",
             status, (int)hid_dev_connected, (int)hid_dev_encrypted);
    cdc_tx_frame(CMD_PONG, &status, 1);
}

/* ------------------------------------------------------------------ *
 * 命令校验                                                            *
 * ------------------------------------------------------------------ */

/* PC→DEV 合法命令集合（封闭）：0x7C NACK / 0x7F PONG 是 DEV→PC 方向，收到即判未知 */
static bool cdc_cmd_valid(uint8_t cmd)
{
    switch (cmd) {
    case CMD_KEY_DOWN:
    case CMD_KEY_UP:
    case CMD_MOUSE_MOVE:
    case CMD_MOUSE_BTN:
    case CMD_WHEEL:
    case CMD_WHEEL_H:
    case CMD_CONSUMER:
    case CMD_RELEASE_ALL:
    case CMD_PING:
        return true;
    default:
        return false;
    }
}

/* 各 CMD 要求的 payload 长度（与 Rust Frame::new 的语义校验一致） */
static bool cdc_len_matches_cmd(uint8_t cmd, uint8_t len)
{
    switch (cmd) {
    case CMD_KEY_DOWN:
    case CMD_KEY_UP:
    case CMD_MOUSE_BTN:
        return len == 2;
    case CMD_MOUSE_MOVE:
        return len == 5;
    case CMD_WHEEL:
    case CMD_WHEEL_H:
        return len == 1;
    case CMD_CONSUMER:
        return len == 2;
    case CMD_RELEASE_ALL:
    case CMD_PING:
        return len == 0;
    default:
        return false;
    }
}

/* ------------------------------------------------------------------ *
 * 帧分派                                                              *
 * ------------------------------------------------------------------ */

static int16_t le_i16(const uint8_t *p)
{
    return (int16_t)(((uint16_t)p[0]) | (((uint16_t)p[1]) << 8));
}

static void cdc_frame_dispatch(uint8_t cmd, const uint8_t *p, uint8_t len)
{
    ESP_LOGI(TAG, "RX frame cmd=0x%02x len=%u", cmd, (unsigned)len);

    if (!cdc_len_matches_cmd(cmd, len)) {
        cdc_nack(ERR_LEN_TOO_LONG, cmd);   /* 长度与 CMD 语义不符（03 兼表此意） */
        return;
    }

    switch (cmd) {
    case CMD_KEY_DOWN: {   /* modifier(1) + keycode(1) */
        esp_err_t r = hid_key_down(p[0], p[1]);
        if (r == ESP_ERR_NO_MEM) {
            cdc_nack(ERR_KBD_FULL, cmd);   /* 6KRO 槽满 */
        }
        break;
    }
    case CMD_KEY_UP:
        hid_key_up(p[0], p[1]);
        break;
    case CMD_MOUSE_MOVE: {  /* buttons(1) + dx(int16) + dy(int16) */
        int16_t dx = le_i16(&p[1]);
        int16_t dy = le_i16(&p[3]);
        ESP_LOGI(TAG, "  move buttons=0x%02x dx=%d dy=%d", p[0], (int)dx, (int)dy);
        hid_mouse_move_with_buttons(p[0], dx, dy);
        break;
    }
    case CMD_MOUSE_BTN: {   /* mask(1) + state(1) */
        if (p[1]) {
            ESP_LOGI(TAG, "  btn down mask=0x%02x", p[0]);
            hid_mouse_btn_down(p[0]);
        } else {
            ESP_LOGI(TAG, "  btn up mask=0x%02x", p[0]);
            hid_mouse_btn_up(p[0]);
        }
        break;
    }
    case CMD_WHEEL:
        ESP_LOGI(TAG, "  wheel %d", (int)(int8_t)p[0]);
        hid_mouse_wheel_delta((int8_t)p[0]);
        break;
    case CMD_WHEEL_H:
        ESP_LOGI(TAG, "  wheel_h(AC Pan) %d", (int)(int8_t)p[0]);
        hid_mouse_wheel_h_delta((int8_t)p[0]);
        break;
    case CMD_CONSUMER:
        /* 阶段 3 仅编码不实现：加它要改 Report Map 且 MAX_RPTS 3→4，必须重配对（见 phase3 附 2） */
        ESP_LOGW(TAG, "  CONSUMER usage=0x%04X not supported in phase 3",
                 (unsigned)le_i16(p));
        cdc_nack(ERR_UNSUPPORTED_CMD, cmd);
        break;
    case CMD_RELEASE_ALL:
        ESP_LOGI(TAG, "  release all (keyboard + mouse)");
        hid_key_release_all();
        hid_mouse_release_all();
        break;
    case CMD_PING:
        cdc_send_pong();
        break;
    default:
        cdc_nack(ERR_UNKNOWN_CMD, cmd);
        break;
    }
}

/* ------------------------------------------------------------------ *
 * 帧解析状态机（逐字节）                                                *
 * ------------------------------------------------------------------ */

static void cdc_rx_byte(uint8_t b)
{
    switch (s_state) {
    case WAIT_SYNC:
        if (b == CDC_SYNC) {
            s_chk = CDC_SYNC;          /* CHK 含 sync —— 起算点，漏了就与 PC 端对不上 */
            s_state = RX_CMD;
        } else {
            ascii_feed((char)b);       /* 非帧：旧 ASCII 调试通道 */
        }
        break;

    case RX_CMD:
        if (!cdc_cmd_valid(b)) {       /* 早判：不等收完整帧 */
            cdc_nack(ERR_UNKNOWN_CMD, b);
            s_state = WAIT_SYNC;
            return;
        }
        s_cmd = b;
        s_chk ^= b;
        s_state = RX_LEN;
        break;

    case RX_LEN:
        if (b > CDC_MAX_PAYLOAD) {
            cdc_nack(ERR_LEN_TOO_LONG, s_cmd);
            s_state = WAIT_SYNC;
            return;
        }
        s_len = b;
        s_idx = 0;
        s_chk ^= b;
        s_state = (s_len == 0) ? RX_CHK : RX_PAYLOAD;
        break;

    case RX_PAYLOAD:
        s_payload[s_idx++] = b;
        s_chk ^= b;
        if (s_idx >= s_len) {
            s_state = RX_CHK;
        }
        break;

    case RX_CHK:
        if (b != s_chk) {
            ESP_LOGW(TAG, "bad checksum: got 0x%02x want 0x%02x (cmd=0x%02x)", b, s_chk, s_cmd);
            cdc_nack(ERR_BAD_CHKSUM, s_cmd);
        } else {
            cdc_frame_dispatch(s_cmd, s_payload, s_len);
        }
        s_state = WAIT_SYNC;          /* 无论成败都只丢 1 字节后重新同步 */
        break;

    default:
        s_state = WAIT_SYNC;
        break;
    }
}

/* ------------------------------------------------------------------ *
 * ASCII 调试通道（1.7 打字 + 2.4 鼠标转义命令，原样保留）                    *
 * ------------------------------------------------------------------ */

/* ASCII 字符 -> HID keycode（USB HID Usage ID）；返回 0 表示不支持 */
static uint8_t ascii_to_keycode(char c)
{
    if (c >= 'a' && c <= 'z') {
        return (uint8_t)(0x04 + (c - 'a'));
    }
    if (c >= 'A' && c <= 'Z') {
        return (uint8_t)(0x04 + (c - 'A'));   /* 统一发小写：不按 Shift */
    }
    if (c >= '1' && c <= '9') {
        return (uint8_t)(0x1E + (c - '1'));
    }
    if (c == '0') {
        return 0x27;
    }
    if (c == ' ') {
        return 0x2C;
    }
    return 0;
}

static void handle_mouse_cmd(char c)
{
    switch (c) {
    case 'a':
        ESP_LOGI(TAG, "mouse cmd 'a': move dx=%d dy=0", -MOUSE_STEP_SMALL);
        hid_send_mouse_move(-MOUSE_STEP_SMALL, 0);
        break;
    case 'd':
        ESP_LOGI(TAG, "mouse cmd 'd': move dx=%d dy=0", MOUSE_STEP_SMALL);
        hid_send_mouse_move(MOUSE_STEP_SMALL, 0);
        break;
    case 'w':
        ESP_LOGI(TAG, "mouse cmd 'w': move dx=0 dy=%d", -MOUSE_STEP_SMALL);
        hid_send_mouse_move(0, -MOUSE_STEP_SMALL);
        break;
    case 's':
        ESP_LOGI(TAG, "mouse cmd 's': move dx=0 dy=%d", MOUSE_STEP_SMALL);
        hid_send_mouse_move(0, MOUSE_STEP_SMALL);
        break;
    case 'A':
        ESP_LOGI(TAG, "mouse cmd 'A': move dx=%d dy=0", -MOUSE_STEP_LARGE);
        hid_send_mouse_move(-MOUSE_STEP_LARGE, 0);
        break;
    case 'D':
        ESP_LOGI(TAG, "mouse cmd 'D': move dx=%d dy=0", MOUSE_STEP_LARGE);
        hid_send_mouse_move(MOUSE_STEP_LARGE, 0);
        break;
    case 'W':
        ESP_LOGI(TAG, "mouse cmd 'W': move dx=0 dy=%d", -MOUSE_STEP_LARGE);
        hid_send_mouse_move(0, -MOUSE_STEP_LARGE);
        break;
    case 'S':
        ESP_LOGI(TAG, "mouse cmd 'S': move dx=0 dy=%d", MOUSE_STEP_LARGE);
        hid_send_mouse_move(0, MOUSE_STEP_LARGE);
        break;
    case 'l':
        ESP_LOGI(TAG, "mouse cmd 'l': click left");
        hid_send_mouse_click(HID_BTN_LEFT);
        break;
    case 'r':
        ESP_LOGI(TAG, "mouse cmd 'r': click right");
        hid_send_mouse_click(HID_BTN_RIGHT);
        break;
    case 'm':
        ESP_LOGI(TAG, "mouse cmd 'm': click middle");
        hid_send_mouse_click(HID_BTN_MIDDLE);
        break;
    case '+':
        ESP_LOGI(TAG, "mouse cmd '+': wheel +1");
        hid_send_mouse_wheel(1);
        break;
    case '-':
        ESP_LOGI(TAG, "mouse cmd '-': wheel -1");
        hid_send_mouse_wheel(-1);
        break;
    case 'i':
        ESP_LOGI(TAG, "diag: connected=%d encrypted=%d",
                 (int)hid_dev_connected, (int)hid_dev_encrypted);
        ble_hid_dump_report_map();
        break;
    case 'R':
        ESP_LOGW(TAG, "diag: restarting device by user command");
        vTaskDelay(pdMS_TO_TICKS(50));
        esp_restart();
        break;
    case 'T':
        /* 阶段 3.7：TX 自检模式开关。
         * 开启后绕过「已连接且已加密」门控：键鼠状态位图照常更新、报告照常合成并打印，
         * 但不调用 esp_hidd_dev_input_set()（没有 BLE 链路时它必然失败）。
         * 用途：手机未连接时验证 3.5/3.6 的报告合成逻辑；连机验证时务必关掉。 */
        {
            bool on = !ble_hid_tx_selftest();
            ble_hid_set_tx_selftest(on);
            ESP_LOGW(TAG, "diag: TX selftest mode %s (%s)",
                     on ? "ON" : "OFF",
                     on ? "compose+log, NOT transmitted" : "normal gated transmit");
        }
        break;
    case 'c':
        /* 清绑定：删除本设备所有 BLE 配对记录后重启，配合手机端「忘记设备」彻底清陈旧 bond。
         * 用 ble_store_clear() 安全清空整个存储（ble_store_util_delete_all 传 NULL key 在 v6.1 会崩溃）。 */
        ESP_LOGW(TAG, "diag: clearing all bonded peers (ble_store_clear) then restart");
        ble_store_clear();
        ESP_LOGW(TAG, "diag: bonds cleared, restarting");
        vTaskDelay(pdMS_TO_TICKS(50));
        esp_restart();
        break;
    case SERIAL_ESC_CHAR:
        ESP_LOGI(TAG, "escaped literal '\\' -> keycode 0x31");
        hid_send_key(0, 0x31);
        break;
    default:
        ESP_LOGW(TAG, "unknown mouse cmd 0x%02x ('%c') ignored",
                 (unsigned char)c, (c >= 0x20 && c < 0x7f) ? c : '?');
        break;
    }
}

/*
 * ASCII 通道入口：仅在帧状态机处于 WAIT_SYNC 且字节非 0xAA 时被调用。
 * 注意：'\n' / '\r' 的忽略逻辑**只在 ASCII 路径内生效**——若在喂给状态机前过滤，
 * 会破坏 payload 中恰好含 0x0A/0x0D 的二进制帧（例如 dx=10 或 CHK=0x0D）。
 */
static void ascii_feed(char c)
{
    if (c == '\n' || c == '\r') {
        return;
    }

    if (s_esc) {
        s_esc = false;                 /* 无论命令是否合法，一律退出转义态 */
        handle_mouse_cmd(c);
        return;
    }
    if (c == SERIAL_ESC_CHAR) {
        s_esc = true;
        return;
    }

    uint8_t kc = ascii_to_keycode(c);
    if (kc == 0) {
        ESP_LOGW(TAG, "unsupported char 0x%02x ignored", (uint8_t)c);
        return;
    }
    char disp = (c >= 0x20 && c < 0x7f) ? c : '?';
    ESP_LOGI(TAG, "recv '%c' -> keycode 0x%02x, sending", disp, kc);
    hid_send_key(0, kc);
}

/* ------------------------------------------------------------------ *
 * 接收任务                                                            *
 * ------------------------------------------------------------------ */

static void cdc_rx_task(void *arg)
{
    (void)arg;
    uint8_t ch;

    ESP_LOGI(TAG, "cdc_rx task started; binary frames (0xAA ...) + ASCII debug cmds on USB CDC (COM3)");
    ESP_LOGI(TAG, "ascii cmds: \\a\\d\\w\\s(10px) \\A\\D\\W\\S(50px) \\l\\r\\m(click) \\+\\-(wheel) \\\\(literal)"
                  " \\i(diag) \\T(tx selftest toggle) \\R(reboot) \\c(clear bonds+reboot)");
    for (;;) {
        ssize_t n = read(STDIN_FILENO, &ch, 1);
        if (n > 0) {
            cdc_rx_byte(ch);           /* 帧与 ASCII 双模由状态机内部区分 */
        } else if (n < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK) {
                vTaskDelay(pdMS_TO_TICKS(10));
                continue;
            }
            ESP_LOGE(TAG, "read stdin error: %d", errno);
            vTaskDelay(pdMS_TO_TICKS(100));
        }
    }
}

esp_err_t cdc_rx_init(void)
{
    if (s_started) {
        ESP_LOGW(TAG, "cdc_rx already started, skip");
        return ESP_OK;
    }

    /*
     * ⚠️⚠️ 必须关闭 USB Serial/JTAG 的 **RX 行结束转换**（阶段 6 真机验收暴露的阻断性 BUG）。
     *
     * 现象：PC 发 `AA 01 02 00 0D A4`（KEY_DOWN 'j'，keycode=0x0D）时，固件回
     *       "bad checksum: got 0xa4 want 0xa3" —— 收到的 CHK(A4) 是对的，但固件自己
     *       算成 A3，反推它认为 payload 末字节是 **0x0A 而不是 0x0D**：
     *       `\r`(0x0D) 在到达 read() 之前就被悄悄改写成了 `\n`(0x0A)。
     *
     * 根因（esp_driver_usb_serial_jtag/src/usb_serial_jtag_vfs.c 的 read 路径）：
     *       if (c == '\r') {
     *           if (rx_mode == ESP_LINE_ENDINGS_CR)   c = '\n';        // 直接替换 → 破坏
     *           else if (rx_mode == ESP_LINE_ENDINGS_CRLF) { ... }     // look-ahead：
     *               // 若下一字节是 '\n' 则丢弃 '\r'，同样破坏
     *       }
     *       只有 **ESP_LINE_ENDINGS_LF** 对 '\r' 不进任何分支、原样返回。
     *
     * 严重性：协议是**不转义**的，因此**任何**含 0x0D 的字节都会被破坏——不止 'j'：
     *   - 'j'(0x0D)、'g'(0x0A 受 CRLF 分支影响) 等按键；
     *   - 鼠标 dx/dy 的低字节恰为 0x0D（很常见）；
     *   - CHK 本身算出来是 0x0D 的帧（约 1/256）。
     *   表现为随机丢键 / 鼠标跳动 / NACK(err=0x02)。
     *
     * 注意：本文件的 ascii_feed() 里对 '\n'/'\r' 的忽略是 ASCII 通道内的正常行为，
     * 与此处无关——问题出在 VFS 层、在字节喂给状态机**之前**就已被改写。
     */
    usb_serial_jtag_vfs_set_rx_line_endings(ESP_LINE_ENDINGS_LF);
    ESP_LOGI(TAG, "usb serial jtag RX line-ending conversion DISABLED (binary-safe: 0x0D/0x0A pass through)");

    BaseType_t r = xTaskCreate(cdc_rx_task, "cdc_rx", 4096, NULL, 10, NULL);
    if (r != pdPASS) {
        ESP_LOGE(TAG, "create cdc_rx_task failed");
        return ESP_FAIL;
    }
    s_started = true;
    return ESP_OK;
}
