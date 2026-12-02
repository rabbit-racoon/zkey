# test_3_7.py — 阶段 3.7 设备侧 12 条验收清单（自动执行 + 自动判定）
#
# 用途：一条命令在 COM3 上把 docs/phase3.md §3.7 的 12 条清单跑完并输出 PASS/FAIL 矩阵，
#       避免手工一条条敲 --hex / --key 时漏项或看错日志。
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe test_3_7.py
#   ...python.exe test_3_7.py -Port COM3                 # 指定端口
#   ...python.exe test_3_7.py --no-selftest              # 手机已连上、走真实链路时加这个
#   ...python.exe test_3_7.py --only 4,5                 # 只跑第 4、5 条
#   ...python.exe test_3_7.py --verbose                  # 打印每条的完整日志
#
# 设计要点：
#   1) **单会话**：全程只开一次串口（反复开关会掉线/丢日志）。
#   2) **整段捕获**：每条清单 begin() 后所有收字节都攒进同一缓冲区，判定在 capture() 时统一做。
#      早期版本按「每次 send 的窗口」判定，结果早发的日志落在前一个窗口被丢掉，全部误判。
#   3) **TX 自检模式**：默认先发 ASCII '\T' 打开固件自检模式（绕过 connected&&encrypted 门控，
#      只合成并打印报告、不真发），这样在**没有手机连接**时也能验证 3.5/3.6 的报告合成正确性——
#      这是 2.6 延后（§2.8）后本阶段能闭环的关键。手机连上时加 --no-selftest，
#      同一套序列再跑一遍即可验证真实链路。
#   4) **判定证据**：既看 ESP_LOG 文本（分派 / 报告内容），也独立扫描上行二进制帧，
#      与 docs/phase3.md 附 1 的 golden 逐字节比对。
#
# 注意：COM3 独占，运行前先关闭 idf.py monitor 与其它串口助手。

import argparse
import re
import sys
import time

try:
    import serial
except ImportError:
    sys.exit("pyserial not available in this python env (use the IDF python env)")

SYNC = 0xAA
CMD_KEY_DOWN = 0x01
CMD_KEY_UP = 0x02
CMD_MOUSE_MOVE = 0x03
CMD_MOUSE_BTN = 0x04
CMD_WHEEL = 0x05
CMD_CONSUMER = 0x06
CMD_RELEASE_ALL = 0x07
CMD_PING = 0x7E

MOD_CTRL = 0x01
BTN_LEFT = 0x01


def xor_chk(body: bytes) -> int:
    c = 0
    for b in body:
        c ^= b
    return c


def frame(cmd: int, payload: bytes = b"") -> bytes:
    body = bytes([SYNC, cmd, len(payload)]) + payload
    return body + bytes([xor_chk(body)])


def le16s(v: int) -> bytes:
    return int(v).to_bytes(2, "little", signed=True)


def kc(ch: str) -> int:
    return 0x04 + (ord(ch.lower()) - ord("a"))


def hexstr(b) -> str:
    return " ".join(f"{x:02X}" for x in b)


def frame_hex(cmd, payload, chk) -> str:
    """把上行帧还原成含前导 0xAA 的完整 hex 串"""
    return hexstr(bytes([SYNC, cmd, len(payload)]) + payload + bytes([chk]))


def extract_frames(buf: bytes):
    """从「日志文本 + 二进制帧」混合流里按协议扫出上行帧（与 Rust Decoder 同规则）。

    只认 0xAA 开头、LEN ≤ 8、CHK 相符的字节序列；不匹配的 0xAA 只丢 1 字节继续扫，
    因此日志文本里的杂散 0xAA 不会污染结果。
    """
    out = []
    i = 0
    n = len(buf)
    while i + 4 <= n:
        if buf[i] != SYNC:
            i += 1
            continue
        cmd = buf[i + 1]
        ln = buf[i + 2]
        if ln > 8 or i + 4 + ln > n:
            i += 1
            continue
        payload = buf[i + 3:i + 3 + ln]
        chk = buf[i + 3 + ln]
        if chk == xor_chk(bytes([SYNC, cmd, ln]) + payload):
            out.append((cmd, bytes(payload), chk))
            i += 4 + ln
        else:
            i += 1
    return out


