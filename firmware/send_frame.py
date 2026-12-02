# send_frame.py — 向 COM3 发送 plan §4.2 二进制帧（阶段 3 的 PC 端临时原型）
#
# 用途：在 Rust serial-com crate（阶段 5）之前，用 Python 原型脚本驱动固件 cdc_rx，
#       完成阶段 3.7 设备侧验证与 3.8 手机验收。
#
# 用法（必须用 IDF 的 python env，里面带 pyserial）：
#   C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe send_frame.py --ping
#   ...python.exe send_frame.py --key a --log 2
#   ...python.exe send_frame.py --key combo-ctrl-c
#   ...python.exe send_frame.py --move 20,0 --move 0,10 --click left
#   ...python.exe send_frame.py --move=-20,0            # 负位移必须用 = 形式
#   ...python.exe send_frame.py --wheel 1 --release
#   ...python.exe send_frame.py --hex "AA 01 02 00 04 AD"        # 原样发送（不做 CHK 修正）
#   ...python.exe send_frame.py --hex "AA 03 05 00 0A 00 00 00 00"  # 坏 CHK（负向测试）
#
# 动作按命令行出现顺序执行；发送后默认抓取 1.5 秒日志（--log 0 关闭）。
# 注意：COM3 独占，运行前先关闭 idf.py monitor 与其它串口助手。
#
# 协议规格（与 pc-app/serial-protocol crate 严格一致）：
#   帧 = 0xAA | CMD | LEN | PAYLOAD | CHK      CHK = XOR(0xAA, CMD, LEN, PAYLOAD)
#   01 KEY_DOWN / 02 KEY_UP / 03 MOUSE_MOVE / 04 MOUSE_BTN / 05 WHEEL /
#   06 CONSUMER / 07 RELEASE_ALL / 7E PING / 7F PONG / 7C NACK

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

BTN_MASK = {"left": 0x01, "right": 0x02, "middle": 0x04}
MOD_CTRL = 0x01
KEY_HOLD_S = 0.10   # 与固件 HID_KEY_HOLD_MS 一致：按键保持 >= 2 个 BLE 连接间隔


def xor_chk(body: bytes) -> int:
    c = 0
    for b in body:
        c ^= b
    return c


def frame(cmd: int, payload: bytes = b"") -> bytes:
    """按协议打包一帧（含 CHK）"""
    body = bytes([SYNC, cmd, len(payload)]) + payload
    return body + bytes([xor_chk(body)])


def keycode_of(ch: str) -> int:
    """单个字符 -> HID keycode（与固件 serial_test.c 的 ascii_to_keycode 一致）"""
    c = ch.lower()
    if "a" <= c <= "z":
        return 0x04 + (ord(c) - ord("a"))
    if "1" <= c <= "9":
        return 0x1E + (ord(c) - ord("1"))
    if c == "0":
        return 0x27
    if c == " ":
        return 0x2C
    raise ValueError(f"unsupported key char: {ch!r}")


def le16s(v: int) -> bytes:
    """int16 小端（dx / dy，有符号，硬件侧再钳位到 int8）"""
    return int(v).to_bytes(2, "little", signed=True)


def le16u(v: int) -> bytes:
    """uint16 小端（CONSUMER usage）"""
    return int(v & 0xFFFF).to_bytes(2, "little")


def parse_hex(s: str) -> bytes:
    toks = re.split(r"[\s,]+", s.strip())
    toks = [t for t in toks if t]
    out = bytearray()
    for t in toks:
        if t.lower().startswith("0x"):
            t = t[2:]
        out.append(int(t, 16) & 0xFF)
    return bytes(out)


def hexstr(b: bytes) -> str:
    return " ".join(f"{x:02X}" for x in b)


def act(v):
    """argparse type：把参数值打包成 (kind, value) 以保留命令行顺序"""

    def _f(s):
        return (v, s)

    return _f


