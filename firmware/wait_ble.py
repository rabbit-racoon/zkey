# wait_ble.py — 轮询 PING，等待手机重新连上 BLE（重烧/重启后复连用）
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   ...python.exe firmware/wait_ble.py             # 默认最多等 120 秒
#   ...python.exe firmware/wait_ble.py 60          # 最多等 60 秒
#
# 行为：每 1.5 秒发一帧 PING(AA 7E 00 D4)，从串口回读二进制 PONG(AA 7F 01 status chk)。
#   status bit0 = connected, bit1 = encrypted
#   一旦 (status & 0x03) == 0x03 视为「已连且已加密」，打印 SUCCESS 并退出 0。
#   超时则打印 TIMEOUT 与最后一次 status，退出 1。
#
# 注意：COM3 独占，运行前先关闭 idf.py monitor、capture_to_serial harness 与其它串口助手。

import re
import sys
import time

try:
    import serial
except ImportError:
    sys.exit("pyserial not available in this python env (use the IDF python env)")

PORT = "COM3"
BAUD = 115200
PING = bytes([0xAA, 0x7E, 0x00, 0xD4])


def main() -> int:
    timeout_s = float(sys.argv[1]) if len(sys.argv) > 1 else 120.0
    try:
        ser = serial.Serial(PORT, BAUD, timeout=0.3)
    except Exception as e:  # noqa: BLE001
        print(f"open {PORT} failed: {e}")
        return 2
    print(f"opened {PORT} @{BAUD}, waiting for BLE link (timeout {timeout_s:.0f}s)")

    buf = bytearray()
    deadline = time.time() + timeout_s
    last_status = None
    round_no = 0

    try:
        while time.time() < deadline:
            round_no += 1
            ser.reset_input_buffer()
            ser.write(PING)
            t_end = time.time() + 1.2
            while time.time() < t_end:
                chunk = ser.read(256)
                if not chunk:
                    continue
                buf.extend(chunk)
                # 扫描 PONG 帧：AA 7F 01 <status> <chk>
                i = 0
                while i + 4 <= len(buf):
                    if buf[i] == 0xAA and buf[i + 1] == 0x7F and buf[i + 2] == 0x01:
                        st = buf[i + 3]
                        chk = buf[i + 4]
                        if chk == (0xAA ^ 0x7F ^ 0x01 ^ st):
                            last_status = st
                            conn = st & 0x01
                            enc = (st >> 1) & 0x01
                            print(f"[{round_no:03d}] PONG status=0x{st:02X} (connected={conn} encrypted={enc})")
                            if conn and enc:
                                print("SUCCESS: BLE connected + encrypted (phone is attached)")
                                return 0
                            del buf[: i + 5]
                            i = 0
                            continue
                    i += 1
                if len(buf) > 512:
                    del buf[: len(buf) - 64]
            time.sleep(0.3)
    finally:
        ser.close()

    print(f"TIMEOUT: last PONG status={last_status if last_status is not None else 'none'} (phone not attached)")
    return 1


if __name__ == "__main__":
    sys.exit(main())