class Dev:
    """单会话串口：begin() → send()… → capture()

    所有收到的字节都攒进同一缓冲区，判定统一在 capture() 时做，
    避免「某条日志落在前一个读取窗口里」导致的漏判。
    """

    def __init__(self, sp, verbose=False):
        self.sp = sp
        self.verbose = verbose
        self._buf = bytearray()

    def begin(self):
        self._buf = bytearray()

    def read(self, seconds):
        t0 = time.time()
        while time.time() - t0 < seconds:
            n = self.sp.in_waiting
            if n:
                chunk = self.sp.read(n)
                self._buf += chunk
                if self.verbose:
                    print(f"        | RX {hexstr(chunk)}")
            else:
                time.sleep(0.02)

    def send(self, data: bytes, settle=0.15):
        self.sp.write(data)
        self.read(settle)

    def capture(self):
        raw = bytes(self._buf)
        text = raw.decode("utf-8", "replace").replace("\r", "")
        return text, extract_frames(raw)


class Result:
    def __init__(self, no, title):
        self.no = no
        self.title = title
        self.fails = []
        self.notes = []

    def expect_text(self, text, needle, at_least=1, label=None):
        got = text.count(needle)
        if got >= at_least:
            return True
        self.fails.append(f"missing log {at_least}x: {label or needle!r} (got {got})")
        return False

    def expect_frame(self, frames, want_hex, label):
        """逐字节比对上行帧（含前导 0xAA 与 CHK），want_hex 形如 'AA 7C 02 02 03 D5'"""
        want = want_hex.replace(" ", "").upper()
        got = ["".join(frame_hex(c, p, k).split()) for c, p, k in frames]
        if want in got:
            return True
        shown = ", ".join(got) if got else "none"
        self.fails.append(f"missing {label} [{want_hex}] (got {shown})")
        return False

    def note(self, s):
        self.notes.append(s)

    @property
    def ok(self):
        return not self.fails


# ---------------------------------------------------------------- 12 条清单


