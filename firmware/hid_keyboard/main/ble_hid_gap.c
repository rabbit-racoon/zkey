/*
 * ble_hid_gap.c — BLE-only NimBLE GAP 层（阶段 1.2 / 1.4）
 *
 * 职责：
 *   1.2  初始化 BT 控制器 + NimBLE 主机栈；
 *        在 ble_hid_adv_init() 中设置设备名 "ZKey"、Appearance 0x03C1，
 *        以及 LE Security / Bonding（配对信息持久化到 NVS）。
 *   1.4  由 HID 层 START 事件调用 ble_hid_adv_start() 上电即广播；
 *        断线后自动重启广播（见 nimble_hid_gap_event 的 DISCONNECT 处理，
 *        实际重连逻辑在 HID 事件回调里调用 ble_hid_adv_start）。
 *
 * 本文件是 examples/bluetooth/esp_hid_device 的 NimBLE 分支的精简版
 *（去掉 BT Classic / 双模 / 扫描部分），符号与调用方式以 ESP-IDF v6.1 为准。
 */

#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "esp_bt.h"
#include "host/ble_hs.h"
#include "nimble/nimble_port.h"
#include "host/ble_gap.h"
#include "host/ble_hs_adv.h"
#include "nimble/ble.h"
#include "host/ble_sm.h"
#include "host/ble_store.h"          // ble_store_util_status_rr / ble_store_util_delete_peer
#include "ble_hid_gap.h"

static const char *TAG = "BLE_HID_GAP";

static struct ble_hs_adv_fields adv_fields;
/* 广播中的 16-bit 服务 UUID：HID (0x1812) */
static ble_uuid16_t hid_svc_uuid = BLE_UUID16_INIT(0x1812);

/* 连接 / 加密状态（供 1.5 发送门控使用） */
bool hid_dev_connected = false;
bool hid_dev_encrypted = false;

/* 前向声明 */
static int nimble_hid_gap_event(struct ble_gap_event *event, void *arg);

/*
 * 1.2 安全 / Bonding 配置
 * 本设备无显示屏 / 键盘输入能力 → Just Works (No I/O) + 允许绑定。
 * 绑定信息由 NimBLE 写入 NVS（需 ble_store_config_init + store_status_cb），
 * 满足 plan §1「再连免重配对」的长期目标。
 */
static void configure_security(void)
{
    ble_hs_cfg.sm_io_cap = BLE_SM_IO_CAP_NO_IO;          // 无 IO 能力
    ble_hs_cfg.sm_bonding = 1;                          // 允许绑定
    ble_hs_cfg.sm_mitm = 0;                             // 无 IO 则 MITM 不可行
    ble_hs_cfg.sm_sc = 1;                               // Secure Connections
    /* 安全密钥分发（不对称设计，兼顾「自动重连」与「Android 输入可用」）：
     * - sm_their_key_dist 含 ID：让本机拿到手机的 IRK，手机重连用随机地址(RPA)时
     *   本机才能把 RPA 解析回绑定身份、取回 LTK 完成加密 -> 自动重连成功
     *   （只发 ENC 会导致重连 encryption failed; status=7）。
     * - sm_our_key_dist 只发 ENC（不带 ID）：本机继续用 PUBLIC 地址广播/绑定，
     *   与 ble_hid_adv_start() 的 BLE_OWN_ADDR_PUBLIC 一致 -> Android HID host
     *   能把「实时连接地址」与「绑定身份」对上，键盘/鼠标输入才会真正投递到应用。
     *   实测：our 也发 ID 时，Android 改按 RPA 记录本设备，出现
     *   「键盘被识别(软键盘消失)但敲不出字」的现象，故 our 侧退回纯 ENC。 */
    ble_hs_cfg.sm_our_key_dist = BLE_SM_PAIR_KEY_DIST_ENC;
    ble_hs_cfg.sm_their_key_dist = BLE_SM_PAIR_KEY_DIST_ID | BLE_SM_PAIR_KEY_DIST_ENC;
}

esp_err_t ble_hid_adv_init(uint16_t appearance, const char *device_name)
{
    memset(&adv_fields, 0, sizeof adv_fields);

    /* Flags: 通用可发现 + 不支持 BR/EDR（BLE-only） */
    adv_fields.flags = BLE_HS_ADV_F_DISC_GEN | BLE_HS_ADV_F_BREDR_UNSUP;

    /* Appearance（HID 键盘 0x03C1） */
    adv_fields.appearance = appearance;
    adv_fields.appearance_is_present = 1;

    /* 发射功率（由协议栈自动填充） */
    adv_fields.tx_pwr_lvl_is_present = 1;
    adv_fields.tx_pwr_lvl = BLE_HS_ADV_TX_PWR_LVL_AUTO;

    /* 完整设备名（"ZKey"） */
    adv_fields.name = (uint8_t *)device_name;
    adv_fields.name_len = strlen(device_name);
    adv_fields.name_is_complete = 1;

    /* 16-bit 服务 UUID：HID (0x1812)，让手机把它识别为 HID 设备 */
    adv_fields.uuids16 = &hid_svc_uuid;
    adv_fields.num_uuids16 = 1;
    adv_fields.uuids16_is_complete = 1;

    configure_security();
    return ESP_OK;
}