def build_actions(args) -> list:
    """把命令行动作展开为 [(bytes, label, post_delay)]"""
    seq: list = []
    for kind, val in args.actions or []:
        if kind == "hex":
            seq.append((parse_hex(val), f"HEX {hexstr(parse_hex(val))}", 0.02))
        elif kind == "key":
            if val.lower() == "combo-ctrl-c":
                # Ctrl down -> C down -> C up -> Ctrl up（验证组合键）
                # ⚠️ modifier 字段 = 该帧涉及的修饰键掩码，故**只有 Ctrl 自己那两帧带 0x01**，
                # C 帧一律 mod=0x00（阶段 3.7 实测：C 帧带 0x01 会在松 C 时把 Ctrl 一起清掉）。
                combo = [
                    (frame(CMD_KEY_DOWN, bytes([MOD_CTRL, 0x00])), "KEY_DOWN LCtrl", 0.05),
                    (frame(CMD_KEY_DOWN, bytes([0x00, 0x06])), "KEY_DOWN C (ctrl)", 0.05),
                    (frame(CMD_KEY_UP, bytes([0x00, 0x06])), "KEY_UP C (ctrl)", 0.05),
                    (frame(CMD_KEY_UP, bytes([MOD_CTRL, 0x00])), "KEY_UP LCtrl", 0.05),
                ]
                seq.extend(combo)
            else:
                kc = keycode_of(val)
                seq.append((frame(CMD_KEY_DOWN, bytes([0x00, kc])), f"KEY_DOWN {val}", KEY_HOLD_S))
                seq.append((frame(CMD_KEY_UP, bytes([0x00, kc])), f"KEY_UP {val}", 0.02))
        elif kind == "move":
            dx, dy = (int(x) for x in val.split(","))
            payload = bytes([0x00]) + le16s(dx) + le16s(dy)
            seq.append((frame(CMD_MOUSE_MOVE, payload), f"MOUSE_MOVE {dx},{dy}", 0.02))
        elif kind == "click":
            if val.lower() not in BTN_MASK:
                sys.exit(f"unknown button {val!r} (use left/right/middle)")
            mask = BTN_MASK[val.lower()]
            seq.append((frame(CMD_MOUSE_BTN, bytes([mask, 0x01])), f"MOUSE_BTN {val} down", KEY_HOLD_S))
            seq.append((frame(CMD_MOUSE_BTN, bytes([mask, 0x00])), f"MOUSE_BTN {val} up", 0.02))
        elif kind == "wheel":
            delta = int(val)
            seq.append((frame(CMD_WHEEL, bytes([delta & 0xFF])), f"WHEEL {delta:+d}", 0.02))
        elif kind == "consumer":
            usage = int(val, 0)
            seq.append((frame(CMD_CONSUMER, le16u(usage)), f"CONSUMER 0x{usage & 0xFFFF:04X}", 0.02))
        elif kind == "ping":
            seq.append((frame(CMD_PING), "PING", 0.02))
        elif kind == "release":
            seq.append((frame(CMD_RELEASE_ALL), "RELEASE_ALL", 0.02))
    return seq


def main() -> int:
    p = argparse.ArgumentParser(description="send binary frames to the ESP32-C3 over COM3")
    p.add_argument("-Port", "--port", default="COM3")
    p.add_argument("-Baud", "--baud", type=int, default=115200)
    p.add_argument("-Log", "--log", type=float, default=1.5, help="seconds to listen after sending")
    p.add_argument("-DryRun", "--dry-run", action="store_true",
                   help="只打印要发送的帧、不打开串口（用于与 Rust golden 交叉核对）")
    p.add_argument("--hex", action="append", dest="actions", type=act("hex"),
                   metavar='"AA 01 02 00 04 AD"')
    p.add_argument("--key", "-k", action="append", dest="actions", type=act("key"),
                   metavar="CHAR|combo-ctrl-c")
    p.add_argument("--move", action="append", dest="actions", type=act("move"), metavar="DX,DY")
    p.add_argument("--click", action="append", dest="actions", type=act("click"),
                   metavar="left|right|middle")
    p.add_argument("--wheel", action="append", dest="actions", type=act("wheel"), metavar="DELTA")
    p.add_argument("--consumer", action="append", dest="actions", type=act("consumer"),
                   metavar="USAGE")
    p.add_argument("--ping", action="append_const", dest="actions", const=("ping", ""))
    p.add_argument("--release", action="append_const", dest="actions", const=("release", ""))
    args = p.parse_args()

    seq = build_actions(args)
    if not seq:
        p.print_help()
        return 1

    if args.dry_run:
        print("serial-protocol frames (dry run, port not opened)")
        print("------------------------------------------------")
        for data, label, _ in seq:
            print(f"{label:22} {hexstr(data)}")
        return 0

    try:
        sp = serial.Serial(args.port, args.baud, timeout=0.2)
    except Exception as e:
        sys.exit(f"cannot open {args.port}: {e}")

    print(f"opened {args.port} @{args.baud}")
    try:
        sp.reset_input_buffer()
        for data, label, delay in seq:
            sp.write(data)
            print(f"TX [{label:22}] {hexstr(data)}")
            if delay:
                time.sleep(delay)

        if args.log > 0:
            print(f"--- listening {args.log}s ---")
            t0 = time.time()
            while time.time() - t0 < args.log:
                chunk = sp.read(sp.in_waiting or 1)
                if chunk:
                    print(f"RX hex: {hexstr(chunk)}")
                    txt = chunk.decode("utf-8", "replace").replace("\r", "")
                    if txt.strip():
                        for line in txt.split("\n"):
                            if line.strip():
                                print(f"RX txt: {line}")
    finally:
        sp.close()
        print("[closed]")
    return 0


if __name__ == "__main__":
    sys.exit(main())
