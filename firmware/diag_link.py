# diag_link.py — 长时间盯链路：每 5 秒 PING 一次，同时捕捉重启/panic/断连日志
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   ...python.exe firmware/diag_link.py          # 默认盯 45 秒
#   ...python.exe firmware/diag_link.py 90
#
# 输出三类信息：
#   [PING] 当前 status（bit0 connected / bit1 encrypted）
#   [BOOT] 设备重启标志行（检测到 "esp_chip_info"/"app_main"/"boot:" 等）
#   [LOG ] 其它固件日志里含 panic/abort/rst/disconnect/bond/encrypt/error/wdt 的行
# 通过对比相邻 PING 的时间戳（日志里的 (12345) 毫秒数）可判断设备是否重启：时间戳回退即重启。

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

BOOT_RE = re.compile(r"esp_chip_info|app_main|ESP-ROM|SPI Speed|boot:|chip revision|rst:|BOOT")
WATCH_RE = re.compile(r"panic|abort|rst:|disconnect|bond|encrypt|error|wdt|assert|Guru", re.I)
TS_RE = re.compile(r"\((\d+)\)")


def main() -> int:
    seconds = float(sys.argv[1]) if len(sys.argv) > 1 else 45.0
    ser = serial.Serial(PORT, BAUD, timeout=0.2)
    print(f"opened {PORT} @{BAUD}, watching {seconds:.0f}s")
    deadline = time.time() + seconds
    next_ping = time.time()
    buf = bytearray()
    last_ts = None
    reboot_count = 0

    try:
        while time.time() < deadline:
            now = time.time()
            if now >= next_ping:
                ser.write(PING)
                next_ping = now + 5.0
            chunk = ser.read(512)
            if chunk:
                buf.extend(chunk)
                # 按行切分处理文本日志
                while b"\n" in buf:
                    line, _, rest = buf.partition(b"\n")
                    buf = bytearray(rest)
                    try:
                        s = line.decode("utf-8", "replace").strip()
                    except Exception:  # noqa: BLE001
                        continue
                    if not s:
                        continue
                    m = TS_RE.search(s)
                    if m:
                        ts = int(m.group(1))
                        if last_ts is not None and ts + 2000 < last_ts:
                            reboot_count += 1
                            print(f"[BOOT] >>> device rebooted (ts {last_ts} -> {ts}), reboot#{reboot_count}")
                        last_ts = ts
                    if "PONG status" in s:
                        st = s.split("status=")[1].split(" ")[0]
                        print(f"[PING] {st}  ts={m.group(1) if m else '?'}")
                    elif BOOT_RE.search(s):
                        print(f"[BOOT] {s[:100]}")
                    elif WATCH_RE.search(s):
                        print(f"[LOG ] {s[:120]}")
            else:
                time.sleep(0.05)
            # 清掉残留的二进制 PONG 帧字节，避免污染文本解析
            if len(buf) > 4096:
                buf = bytearray(buf[-512:])
    finally:
        ser.close()
    print(f"[done] reboots detected: {reboot_count}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
