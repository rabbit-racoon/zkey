#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""阶段 8.1 真机验收引导：A–E 五个物理场景 + 日志自动判据。

用法（在 pc-app 目录下，Git Bash 或 cmd 均可）::

    python verify_8_1.py

前置（durable 红线，见 docs/phase8.md 附 5）:

* 关掉 `idf.py monitor`（COM3 独占）；全程 **只由本脚本拉起的 pc-remote.exe 持有 COM3**，
  不要并行跑 `firmware/wait_ble.py` / `send_frame.py` / `hold_session.py`——
  本机「串口开→发→关」会复位 ESP32-C3 并断 BLE。
* 手机已配对 `PC-BT-Remote` 且蓝牙已开启；若刚重烧过固件，先「取消配对 → 重新配对」。
* 输入必须是**物理键盘 / 物理鼠标**（LL 钩子忽略 `LLKHF_INJECTED` / `LLMHF_INJECTED`）。
* 确认固件 TX 自检 `\\T` 已关闭（否则只打印不发送）。

脚本启动 release 常驻进程，逐场景提示操作并按回车，最后请你点托盘「退出」；
随后按每段的日志自动判据，把结果表写到 `run81_result.md`（可直接贴回 docs/phase8.md）。
日志用 UTF-8 写盘（**不要用 PowerShell `*>` / Tee-Object 重定向**，那是 UTF-16LE）。
"""

from __future__ import annotations

import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
EXE = ROOT / "target" / "release" / "pc-remote.exe"
LOG = ROOT / "run81_scenarios.log"
RESULT = ROOT / "run81_result.md"

# 每个场景：(编号, 名称, 操作提示, 等待秒数, 判据函数)
SCENES = [
    (
        "A",
        "捕获中拔 USB",
        "按 Ctrl+Alt+Shift+K 进入捕获态（托盘图标变化），然后**物理拔掉 ESP32-C3 的 USB 线**，等 3 秒",
        3,
    ),
    (
        "B",
        "插回 USB",
        "把 USB 线**插回**，不要重启程序，等程序自动重连（约 5 秒）",
        5,
    ),
    (
        "C",
        "手机关蓝牙",
        "在手机设置里**关闭蓝牙**，等 5 秒（HOGP 断开，主状态必须保持不变）",
        5,
    ),
    (
        "D",
        "手机开蓝牙",
        "在手机设置里**重新开启蓝牙**，等自动重连到 PONG status=0x03（可能需 5~10 秒）",
        10,
    ),
    (
        "E",
        "组合：接管 → 转发 → 释放",
        "按 K 接管，**物理敲几个键 / 动几下鼠标**，再按 Q 释放；确认 PC 本地打字恢复正常",
        2,
    ),
]


def log_lines() -> list[str]:
    """读取当前全部日志行（UTF-8，容错替换乱码）。"""
    if not LOG.exists():
        return []
    return LOG.read_text(encoding="utf-8", errors="replace").splitlines()


def has(seg: list[str], *needles: str) -> bool:
    return any(any(n in line for n in needles) for line in seg)


def count(seg: list[str], needle: str) -> int:
    return sum(needle in line for line in seg)


def evidence(seg: list[str], limit: int = 6) -> str:
    """挑出该段最有信息量的日志行作为证据。"""
    keys = (
        "opened COM", "rx LOST", "ping LOST", "UsbDisconnected", "UsbConnected",
        "BleLink", "Frames(", "HeartbeatTimeout", "退出中", "panic", "error",
    )
    picked = [ln for ln in seg if any(k in ln for k in keys)]
    # 去重但保序，避免 PONG 洪流淹没证据
    out: list[str] = []
    seen: set[str] = set()
    for ln in picked:
        if ln not in seen:
            seen.add(ln)
            out.append(ln)
    return " / ".join(out[:limit]) if out else "（无关键行）"


def check(scene: str, seg: list[str]) -> tuple[str, str]:
    """逐场景自动判据。返回 (PASS/FAIL/人工, 说明)。"""
    if scene == "A":
        lost = has(seg, "rx LOST", "ping LOST")
        down = has(seg, "UsbDisconnected")
        no_hb = not has(seg, "HeartbeatTimeout")
        ok = lost and down and no_hb
        return ("PASS" if ok else "FAIL",
                f"rx/ping LOST={lost} UsbDisconnected={down} 无HeartbeatTimeout={no_hb}")
    if scene == "B":
        opened = count(seg, "opened COM3")
        up = has(seg, "UsbConnected")
        return ("PASS" if opened and up else "FAIL",
                f"opened COM3×{opened} UsbConnected={up}（应无需重启程序）")
    if scene == "C":
        degraded = has(seg, "BleLink c=false", "BleLink c=false e=false")
        no_down = not has(seg, "UsbDisconnected", "rx LOST", "ping LOST")
        return ("PASS" if degraded and no_down else "FAIL",
                f"BLE 降级={degraded} 主状态未误断连={no_down}")
    if scene == "D":
        back = count(seg, "BleLink c=true e=true")
        no_down = not has(seg, "UsbDisconnected", "rx LOST", "ping LOST")
        return ("PASS" if back and no_down else "人工",
                f"PONG status=0x03 ×{back} 主状态未误断连={no_down}"
                + ("（BLE 重连较慢属预期，可在手机端确认）" if not back else ""))
    if scene == "E":
        frames = count(seg, "Frames(")
        return ("PASS" if frames else "人工",
                f"Frames(...) ×{frames}；PC 打字恢复需人工确认")
    return ("人工", "—")


def preflight() -> bool:
    ok = True
    if not EXE.is_file():
        print(f"[FAIL] 找不到 release 产物：{EXE}\n       先跑 cargo build --release -p pc-remote")
        return False
    try:
        out = subprocess.run(
            ["tasklist", "/FI", "IMAGENAME eq pc-remote.exe"],
            capture_output=True, text=True, timeout=10,
        ).stdout
        if "pc-remote.exe" in out:
            print("[WARN] 检测到已有 pc-remote.exe 进程，COM3 可能被占用；"
                  "请先退出它再运行本脚本。")
            ok = False
    except (OSError, subprocess.SubprocessError):
        pass  # 非 Windows 或 tasklist 不可用，不阻塞
    print("前置检查：")
    print("  [ ] 已关闭 idf.py monitor（COM3 独占）")
    print("  [ ] 手机已配对 PC-BT-Remote，蓝牙为开")
    print("  [ ] 固件 TX 自检 \\T 已关闭")
    print("  [ ] 本次用物理键盘 / 物理鼠标操作")
    print("  [ ] 全程不并行运行任何 firmware/*.py 串口脚本")
    try:
        input("\n确认以上无误后按回车开始（Ctrl+C 取消）… ")
    except KeyboardInterrupt:
        print("\n已取消。")
        return False
    return ok


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if not preflight():
        return 1

    logf = LOG.open("w", encoding="utf-8", errors="replace", buffering=1)
    proc = subprocess.Popen(
        [str(EXE)], cwd=str(ROOT), stdout=logf, stderr=subprocess.STDOUT,
    )
    print(f"\n已启动 pc-remote.exe (pid={proc.pid})，日志：{LOG.name}")
    print("等 3 秒让 COM3 打开 / BLE 稳定…\n")
    time.sleep(3)

    if proc.poll() is not None:
        print(f"[FAIL] 进程提前退出（code={proc.returncode}），请看 {LOG.name}")
        logf.close()
        return 1

    boot = log_lines()
    print(f"启动段判据：opened COM3={has(boot, 'opened COM')} "
          f"BLE 已连已加密={has(boot, 'BleLink c=true e=true')}")
    if not has(boot, "opened COM"):
        print("[WARN] 未看到 opened COM3，请检查设备/驱动；后续场景结果可能不可信。")

    rows: list[tuple[str, str, str, str, str]] = []
    try:
        for sid, name, hint, wait_s in SCENES:
            start = len(log_lines())
            print(f"\n── 场景 {sid}：{name} ──")
            print(f"   {hint}")
            input("   操作完成后按回车继续… ")
            time.sleep(wait_s)
            seg = log_lines()[start:]
            status, why = check(sid, seg)
            print(f"   => [{status}] {why}")
            print(f"   证据：{evidence(seg)}")
            rows.append((sid, name, status, why, evidence(seg)))

        print("\n── 收尾 ──")
        print("   请点右下角托盘图标 → 「退出」（或菜单 Quit），让程序走优雅退出路径。")
        input("   退出完成后按回车，脚本开始汇总… ")
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            print("   进程仍在运行，主动终止（退出摘要可能缺失）。")
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
    except KeyboardInterrupt:
        print("\n中断：终止 pc-remote 并保留已采日志。")
        proc.terminate()
    finally:
        logf.close()

    all_lines = log_lines()
    tail = all_lines[-40:]
    exit_line = next((ln for ln in reversed(all_lines) if "退出中" in ln), "（未采集到退出摘要）")
    bad = [ln for ln in all_lines
           if any(k in ln.lower() for k in ("panic", "error", "heartbeattimeout"))]
    print("\n" + "=" * 68)
    print(f"退出摘要：{exit_line}")
    print(f"全程异常行（panic/error/HeartbeatTimeout）：{len(bad)}")
    for ln in bad[:5]:
        print("   " + ln)
    print("=" * 68)

    lines = [
        "# 阶段 8.1 真机验收结果（由 verify_8_1.py 生成）",
        "",
        f"- 时间：{time.strftime('%Y-%m-%d %H:%M:%S')}",
        f"- 日志：`pc-app/{LOG.name}`（UTF-8）",
        f"- 启动段：opened COM3={has(all_lines, 'opened COM')}，"
        f"PONG status=0x03={has(all_lines, 'BleLink c=true e=true')}",
        f"- 退出摘要：`{exit_line}`",
        f"- 全程 panic/error/HeartbeatTimeout 行数：**{len(bad)}**",
        "",
        "| 场景 | 操作 | 结果 | 自动判据 | 日志证据 |",
        "| --- | --- | --- | --- | --- |",
    ]
    for sid, name, status, why, ev in rows:
        lines.append(f"| {sid} | {name} | {status} | {why} | {ev} |")
    lines += [
        "",
        "## 人工确认项（脚本无法判定）",
        "",
        "- [ ] A/E：手机端**无残留卡键**（拔线瞬间按住的键已全松）",
        "- [ ] B：插回后**未重启程序**、**未重新配对**即恢复",
        "- [ ] D：手机端打字 / 鼠标同步恢复（不是只看 PONG）",
        "- [ ] E：按 Q 后 PC 本地打字恢复正常（钩子已卸载）",
        "",
        "## 收尾段日志（末 40 行节选）",
        "",
        "```",
        *tail,
        "```",
        "",
    ]
    RESULT.write_text("\n".join(lines), encoding="utf-8")
    print(f"结果表已写入：{RESULT}")
    print("把表格内容贴回 docs/phase8.md §8.1 即可闭环。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
