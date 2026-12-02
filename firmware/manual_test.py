#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
manual_test.py — 阶段 2.6 全手动验收测试台（握持 COM3，不重开串口）

为什么需要它：
  之前每次用 serial_capture.py 发一条命令都会「开/关一次 COM3」，而 ESP32-C3 原生
  USB Serial/JTAG 在端口关闭时会被 DTR/RTS 拉低触发复位，把蓝牙连接踢掉——这就是
  自动化测试里「连上又掉」的真凶。本脚本一次性打开 COM3 后一直握着，所有测试命令
  都通过「触发文件」喂给已打开的端口发送，绝不重开串口，因此设备/蓝牙全程稳定。

用法：
  1) 先把手机连上 PC-BT-Remote（已配对过直接点即可），停在桌面（鼠标）或聚焦输入框（键盘）。
  2) 启动本脚本（后台运行，它会一直握着 COM3 并每 5 秒自动打印一次连接状态）。
  3) 在另一个终端 / 由 WorkBuddy 执行：
         echo h  > firmware/test_trigger.txt     # 发键盘 "hi"
         echo d  > firmware/test_trigger.txt     # 鼠标右移 10px
         echo s  > firmware/test_trigger.txt     # 鼠标下移 10px
         echo a  > firmware/test_trigger.txt     # 鼠标左移
         echo w  > firmware/test_trigger.txt     # 鼠标上移
         echo l  > firmware/test_trigger.txt     # 左键单击
         echo r  > firmware/test_trigger.txt     # 右键单击
         echo +  > firmware/test_trigger.txt     # 滚轮上
         echo -  > firmware/test_trigger.txt     # 滚轮下
         echo i  > firmware/test_trigger.txt     # 打印链路诊断
         echo t:hello > firmware/test_trigger.txt  # 发任意键盘文本
         echo q  > firmware/test_trigger.txt     # 退出
  4) 看本脚本打印的 [SENT]/[diag] 以及设备回显，对照手机现象判定。

触发文件每次被消费后会被清空，便于下一条。
"""

import os
import sys
import time
import serial
import threading

PORT = "COM3"
BAUD = 115200
HERE = os.path.dirname(os.path.abspath(__file__))
TRIGGER = os.path.join(HERE, "test_trigger.txt")

ESC = b"\\"  # 0x5C，与 serial_test.c 的 SERIAL_ESC_CHAR 一致

ser = None


def open_port():
    global ser
    while True:
        try:
            if ser is None or not ser.is_open:
                ser = serial.Serial(PORT, BAUD, timeout=0.1)
                print(f"[manual_test] opened {PORT}", flush=True)
            return
        except Exception as e:
            print(f"[manual_test] waiting for {PORT} ... ({e})", flush=True)
            time.sleep(2)


def reader():
    """后台线程：把设备回显实时打印出来。"""
    while True:
        try:
            if ser and ser.is_open:
                raw = ser.read(ser.in_waiting or 1)
                if raw:
                    sys.stdout.write(raw.decode(errors="replace"))
                    sys.stdout.flush()
        except Exception as e:
            print(f"[reader err] {e}", flush=True)
            time.sleep(0.5)


def send_raw(s: str):
    ser.write(s.encode())
    ser.flush()


def send_escape(seq: str):
    ser.write(ESC + seq.encode())
    ser.flush()


def handle(cmd: str):
    cmd = cmd.strip()
    if not cmd:
        return
    # 任意文本： t:xxx
    if cmd.lower().startswith("t:"):
        text = cmd[2:]
        print(f"[SENT] keyboard text: {text!r}", flush=True)
        send_raw(text)
        return
    c = cmd[0].lower()
    if c == "h":
        print("[SENT] keyboard 'hi'", flush=True)
        send_raw("hi")
    elif c == "d":
        print("[SENT] mouse RIGHT", flush=True)
        send_escape("d")
    elif c == "s":
        print("[SENT] mouse DOWN", flush=True)
        send_escape("s")
    elif c == "a":
        print("[SENT] mouse LEFT", flush=True)
        send_escape("a")
    elif c == "w":
        print("[SENT] mouse UP", flush=True)
        send_escape("w")
    elif c == "l":
        print("[SENT] mouse LEFT CLICK", flush=True)
        send_escape("l")
    elif c == "r":
        print("[SENT] mouse RIGHT CLICK", flush=True)
        send_escape("r")
    elif c == "+":
        print("[SENT] wheel UP", flush=True)
        send_escape("+")
    elif c == "-":
        print("[SENT] wheel DOWN", flush=True)
        send_escape("-")
    elif c == "i":
        print("[SENT] diag", flush=True)
        send_escape("i")
    elif c == "c":
        print("[SENT] clear bonds + reboot (\\c)", flush=True)
        send_escape("c")
    elif c == "q":
        print("[manual_test] quit", flush=True)
        sys.exit(0)
    else:
        print(f"[unknown cmd] {cmd!r}", flush=True)


def main():
    open_port()
    threading.Thread(target=reader, daemon=True).start()
    # 每 5 秒自动发一次诊断，便于随时掌握连接状态
    last_diag = 0
    last = ""
    print(f"[manual_test] watching {TRIGGER}", flush=True)
    print("[manual_test] commands: h/d/s/a/w/l/r/+/-/i  t:<text>  q", flush=True)
    while True:
        try:
            now = time.time()
            if now - last_diag >= 5:
                last_diag = now
                send_escape("i")  # 触发设备打印 diag: connected=.. encrypted=..
            if os.path.exists(TRIGGER):
                with open(TRIGGER, "r") as f:
                    content = f.read().strip()
                if content and content != last:
                    last = content
                    handle(content)
                # 清空触发文件
                open(TRIGGER, "w").close()
            time.sleep(0.3)
        except KeyboardInterrupt:
            break
        except Exception as e:
            print(f"[loop err] {e}", flush=True)
            time.sleep(1)


if __name__ == "__main__":
    main()