def build_checks():
    """返回 [(no, title, fn)]；fn(dev, r) 执行动作并往 r 里记判定"""

    # ---- 1 PING → PONG
    def c1(dev, r):
        dev.begin()
        dev.send(frame(CMD_PING), settle=0.5)
        text, fr = dev.capture()
        pongs = [frame_hex(c, p, k) for c, p, k in fr if c == 0x7F]
        if pongs:
            r.note(f"PONG {pongs[0]}")
            status = fr[[c for c, _, _ in fr].index(0x7F)][1][0]
            r.note(f"link status=0x{status:02X} "
                   f"(connected={status & 1} encrypted={(status >> 1) & 1})")
        else:
            r.fails.append("no PONG frame received")
        r.expect_text(text, "RX frame cmd=0x7e len=0")
        r.expect_text(text, "PING -> PONG")

    # ---- 2 KEY_DOWN A / KEY_UP A
    def c2(dev, r):
        dev.begin()
        dev.send(frame(CMD_KEY_DOWN, bytes([0x00, kc("a")])), settle=0.15)
        dev.send(frame(CMD_KEY_UP, bytes([0x00, kc("a")])), settle=0.4)
        text, _ = dev.capture()
        ok = (r.expect_text(text, "RX frame cmd=0x01 len=2")
              and r.expect_text(text, "RX frame cmd=0x02 len=2")
              and r.expect_text(text, "mod=0x00 kc=[04 00 00 00 00 00]")
              and r.expect_text(text, "mod=0x00 kc=[00 00 00 00 00 00]"))
        if ok:
            r.note("down kc=[04..] / up kc=[00..] 同现，无 dropped")

    # ---- 3 组合键 Ctrl+C + 6KRO 满
    def c3(dev, r):
        dev.begin()
        # 修饰键语义（3.1 契约）：modifier 字段 = **该帧涉及的修饰键掩码**，
        # 只有修饰键自身的 DOWN/UP 帧才带它，普通键帧一律 mod=0x00。
        # 否则 C 的 UP 帧带 0x01 会把仍按住的 Ctrl 一起清掉（mod=0x00 而非 0x01）。
        for data in (frame(CMD_KEY_DOWN, bytes([MOD_CTRL, 0x00])),
                     frame(CMD_KEY_DOWN, bytes([0x00, kc("c")])),
                     frame(CMD_KEY_UP, bytes([0x00, kc("c")])),
                     frame(CMD_KEY_UP, bytes([MOD_CTRL, 0x00]))):
            dev.send(data, settle=0.15)
        # 6KRO：a..f 占满 6 槽，第 7 个 g 应被丢弃 + 回 NACK KBD_FULL
        for ch in "abcdef":
            dev.send(frame(CMD_KEY_DOWN, bytes([0x00, kc(ch)])), settle=0.12)
        dev.send(frame(CMD_KEY_DOWN, bytes([0x00, kc("g")])), settle=0.4)
        text, fr = dev.capture()
        ok = (r.expect_text(text, "mod=0x01 kc=[00 00 00 00 00 00]", 2,
                            label="Ctrl 按下 / C 抬起后 Ctrl 仍按住")
              and r.expect_text(text, "mod=0x01 kc=[06 00 00 00 00 00]",
                               label="Ctrl+C 同帧")
              and r.expect_text(text, "mod=0x00 kc=[00 00 00 00 00 00]",
                                label="Ctrl 抬起后")
              and r.expect_text(text, "keyboard report full (6KRO)")
              and r.expect_frame(fr, "AA 7C 02 05 01 D0", "NACK KBD_FULL"))
        if ok:
            r.note("Ctrl+C 同帧 mod+kc；松 C 后 Ctrl 仍在；6 槽满丢弃并 NACK")
        dev.begin()
        dev.send(frame(CMD_RELEASE_ALL), settle=0.25)
        dev.capture()

    # ---- 4 粘包：一次写 3 帧
    def c4(dev, r):
        dev.begin()
        blob = (frame(CMD_KEY_DOWN, bytes([0x00, kc("a")]))
                + frame(CMD_KEY_UP, bytes([0x00, kc("a")]))
                + frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(10) + le16s(0)))
        dev.send(blob, settle=0.6)
        text, _ = dev.capture()
        order = re.findall(r"RX frame cmd=0x([0-9a-f]{2}) len=(\d)", text)
        want = [("01", "2"), ("02", "2"), ("03", "5")]
        if order == want:
            r.note("一次 write 的 3 帧全部解析，顺序 01→02→03")
        else:
            r.fails.append(f"粘包顺序错: got {order}, want {want}")

    # ---- 5 坏 CHK → NACK + 自恢复
    def c5(dev, r):
        dev.begin()
        dev.send(bytes([0xAA, 0x03, 0x05, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]), settle=0.4)
        dev.send(frame(CMD_PING), settle=0.4)          # 坏帧之后的真帧仍须被解析
        text, fr = dev.capture()
        ok = (r.expect_frame(fr, "AA 7C 02 02 03 D5", "NACK BAD_CHKSUM")
              and r.expect_text(text, "RX frame cmd=0x7e len=0"))
        if ok:
            r.note("坏帧 NACK 后，紧随的真帧仍被正确解析")

    # ---- 6 未知 CMD
    def c6(dev, r):
        dev.begin()
        dev.send(bytes([0xAA, 0x99, 0x00, 0x99]), settle=0.4)
        _, fr = dev.capture()
        if r.expect_frame(fr, "AA 7C 02 01 99 4C", "NACK UNKNOWN_CMD"):
            r.note("未知 CMD 早判（收满帧之前即 NACK）")

    # ---- 7 LEN 超长
    def c7(dev, r):
        dev.begin()
        dev.send(bytes([0xAA, 0x01, 0x09]), settle=0.4)
        _, fr = dev.capture()
        if r.expect_frame(fr, "AA 7C 02 03 01 D6", "NACK LEN_TOO_LONG"):
            r.note("LEN=9 > MAX_PAYLOAD 立即 NACK")

    # ---- 8 CONSUMER 未实现
    def c8(dev, r):
        dev.begin()
        dev.send(bytes([0xAA, 0x06, 0x02, 0xCD, 0x00, 0x63]), settle=0.4)
        _, fr = dev.capture()
        if r.expect_frame(fr, "AA 7C 02 04 06 D6", "NACK UNSUPPORTED(CONSUMER)"):
            r.note("CONSUMER 阶段 3 预留，回 UNSUPPORTED")

    # ---- 9 位移边界钳位
    def c9(dev, r):
        dev.begin()
        dev.send(frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(32767) + le16s(0)), settle=0.15)
        dev.send(frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(-32768) + le16s(0)), settle=0.15)
        dev.send(frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(10) + le16s(0)), settle=0.45)
        text, _ = dev.capture()
        ok = (r.expect_text(text, "dx=+127")
              and r.expect_text(text, "dx=-127")
              and r.expect_text(text, "(clamped)", 2)
              and r.expect_text(text, "dx=+10"))
        if ok:
            r.note("±32768 钳位到 ∓127 并标记；小位移不钳位")

    # ---- 10 拖拽序列
    def c10(dev, r):
        dev.begin()
        dev.send(frame(CMD_MOUSE_BTN, bytes([BTN_LEFT, 0x01])), settle=0.15)
        for _ in range(3):
            dev.send(frame(CMD_MOUSE_MOVE, bytes([0x00]) + le16s(20) + le16s(0)), settle=0.15)
        dev.send(frame(CMD_MOUSE_BTN, bytes([BTN_LEFT, 0x00])), settle=0.5)
        text, _ = dev.capture()
        n_drag = text.count("buttons=0x01 dx=+20")
        if n_drag != 3:
            r.fails.append(f"拖拽 MOVE 未保留按键位: got {n_drag}/3")
        ok = r.expect_text(text, "buttons=0x01 dx=+0", label="BTN down 帧")
        if n_drag == 3 and ok and r.expect_text(text, "buttons=0x00 dx=+0"):
            r.note("BTN 按住 → 3×MOVE 都带 buttons=0x01 → 抬起 0x00")

    # ---- 11 ASCII 双模回归
    def c11(dev, r):
        dev.begin()
        dev.send(b"hi", settle=0.3)
        dev.send(b"\\d\\d", settle=0.3)
        dev.send(b"\\i", settle=0.5)
        text, _ = dev.capture()
        ok = (r.expect_text(text, "recv 'h' -> keycode 0x0b, sending")
              and r.expect_text(text, "recv 'i' -> keycode 0x0c, sending")
              and r.expect_text(text, "mouse cmd 'd': move dx=10", 2)
              and r.expect_text(text, "report map self-check: bytes=119"))
        if ok:
            r.note("打字 hi / \\d×2 / \\i 自检 全部存活")

    # ---- 12 RELEASE_ALL
    def c12(dev, r):
        dev.begin()
        for ch in "abc":
            dev.send(frame(CMD_KEY_DOWN, bytes([0x00, kc(ch)])), settle=0.12)
        dev.send(frame(CMD_MOUSE_BTN, bytes([BTN_LEFT, 0x01])), settle=0.15)
        dev.send(frame(CMD_RELEASE_ALL), settle=0.3)
        dev.send(frame(CMD_KEY_DOWN, bytes([0x00, kc("z")])), settle=0.35)
        text, _ = dev.capture()
        ok = (r.expect_text(text, "release all (keyboard + mouse)")
              and r.expect_text(text, "mod=0x00 kc=[00 00 00 00 00 00]")
              and r.expect_text(text, "buttons=0x00 dx=+0")
              and r.expect_text(text, "mod=0x00 kc=[1d 00 00 00 00 00]",
                                label="释放后再按 z（无残留幽灵键）"))
        if ok:
            r.note("释放后键鼠均空，再按 z 只有 1 个 keycode（无残留）")
        dev.begin()
        dev.send(frame(CMD_KEY_UP, bytes([0x00, kc("z")])), settle=0.25)
        dev.capture()

    return [
        (1, "PING → PONG 上行帧", c1),
        (2, "KEY_DOWN/UP A 报告内容", c2),
        (3, "Ctrl+C 组合键 + 6KRO 满丢弃", c3),
        (4, "3 帧粘包顺序", c4),
        (5, "坏 CHK → NACK + 后随真帧自恢复", c5),
        (6, "未知 CMD → NACK UNKNOWN_CMD", c6),
        (7, "LEN 超长 → NACK LEN_TOO_LONG", c7),
        (8, "CONSUMER 未实现 → NACK UNSUPPORTED", c8),
        (9, "位移边界钳位 ±32768", c9),
        (10, "鼠标拖拽序列（BTN+MOVE×3）", c10),
        (11, "ASCII 双模回归 hi / \\d / \\i", c11),
        (12, "RELEASE_ALL 清空键鼠", c12),
    ]