esp_err_t ble_hid_adv_start(void)
{
    int rc;
    struct ble_gap_adv_params adv_params;
    int32_t adv_duration_ms = BLE_HS_FOREVER;   // 持续广播，无超时

    rc = ble_gap_adv_set_fields(&adv_fields);
    if (rc != 0) {
        ESP_LOGE(TAG, "设置广播数据失败 rc=%d", rc);
        return ESP_FAIL;
    }

    memset(&adv_params, 0, sizeof adv_params);
    adv_params.conn_mode = BLE_GAP_CONN_MODE_UND;          // 可连接
    adv_params.disc_mode = BLE_GAP_DISC_MODE_GEN;          // 通用可发现
    adv_params.itvl_min = BLE_GAP_ADV_ITVL_MS(30);
    adv_params.itvl_max = BLE_GAP_ADV_ITVL_MS(50);

    rc = ble_gap_adv_start(BLE_OWN_ADDR_PUBLIC, NULL, adv_duration_ms,
                           &adv_params, nimble_hid_gap_event, NULL);
    if (rc != 0) {
        ESP_LOGE(TAG, "启动广播失败 rc=%d", rc);
        return ESP_FAIL;
    }
    ESP_LOGI(TAG, "advertising started (name=ZKey, appearance=0x03C1)");
    return ESP_OK;
}

static int nimble_hid_gap_event(struct ble_gap_event *event, void *arg)
{
    struct ble_gap_conn_desc desc;
    int rc;

    switch (event->type) {
    case BLE_GAP_EVENT_CONNECT:
        hid_dev_connected = (event->connect.status == 0);
        ESP_LOGI(TAG, "connection %s; status=%d",
                 event->connect.status == 0 ? "established" : "failed",
                 event->connect.status);
        return 0;

    case BLE_GAP_EVENT_DISCONNECT:
        hid_dev_connected = false;
        hid_dev_encrypted = false;
        ESP_LOGI(TAG, "disconnect; reason=%d", event->disconnect.reason);
        return 0;

    case BLE_GAP_EVENT_ENC_CHANGE:
        /* 加密完成（配对 / 绑定完成）→ 设备进入可发报告状态 */
        if (event->enc_change.status == 0) {
            hid_dev_encrypted = true;
            rc = ble_gap_conn_find(event->enc_change.conn_handle, &desc);
            if (rc == 0) {
                ble_hid_task_start_up();   // 1.5 发送任务入口（当前占位）
            }
        } else {
            ESP_LOGW(TAG, "encryption failed; status=%d", event->enc_change.status);
            /* 重连加密失败通常是「对端/本端绑定密钥不匹配/陈旧」所致。
             * 主动删除该对端旧绑定，使下次连接能干净重新配对，避免卡死。 */
            rc = ble_gap_conn_find(event->enc_change.conn_handle, &desc);
            if (rc == 0) {
                ble_store_util_delete_peer(&desc.peer_id_addr);
                ESP_LOGW(TAG, "cleared stale bond for peer; next connect will re-pair");
            }
        }
        return 0;

    case BLE_GAP_EVENT_REPEAT_PAIRING:
        /* 已有绑定记录但对方又发起配对：删旧绑新，继续配对流程 */
        rc = ble_gap_conn_find(event->repeat_pairing.conn_handle, &desc);
        if (rc == 0) {
            ble_store_util_delete_peer(&desc.peer_id_addr);
        }
        return BLE_GAP_REPEAT_PAIRING_RETRY;

    case BLE_GAP_EVENT_PASSKEY_ACTION:
        /* 用 No I/O 能力不会出现需要输入/显示的配对动作；记录以便排查 */
        ESP_LOGI(TAG, "PASSKEY_ACTION (unexpected with NO_IO cap)");
        return 0;

    default:
        return 0;
    }
}

static esp_err_t init_low_level(uint8_t mode)
{
    esp_err_t ret;
    esp_bt_controller_config_t bt_cfg = BT_CONTROLLER_INIT_CONFIG_DEFAULT();

    /* ESP32-C3 仅 BLE，释放 classic 内存 */
    ret = esp_bt_controller_mem_release(ESP_BT_MODE_CLASSIC_BT);
    if (ret) {
        ESP_LOGE(TAG, "esp_bt_controller_mem_release failed: %d", ret);
        return ret;
    }
    ret = esp_bt_controller_init(&bt_cfg);
    if (ret) {
        ESP_LOGE(TAG, "esp_bt_controller_init failed: %d", ret);
        return ret;
    }
    ret = esp_bt_controller_enable(mode);
    if (ret) {
        ESP_LOGE(TAG, "esp_bt_controller_enable failed: %d", ret);
        return ret;
    }
    ret = esp_nimble_init();
    if (ret) {
        ESP_LOGE(TAG, "esp_nimble_init failed: %d", ret);
        return ret;
    }
    return ESP_OK;
}

esp_err_t ble_hid_gap_init(uint8_t mode)
{
    return init_low_level(mode);
}
