# hold_session.py — 常开串口会话：等手机连上 -> 发字母序列 -> 抓日志（全程不关闭串口）
#
# 背景（关键）：ESP32-C3 原生 USB Serial/JTAG 在本环境下，每次「打开->发送->关闭」串口
#   都会触发芯片复位，BLE 随之断开，导致后续帧被固件判为 "dropped ... not connected"。
#   验证 BLE HID 必须保持串口常开，在同一会话内完成「等连接 + 发帧」。
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   ...python.exe firmware/hold_session.py            # 默认：等 120s，发 hijkl
#   ...python.exe firmware/hold_session.py 90 abc     # 等 90s，发 abc
#
# 行为：
#   1) 打开 COM3 后**始终保持打开**；
#   2) 每 1.5s 发 PING，直到 PONG status 出现 (connected=1 且 encrypted=1)；
#   3) 逐个字母发 KEY_DOWN/KEY_UP（keycode = 0x04 + (ord(c)-ord('a'))，保持 100ms）；
#   4) 全程收集日志，结束时打印含 kc= / dropped / NACK / bad checksum 的行。
#
# 注意：COM3 独占，运行前关闭 idf.py monitor 与其它串口助手。

import sys
import time

try:
    import serial
except ImportError:
    sys.exit("pyserial not available in this python env (use the IDF python env)")

PORT = "COM3"
BAUD = 115200

SYNC = 0xAA
CMD_KEY_DOWN = 0x01
CMD_KEY_UP = 0x02
CMD_PING = 0x7E
KEY_HOLD_S = 0.10


def xor_chk(body: bytes) -> int:
    c = 0
    for b in body:
        c ^= b
    return c


def frame(cmd: int, payload: bytes = b"") -> bytes:
    body = bytes([SYNC, cmd, len(payload)]) + payload
    return body + bytes([xor_chk(body)])


def keycode_of(ch: str) -> int:
    """'a'->0x04 ... 'z'->0x1D（USB HID 键盘 usage）"""
    return 0x04 + (ord(ch.lower()) - ord("a"))


class Session:
    def __init__(self) -> None:
        self.ser = serial.Serial(PORT, BAUD, timeout=0.2)
        self.buf = bytearray()
        self.text_buf = b""
        self.lines: list[str] = []

    def drain(self, seconds: float) -> None:
        """读取 seconds 秒，文本行进 self.lines，二进制留在 self.buf"""
        t_end = time.time() + seconds
        while time.time() < t_end:
            chunk = self.ser.read(512)
            if chunk:
                self.text_buf += chunk
                while b"\n" in self.text_buf:
                    line, _, rest = self.text_buf.partition(b"\n")
                    self.text_buf = rest
                    try:
                        s = line.decode("utf-8", "replace").strip()
                    except Exception:  # noqa: BLE001
                        continue
                    if s:
                        self.lines.append(s)
            else:
                time.sleep(0.02)

    def last_status(self) -> int | None:
        """从已收日志里找最后一条 PONG status=0xNN"""
        st = None
        for s in self.lines:
            if "PONG status=" in s:
                try:
                    st = int(s.split("PONG status=")[1].split(" ")[0], 16)
                except Exception:  # noqa: BLE001
                    pass
        return st

    def wait_link(self, timeout_s: float) -> bool:
        print(f"opened {PORT} @{BAUD} (held open); waiting for phone link up to {timeout_s:.0f}s")
        deadline = time.time() + timeout_s
        rnd = 0
        while time.time() < deadline:
            rnd += 1
            self.ser.write(frame(CMD_PING))
            self.drain(1.2)
            st = self.last_status()
            conn = (st & 0x01) if st is not None else 0
            enc = ((st >> 1) & 0x01) if st is not None else 0
            print(f"  [{rnd:03d}] status={st if st is not None else '-'} connected={conn} encrypted={enc}")
            if conn and enc:
                print("  LINK UP: connected + encrypted")
                return True
            time.sleep(0.3)
        print("  TIMEOUT: phone never attached")
        return False

    def type_letters(self, text: str) -> None:
        print(f"typing {text!r} (keycode = 0x04 + offset, hold {KEY_HOLD_S * 1000:.0f}ms)")
        for ch in text:
            kc = keycode_of(ch)
            self.ser.write(frame(CMD_KEY_DOWN, bytes([0x00, kc])))
            time.sleep(KEY_HOLD_S)
            self.ser.write(frame(CMD_KEY_UP, bytes([0x00, kc])))
            time.sleep(0.03)
            print(f"  sent '{ch}' -> keycode 0x{kc:02X}")
        self.drain(1.5)

    def report(self) -> None:
        print("--- firmware log (filtered) ---")
        hit = False
        for s in self.lines:
            low = s.lower()
            if ("kc=[" in low or "dropped" in low or "nack" in low
                    or "bad checksum" in low or "not connected" in low):
                print("  " + s[:120])
                hit = True
        if not hit:
            print("  (no kc=/dropped/NACK lines captured)")
        st = self.last_status()
        print(f"--- final status = {st if st is not None else '-'} ---")


def main() -> int:
    wait_s = float(sys.argv[1]) if len(sys.argv) > 1 else 120.0
    text = sys.argv[2] if len(sys.argv) > 2 else "hijkl"
    s = Session()
    try:
        if not s.wait_link(wait_s):
            return 1
        s.type_letters(text)
    finally:
        s.report()
        s.ser.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
