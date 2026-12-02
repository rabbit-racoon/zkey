# serial_capture.py — 读取 COM3(USB Serial/JTAG) 日志并可选发送测试串
#
# 用途：阶段 2.5 设备侧验证。固件主控制台在 COM3（stdin/stdout 全双工），
# 打开串口即可看到 ESP_LOG 输出；-Send 参数用于注入测试字符（键盘/鼠标转义命令）。
#
# 用法（用 IDF 的 python env，里面带 pyserial）：
#   C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe serial_capture.py
#   ...python.exe serial_capture.py -Send 'hi'
#   ...python.exe serial_capture.py -Send '\d\d\d' -Seconds 8
#
# 注意：COM3 独占，运行前先关闭 idf.py monitor 与其它串口助手。

import argparse
import sys
import time

try:
    import serial
except ImportError:
    sys.exit("pyserial not available in this python env")

p = argparse.ArgumentParser()
p.add_argument("-Port", default="COM3")
p.add_argument("-Baud", type=int, default=115200)
p.add_argument("-Seconds", type=float, default=6.0)
p.add_argument("-Send", default="", help="characters to send after 1.0s (e.g. 'hi' or '\\d\\d\\d')")
p.add_argument("-CharDelay", type=float, default=0.25)
args = p.parse_args()

try:
    sp = serial.Serial(args.Port, args.Baud, timeout=0.2)
except Exception as e:
    sys.exit(f"cannot open {args.Port}: {e}")

print(f"opened {args.Port} @{args.Baud}; listening {args.Seconds}s")

sent = False
t0 = time.time()
t_send = t0 + 1.0
try:
    while time.time() - t0 < args.Seconds:
        data = sp.read(sp.in_waiting or 1)
        if data:
            sys.stdout.write(data.decode("utf-8", "replace"))
            sys.stdout.flush()
        if args.Send and not sent and time.time() >= t_send:
            print(f"\n[sending] {args.Send!r}")
            for ch in args.Send:
                sp.write(ch.encode("utf-8", "replace"))
                time.sleep(args.CharDelay)
            sent = True
finally:
    sp.close()
    print("\n[closed]")
