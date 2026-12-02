#!/usr/bin/env python3
"""生成 / 校验 ``tray/assets/tray.rgba``（阶段 8.5 方案 A：编译期内嵌图标）。

用法（任意工作目录均可，路径相对本脚本解析）：::

    python tray/tools/make_tray_rgba.py            # 重新生成 assets/tray.rgba
    python tray/tools/make_tray_rgba.py --check   # 只校验，不写文件；不一致返回 1

为什么需要这一步
----------------
``tray-icon 0.26.1`` 的 ``Icon::from_rgba(rgba, width, height)`` 期望 **straight RGBA**
（不是 BGRA、不是预乘 alpha）。其 Windows 实现 ``RgbaIcon::into_windows_icon`` 内部会
把每个像素 R/B 交换成 BGRA，并用反相 alpha 生成 AND mask，再交给 ``CreateIcon``。
本仓库的 ``tray.ico`` 是 Vista 风格 ICO：目录项里 32x32 那一帧是完整 PNG 数据，
而 PNG 规范本身就是 straight RGBA —— 因此解出 PNG 像素即可直接使用。

本机没有 Pillow，故这里只用 Python 标准库（struct / zlib / hashlib）实现
「ICO 目录解析 + PNG IDAT 解压 + filter 0~4 反算」。产物是固定 **32x32x4 = 4096 B**
的裸字节文件，供 ``tray/src/lib.rs`` 的 ``include_bytes!`` 在编译期嵌入 exe：
运行时不读任何文件，是「单文件可分发」的前提。

产物 ``tray.rgba`` 必须入库；换图标时先替换 ``tray.ico``，再重跑本脚本，
最后跑 ``cargo test -p tray``（内嵌字节长度 / 尺寸 / 内容不变量会校验）。

⚠️ 请勿手改 ``tray.rgba``：它有不可见字节，且 Rust 侧的常量 W/H 与文件强绑定。
"""

from __future__ import annotations

import hashlib
import struct
import sys
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parent / "assets"
SRC_ICO = ASSETS / "tray.ico"
OUT_RGBA = ASSETS / "tray.rgba"

TARGET_W, TARGET_H = 32, 32
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
CHANNELS = 4  # RGBA


class IconError(RuntimeError):
    """ICO / PNG 数据不符合预期（宁可报错也不产出错误颜色的图标）。"""


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def decode_png_rgba(data: bytes, want_w: int, want_h: int) -> bytes:
    """解一个 8-bit、非隔行、color type 2(RGB) 或 6(RGBA) 的 PNG 为 RGBA 原始字节。"""
    if not data.startswith(PNG_SIGNATURE):
        raise IconError("ICO 条目不是 PNG（本脚本只支持 Vista 风格 PNG 帧）")

    pos = 8
    ihdr: tuple[int, int, int, int, int] | None = None
    idat = bytearray()
    while pos + 8 <= len(data):
        length = struct.unpack_from(">I", data, pos)[0]
        ctype = data[pos + 4 : pos + 8]
        payload = data[pos + 8 : pos + 8 + length]
        if len(payload) != length:
            raise IconError(f"PNG chunk {ctype!r} 被截断")
        if ctype == b"IHDR":
            w, h, depth, color, interlace = struct.unpack_from(">IIBBB", payload, 0)
            ihdr = (w, h, depth, color, interlace)
        elif ctype == b"IDAT":
            idat.extend(payload)
        elif ctype == b"IEND":
            break
        pos += 12 + length  # 4 len + 4 type + payload + 4 crc

    if ihdr is None:
        raise IconError("PNG 缺 IHDR")
    w, h, depth, color, interlace = ihdr
    if (w, h) != (want_w, want_h):
        raise IconError(f"PNG 尺寸 {w}x{h} 与 ICO 目录声明的 {want_w}x{want_h} 不符")
    if depth != 8 or interlace != 0:
        raise IconError(f"只支持 8-bit 非隔行 PNG（实际 depth={depth} interlace={interlace}）")
    if color not in (2, 6):
        raise IconError(f"只支持 color type 2/6（实际 {color}）；调色板帧请先转成 RGBA")

    src_channels = 3 if color == 2 else 4
    stride = w * src_channels
    raw = zlib.decompress(bytes(idat))
    if len(raw) < h * (stride + 1):
        raise IconError("PNG 解压后字节不足")

    out = bytearray()
    prev = bytearray(stride)
    off = 0
    for _y in range(h):
        filt = raw[off]
        line = bytearray(raw[off + 1 : off + 1 + stride])
        off += stride + 1
        if filt == 1:  # Sub
            for i in range(src_channels, stride):
                line[i] = (line[i] + line[i - src_channels]) & 0xFF
        elif filt == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif filt == 3:  # Average
            for i in range(stride):
                left = line[i - src_channels] if i >= src_channels else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            for i in range(stride):
                left = line[i - src_channels] if i >= src_channels else 0
                up_left = prev[i - src_channels] if i >= src_channels else 0
                line[i] = (line[i] + _paeth(left, prev[i], up_left)) & 0xFF
        elif filt != 0:
            raise IconError(f"未知 PNG filter 类型 {filt}")

        if src_channels == 4:
            out.extend(line)
        else:
            for i in range(0, stride, 3):
                out.extend((line[i], line[i + 1], line[i + 2], 255))
        prev = line

    if len(out) != w * h * CHANNELS:
        raise IconError(f"解码结果 {len(out)} B，期望 {w * h * CHANNELS} B")
    return bytes(out)


