"""Build transparent Agent marks from the official icons in desktop/assets/agents/source/.

Run: uv run --with pillow python3 scripts/make_agent_icons.py
"""
import pathlib

from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parents[1]
SOURCE = ROOT / "desktop/assets/agents/source"
OUT = ROOT / "desktop/assets/agents"
SIZE = 128
MARGIN = 4
# Soft glow around the Codex cloud kept outside its opaque body, in source pixels.
GLOW = 28


def mean(pixels):
    return tuple(sum(p[c] for p in pixels) / len(pixels) for c in range(3))


def codex_mark():
    """Difference matte: the light and dark official icons share the cloud and differ only in the tile."""
    light = Image.open(SOURCE / "codex-light.png").convert("RGBA")
    dark = Image.open(SOURCE / "codex-dark.png").convert("RGBA")
    assert light.size == dark.size == (1024, 1024), (light.size, dark.size)
    lp, dp = light.load(), dark.load()
    # Tile columns left and right of the cloud; the tiles shade vertically only.
    beside = [*range(130, 170), *range(856, 896)]
    out = Image.new("RGBA", light.size, (0, 0, 0, 0))
    op = out.load()
    for y in range(light.height):
        bl = [lp[x, y] for x in beside if lp[x, y][3] == 255]
        bd = [dp[x, y] for x in beside if dp[x, y][3] == 255]
        if not bl or not bd:
            continue
        bl, bd = mean(bl), mean(bd)
        span = sum(abs(a - b) for a, b in zip(bl, bd)) / 3
        if span < 64:
            continue
        for x in range(170, 856):
            l, d = lp[x, y], dp[x, y]
            if l[3] < 255 or d[3] < 255:
                continue
            alpha = 1 - (sum(abs(l[c] - d[c]) for c in range(3)) / 3) / span
            if alpha < 0.02:
                continue
            alpha = min(alpha, 1.0)
            rgb = (
                round((l[c] - (1 - alpha) * bl[c] + d[c] - (1 - alpha) * bd[c]) / (2 * alpha))
                for c in range(3)
            )
            op[x, y] = (*(max(0, min(255, v)) for v in rgb), round(alpha * 255))
    # Keep only the cloud and its glow; tile edges add faint noise elsewhere.
    body = out.getchannel("A").point(lambda a: 255 if a > 128 else 0).getbbox()
    left, top, right, bottom = body
    keep = (left - GLOW, top - GLOW, right + GLOW, bottom + GLOW)
    clean = Image.new("RGBA", out.size, (0, 0, 0, 0))
    clean.paste(out.crop(keep), keep[:2])
    return clean.crop(clean.getbbox())


def claude_mark():
    """Key the orange spark off the official Claude Code tile, whose backdrop is flat."""
    tile = Image.open(SOURCE / "claude-code-tile.png").convert("RGBA")
    tp = tile.load()
    w, h = tile.size
    corners = [(30, 30), (w - 31, 30), (30, h - 31), (w - 31, h - 31)]
    backdrop = mean([tp[x, y] for x, y in corners])
    pixels = [tp[x, y] for y in range(h) for x in range(w) if tp[x, y][3] == 255]
    spark = mean(sorted(pixels, key=lambda p: p[0] - p[2])[-64:])
    axis = [s - b for s, b in zip(spark, backdrop)]
    length = sum(v * v for v in axis)
    out = Image.new("RGBA", tile.size, (0, 0, 0, 0))
    op = out.load()
    for y in range(h):
        for x in range(w):
            p = tp[x, y]
            # Project onto backdrop→spark so the grey tile rim does not count as spark.
            t = sum((p[c] - backdrop[c]) * axis[c] for c in range(3)) / length
            alpha = max(0.0, min(1.0, (t - 0.18) / 0.82)) * p[3] / 255
            if alpha > 0:
                op[x, y] = (*(round(v) for v in spark), round(alpha * 255))
    return out.crop(out.getbbox())


def square(mark):
    mark = mark.copy()
    mark.thumbnail((SIZE - 2 * MARGIN, SIZE - 2 * MARGIN), Image.LANCZOS)
    canvas = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    canvas.alpha_composite(mark, ((SIZE - mark.width) // 2, (SIZE - mark.height) // 2))
    return canvas


if __name__ == "__main__":
    icon = Image.open(SOURCE / "antigravity.ico").convert("RGBA")
    mark = icon.crop(icon.getbbox())
    mark = mark.resize((SIZE, round(mark.height * SIZE / mark.width)), Image.Resampling.LANCZOS)
    for name, mark in [("codex.png", codex_mark()), ("claude-code.png", claude_mark()), ("antigravity.png", mark)]:
        square(mark).save(OUT / name, optimize=True)
        print(f"wrote desktop/assets/agents/{name}")
    ios_assets = ROOT / "ios/Meerkat/Resources/Assets.xcassets/AntigravityAgent.imageset"
    (ios_assets / "antigravity.png").write_bytes((OUT / "antigravity.png").read_bytes())
