# test_2_6.py — 阶段 2.6 自动化验收脚本
#
# 痛点：之前每次开/关 COM3 之间手机 BLE 连接会掉，导致鼠标测试总落在 disconnected。
# 本脚本在【同一个打开的串口会话】里：
#   1) 每 3 秒发一次 \i 轮询连接状态，直到 connected=1 且 encrypted=1；
#   2) 一旦连上，连续发送完整测试序列（鼠标移动/点击/滚轮 + 键盘回归），
#      全程不重开端口，避免空窗掉线；
#   3) 末尾再抓 8 秒日志，确认每条命令的 HID 报告是否被 dropped。
#
# 用法（IDF python env）：
#   ...python.exe test_2_6.py
# 运行期间请在手机上把 PC-BT-Remote 连上并保持亮屏。

import serial
import sys
import time

PORT = "COM3"
BAUD = 115200
WAIT_CONNECT_SEC = 75   # 等待手机连上的最长轮询时间
POLL_INTERVAL = 3.0

# 连上后要发的完整测试序列（单次会话内连续发送）
# 鼠标命令各自带 \ 转义；末尾 hi 是键盘回归（不带 \，否则 h 会被当成鼠标命令吃掉）
TEST_SEQUENCE = r"\d\d\d\s\s\l\r\+\-hi"


def open_port():
    try:
        sp = serial.Serial(PORT, BAUD, timeout=0.3)
    except Exception as e:
        sys.exit(f"cannot open {PORT}: {e}")
    print(f"opened {PORT} @{BAUD}; waiting for phone to connect (poll \\i every {POLL_INTERVAL}s)...")
    return sp


def poll_connected(sp):
    """发 \\i 并读取回显，判断是否 connected=1 encrypted=1。"""
    sp.write(b"\\i")
    time.sleep(0.4)
    resp = b""
    for _ in range(12):
        d = sp.read(sp.in_waiting or 1)
        if d:
            resp += d
        if b"diag:" in resp:
            break
    txt = resp.decode("utf-8", "replace")
    connected = ("connected=1" in txt) and ("encrypted=1" in txt)
    return connected, txt.strip()


def main():
    sp = open_port()
    t0 = time.time()
    connected = False
    while time.time() - t0 < WAIT_CONNECT_SEC:
        ok, diag = poll_connected(sp)
        if ok:
            connected = True
            print(f"\n[connected] {diag}")
            break
        else:
            print(f"[not yet] {diag}  (elapsed {int(time.time()-t0)}s)")
        time.sleep(POLL_INTERVAL)

    if not connected:
        print("\n[timeout] phone did not connect within window; close and retry after pairing.")
        sp.close()
        return

    # 连上后立刻发完整序列（不重开端口）
    print(f"\n[sending test sequence] {TEST_SEQUENCE!r}")
    for ch in TEST_SEQUENCE:
        sp.write(ch.encode("utf-8", "replace"))
        time.sleep(0.35)

    # 抓末尾日志，确认每条命令的 HID 报告是否 dropped
    print("\n[collecting 8s of logs after test]")
    t_end = time.time() + 8.0
    while time.time() < t_end:
        d = sp.read(sp.in_waiting or 1)
        if d:
            sys.stdout.write(d.decode("utf-8", "replace"))
            sys.stdout.flush()

    sp.close()
    print("\n[closed]")


if __name__ == "__main__":
    main()
