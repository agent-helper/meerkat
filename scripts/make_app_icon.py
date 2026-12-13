"""Prepare the app icons from the original artwork (requires Pillow).

macOS: a traditional icon; the inset rounded-square is a visual approximation, not an
Apple system mask. For layered Liquid Glass icons, use Apple's Icon Composer instead.

Windows: an `.ico` of the transparent artwork, which the window and taskbar show too
(`assets::app_icon`), and the same icon as a compiled resource (`.res`) that `build.rs`
links into `meerkat.exe` for Explorer, Start and pinned taskbar buttons.
"""
import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1]
# 16–128 pt at 1x and 2x: the largest Dock tile is 128 pt.
DOCK_TYPES = {b"ic07", b"ic08", b"ic11", b"ic12", b"ic13"}
# The sizes Windows asks an icon for, at 100–200 % scaling; 256 for large views.
WINDOWS_SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
RT_ICON, RT_GROUP_ICON = 3, 14


def dock_icns(full: bytes) -> bytes:
    """Keep only the representations the runtime Dock icon can display."""
    entries, offset = [], 8
    while offset < len(full):
        kind, length = struct.unpack(">4sI", full[offset : offset + 8])
        if kind in DOCK_TYPES:
            entries.append(full[offset : offset + length])
        offset += length
    toc = b"".join(entry[:8] for entry in entries)
    body = b"TOC " + struct.pack(">I", 8 + len(toc)) + toc + b"".join(entries)
    return b"icns" + struct.pack(">I", 8 + len(body)) + body


def resource(kind: int, name: int, data: bytes, flags: int) -> bytes:
    """One entry of a 32-bit `.res` file, named by ordinal, padded to 4 bytes."""
    header = struct.pack(
        "<IIHHHHIHHII", len(data), 32, 0xFFFF, kind, 0xFFFF, name, 0, flags, 0x0409, 0, 0
    )
    return header + data + b"\0" * (-len(data) % 4)


def icon_resources(ico: bytes) -> bytes:
    """`ico` as rc.exe compiles `1 ICON "x.ico"`: each image an RT_ICON numbered from 1,
    and the RT_GROUP_ICON 1 that lists them by number instead of by file offset."""
    _, _, count = struct.unpack("<HHH", ico[:6])
    images, group = [], struct.pack("<HHH", 0, 1, count)
    for index in range(count):
        entry = ico[6 + 16 * index : 6 + 16 * (index + 1)]
        width, height, colors, _, _, bits, size, offset = struct.unpack("<BBBBHHII", entry)
        images.append(resource(RT_ICON, index + 1, ico[offset : offset + size], 0x1010))
        # One color plane, as rc.exe writes; Pillow leaves the `.ico`'s at 0.
        group += struct.pack("<BBBBHHIH", width, height, colors, 0, 1, bits, size, index + 1)
    # A `.res` file starts with an empty entry that marks it as 32-bit.
    empty = struct.pack("<IIHHHHIHHII", 0, 32, 0xFFFF, 0, 0xFFFF, 0, 0, 0, 0, 0, 0)
    return empty + b"".join(images) + resource(RT_GROUP_ICON, 1, group, 0x1030)


def windows_icon():
    artwork = Image.open(ROOT / "desktop/assets/meerkat-icon-sentry-transparent.png").convert("RGBA")
    ico = ROOT / "desktop/assets/meerkat-app-icon.ico"
    artwork.save(ico, format="ICO", sizes=[(size, size) for size in WINDOWS_SIZES])
    res = ROOT / "desktop/assets/meerkat-app-icon.res"
    res.write_bytes(icon_resources(ico.read_bytes()))
    print(ico)
    print(res)


def main():
    scale = 3
    size, inset, radius = 1024, 100, 184
    artwork = Image.open(ROOT / "desktop/assets/meerkat-icon-sentry-ivory.png").convert("RGBA")
    side = (size - 2 * inset) * scale
    artwork = artwork.resize((side, side), Image.Resampling.LANCZOS)
    mask = Image.new("L", (side, side))
    ImageDraw.Draw(mask).rounded_rectangle(
        (0, 0, side - 1, side - 1), radius=radius * scale, fill=255
    )
    artwork.putalpha(mask)
    canvas = Image.new("RGBA", (size * scale, size * scale))
    shadow_alpha = Image.new("L", canvas.size)
    shadow_alpha.paste(mask, (inset * scale, (inset + 12) * scale))
    shadow_alpha = shadow_alpha.filter(ImageFilter.GaussianBlur(12 * scale))
    shadow_alpha = shadow_alpha.point(lambda alpha: round(alpha * 0.22))
    shadow = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    shadow.putalpha(shadow_alpha)
    canvas.alpha_composite(shadow)
    canvas.alpha_composite(artwork, (inset * scale, inset * scale))
    canvas = canvas.resize((size, size), Image.Resampling.LANCZOS)
    # Full icon for the bundle's Resources (Finder, Launchpad); the binary embeds the Dock subset.
    bundle = ROOT / "desktop/assets/meerkat-app-icon.icns"
    canvas.save(bundle, format="ICNS")
    dock = ROOT / "desktop/assets/meerkat-dock-icon.icns"
    dock.write_bytes(dock_icns(bundle.read_bytes()))
    print(bundle)
    print(dock)
    windows_icon()


if __name__ == "__main__":
    main()