# ---------------------------------------------------------------- main


def main() -> int:
    p = argparse.ArgumentParser(description="run phase-3.7 device-side 12 checks on COM3")
    p.add_argument("-Port", "--port", default="COM3")
    p.add_argument("-Baud", "--baud", type=int, default=115200)
    p.add_argument("--no-selftest", action="store_true",
                   help="不开启固件 TX 自检模式（手机已连上、走真实链路时用）")
    p.add_argument("--only", default="", help="只跑指定条目，如 4,5")
    p.add_argument("-Verbose", "--verbose", action="store_true", help="打印每条完整日志")
    args = p.parse_args()

    try:
        sp = serial.Serial(args.port, args.baud, timeout=0.2)
    except Exception as e:
        sys.exit(f"cannot open {args.port}: {e}")

    dev = Dev(sp, verbose=args.verbose)
    print(f"opened {args.port} @{args.baud}")

    only = None
    if args.only:
        only = {int(x) for x in args.only.split(",") if x.strip()}

    results = []
    try:
        sp.reset_input_buffer()
        dev.read(0.8)                        # 吃掉开机残留日志
        dev.begin()

        if not args.no_selftest:
            dev.send(b"\\T", settle=0.3)
            text, _ = dev.capture()
            if "selftest mode ON" in text:
                print("[setup] TX selftest = ON  (compose + log, not transmitted)")
            else:
                print("[setup] TX selftest = FAILED TO ENABLE"
                      " → 报告内容类断言（2/3/9/10/12）在无链路时必然失败")
        else:
            print("[setup] TX selftest OFF (real link mode)")
        print()

        for no, title, fn in build_checks():
            if only and no not in only:
                continue
            r = Result(no, title)
            fn(dev, r)
            results.append(r)
            print(f"[{'PASS' if r.ok else 'FAIL'}] {no:2} {title}")
            for n in r.notes:
                print(f"        - {n}")
            for f in r.fails:
                print(f"        x {f}")
    finally:
        if not args.no_selftest:
            try:
                dev.begin()
                dev.send(b"\\T", settle=0.2)
                dev.capture()
            except Exception:
                pass
        sp.close()

    print()
    print("=" * 78)
    print("Check Matrix — 阶段 3.7 设备侧 12 条")
    print("=" * 78)
    print(f"{'#':>3}  {'状态':<5} {'条目':<30} 证据")
    print("-" * 78)
    for r in results:
        tag = "PASS" if r.ok else "FAIL"
        ev = (r.notes[0] if r.notes else (r.fails[0] if r.fails else ""))
        print(f"{r.no:>3}  {tag:<5} {r.title:<30} {ev}")
    print("-" * 78)
    passed = sum(1 for r in results if r.ok)
    print(f"total: {passed}/{len(results)} passed")
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
