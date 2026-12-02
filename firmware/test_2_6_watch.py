# test_2_6_watch.py — 阶段 2.6 长窗口自动验收守护脚本
#
# 行为：
#   1. 一次性打开 COM3 并握住不松（避免反复开关端口触发设备复位）。
#   2. 每 3 秒发一次 \i 轮询连接状态，只打印精简 diag 行（抑制 report map 自检刷屏）。
#   3. 检测到 connected:0 -> 1 跳变（或窗口内首次 connected=1），立即在同一个串口会话里
#      自动连发全套测试序列，每条之间留 -Gap 秒方便在手机上逐个看清。
#   4. 测试后继续轮询；若手机掉线后重连，会再次自动测试（重测）。
#
# 默认序列（一次覆盖 2.6 全部项）：\d\d\d\s\s\l\r\+\-hi
#   \d\d\d  鼠标右移 ×3      \s\s  鼠标下移 ×2
#   \l 左键点击   \r 右键点击   \+ 滚轮上   \- 滚轮下
#   hi 键盘回归
#
# 用法（IDF python env）：
#   ...python.exe test_2_6_watch.py                 # 默认 420s 窗口、全套序列、间隔 2.5s
#   ...python.exe test_2_6_watch.py -Wait 600       # 10 分钟窗口
#   ...python.exe test_2_6_watch.py -Seq "hi" -Gap 1.0   # 仅键盘回归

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
p.add_argument("-Seq", default=r"\d\d\d\s\s\l\r\+\-hi",
               help=r"连上后自动发送的完整序列；\ 为鼠标转义符")
p.add_argument("-Gap", type=float, default=2.5, help="每条命令之间的间隔秒数")
p.add_argument("-Wait", type=float, default=420.0, help="总轮询窗口秒数")
args = p.parse_args()

sp = serial.Serial(args.Port, args.Baud, timeout=0.3)
print(f"opened {args.Port} @{args.Baud}; WATCHING up to {args.Wait:.0f}s "
      f"(connect phone anytime, keep screen on); seq={args.Seq!r}", flush=True)

def poll_diag():
    """发 \\i 并取回 diag 行，返回 (connected_bool, encrypted_bool, raw)。"""
    sp.write(b"\\i")
    time.sleep(0.4)
    raw = b""
    for _ in range(15):
        d = sp.read(sp.in_waiting or 1)
        if d:
            raw += d
        if b"diag:" in raw:
            break
    txt = raw.decode("utf-8", "replace")
    c = ("connected=1" in txt) and ("encrypted=1" in txt)
    return c, txt

prev = False
tested_once = False
t0 = time.time()
while time.time() - t0 < args.Wait:
    conn, txt = poll_diag()
    # 只打印 diag 行，抑制 report map 自检 6 行刷屏
    diag_line = ""
    for line in txt.splitlines():
        if "diag:" in line:
            diag_line = line.strip()
            break
    elapsed = int(time.time() - t0)
    print(f"[poll {elapsed:3d}s] {diag_line}", flush=True)

    if conn and (not prev or not tested_once):
        tested_once = True
        print(f"\n>>> PHONE CONNECTED (elapsed {elapsed}s) — sending sequence, watch your phone!\n",
              flush=True)
        for ch in args.Seq:
            sp.write(ch.encode("utf-8", "replace"))
            print(f"  -> sent {ch!r}", flush=True)
            time.sleep(args.Gap)
        # 收集测试结果日志
        print("\n[collecting test logs 12s]", flush=True)
        t_end = time.time() + 12.0
        while time.time() < t_end:
            d = sp.read(sp.in_waiting or 1)
            if d:
                s = d.decode("utf-8", "replace")
                # 只打印与测试相关的行，过滤无关噪声
                for line in s.splitlines():
                    low = line.lower()
                    if any(k in low for k in
                           ("mouse cmd", "mouse report", "recv", "sending",
                            "dropped", "diag:", "keycode", "unknown")):
                        print("   " + line.strip(), flush=True)
        print("\n>>> TEST SEQUENCE SENT. Verify on phone: cursor moved? click opened? page scrolled? text 'hi'?\n",
              flush=True)
    prev = conn
    if not conn:
        tested_once = False  # 掉线后允许重测
    time.sleep(3.0)

print("\n[window ended] closing port.", flush=True)
sp.close()