def extract_rgba(ico: bytes) -> bytes:
    """从 ICO 目录里挑出 TARGET_W x TARGET_H 帧并解成 RGBA。"""
    reserved, typ, count = struct.unpack_from("<HHH", ico, 0)
    if reserved != 0 or typ != 1 or count == 0:
        raise IconError(f"非法 ICO 头：reserved={reserved} type={typ} count={count}")

    for i in range(count):
        w_b, h_b, _colors, _res, _planes, _bpp, size, offset = struct.unpack_from(
            "<BBBBHHII", ico, 6 + 16 * i
        )
        w, h = w_b or 256, h_b or 256
        if (w, h) == (TARGET_W, TARGET_H):
            frame = ico[offset : offset + size]
            if len(frame) != size:
                raise IconError(f"ICO 第 {i} 帧被截断（声明 {size} B）")
            return decode_png_rgba(frame, w, h)
    raise IconError(f"ICO 中没有 {TARGET_W}x{TARGET_H} 帧")


def describe(rgba: bytes) -> str:
    alphas = rgba[3::4]
    nonzero_rgb = sum(
        1 for i in range(0, len(rgba), 4) if rgba[i] or rgba[i + 1] or rgba[i + 2]
    )
    digest = hashlib.sha256(rgba).hexdigest()[:16]
    return (
        f"{TARGET_W}x{TARGET_H} RGBA, {len(rgba)} B, sha256={digest}..., "
        f"非透明像素={sum(1 for a in alphas if a)}/{len(alphas)}, "
        f"alpha∈[{min(alphas)},{max(alphas)}], 非黑像素={nonzero_rgb}, "
        f"首16B={rgba[:16].hex()}"
    )


def main(argv: list[str]) -> int:
    check_only = "--check" in argv
    rgba = extract_rgba(SRC_ICO.read_bytes())
    print(f"[SRC] {SRC_ICO}")
    print(f"[GEN] {describe(rgba)}")

    if check_only:
        if not OUT_RGBA.exists():
            print(f"[FAIL] 产物不存在：{OUT_RGBA}")
            return 1
        current = OUT_RGBA.read_bytes()
        if current != rgba:
            print(f"[FAIL] {OUT_RGBA}（{len(current)} B）与源 ICO 解码结果不一致，请重跑本脚本")
            return 1
        print(f"[OK] {OUT_RGBA} 与源 ICO 逐字节一致")
        return 0

    OUT_RGBA.write_bytes(rgba)
    print(f"[OK] 已写入 {OUT_RGBA}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except IconError as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        sys.exit(2)
