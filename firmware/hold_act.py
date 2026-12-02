# hold_act.py — 常开串口会话：等连接 -> 测鼠标 -> 测键盘（全程不关闭串口）
#
# 用途：区分「整条 HID notify 通道无效」与「仅键盘 Report Map 有问题」。
#   鼠标位移在手机上表现为光标移动，肉眼极易判断；键盘表现为字符输入。
#   若鼠标动、键盘不动 -> 问题锁定键盘 Report Map / 输入法焦点。
#   若两者都不动 -> 手机根本没有订阅 HID 通知（CCC 未启用）或没把设备当 HID。
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   ...python.exe firmware/hold_act.py            # 默认等 120s
#   ...python.exe firmware/hold_act.py 90
#
# 同样的「串口常开」约束：本环境下每次开->关串口都会触发 ESP32-C3 复位并断开 BLE，
# 所以等连接与发帧必须在同一个打开的串口会话内完成。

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
CMD_MOUSE_MOVE = 0x03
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


def le16s(v: int) -> bytes:
    v &= 0xFFFF
    return bytes([v & 0xFF, (v >> 8) & 0xFF])


def keycode_of(ch: str) -> int:
    return 0x04 + (ord(ch.lower()) - ord("a"))


class Session:
    def __init__(self) -> None:
        self.ser = serial.Serial(PORT, BAUD, timeout=0.2)
        self.text_buf = b""
        self.lines: list[str] = []

    def drain(self, seconds: float) -> None:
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
        st = None
        for s in self.lines:
            if "PONG status=" in s:
                try:
                    st = int(s.split("PONG status=")[1].split(" ")[0], 16)
                except Exception:  # noqa: BLE001
                    pass
        return st

    def wait_link(self, timeout_s: float) -> bool:
        print(f"opened {PORT} (held open); waiting for phone link <= {timeout_s:.0f}s")
        deadline = time.time() + timeout_s
        rnd = 0
        while time.time() < deadline:
            rnd += 1
            self.ser.write(frame(CMD_PING))
            self.drain(1.2)
            st = self.last_status()
            conn = (st & 0x01) if st is not None else 0
            enc = ((st >> 1) & 0x01) if st is not None else 0
            print(f"  [{rnd:03d}] status={st if st is not None else '-'} conn={conn} enc={enc}")
            if conn and enc:
                print("  LINK UP")
                return True
            time.sleep(0.3)
        return False

    def mouse_test(self) -> None:
        print("--- mouse test: three moves (right, down, left) ---")
        print(">>> WATCH THE PHONE SCREEN FOR A POINTER MOVING")
        for dx, dy in ((40, 0), (0, 40), (-40, 0)):
            self.ser.write(frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(dx) + le16s(dy)))
            print(f"  MOUSE_MOVE {dx:+d},{dy:+d}")
            time.sleep(0.6)
        self.drain(1.0)

    def key_test(self, text: str = "jj") -> None:
        print(f"--- keyboard test: typing {text!r} ---")
        print(">>> WATCH THE PHONE INPUT BOX FOR CHARACTERS")
        for ch in text:
            kc = keycode_of(ch)
            self.ser.write(frame(CMD_KEY_DOWN, bytes([0x00, kc])))
            time.sleep(KEY_HOLD_S)
            self.ser.write(frame(CMD_KEY_UP, bytes([0x00, kc])))
            time.sleep(0.25)
            print(f"  '{ch}' -> 0x{kc:02X}")
        self.drain(1.5)

    def report(self) -> None:
        print("--- firmware log (filtered) ---")
        hit = False
        for s in self.lines:
            low = s.lower()
            if ("kc=[" in low or "mouse" in low or "dropped" in low
                    or "nack" in low or "bad checksum" in low or "not connected" in low
                    or "notify" in low):
                print("  " + s[:120])
                hit = True
        if not hit:
            print("  (nothing captured)")


def main() -> int:
    wait_s = float(sys.argv[1]) if len(sys.argv) > 1 else 120.0
    s = Session()
    try:
        if not s.wait_link(wait_s):
            print("TIMEOUT: phone not attached")
            return 1
        s.mouse_test()
        s.key_test("jj")
    finally:
        s.report()
        s.ser.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
