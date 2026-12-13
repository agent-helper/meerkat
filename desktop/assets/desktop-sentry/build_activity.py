"""Rebuild activity-atlas.png with Pillow from the transparent artwork."""
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent
SIZE = 256
source = Image.open(ROOT / "activity-source.png").convert("RGBA")
half = source.width // 2


def part(col, row, width):
    region = source.crop((col * half, row * half, (col + 1) * half, (row + 1) * half))
    # Trim near-transparent pixels outside the artwork before scaling.
    region = region.crop(region.getchannel("A").point(lambda a: 255 if a > 12 else 0).getbbox())
    return region.resize((width, round(region.height * width / region.width)), Image.Resampling.LANCZOS)


def canvas():
    return Image.new("RGBA", (SIZE, SIZE))


sleep = part(0, 0, 220)
burrow = part(1, 0, 184)
eagle = part(0, 1, 96)
sentry = Image.open(ROOT / "frames/frame-008.png").convert("RGBA")
sentry.thumbnail((176, 176), Image.Resampling.LANCZOS)
frames = []
for lift in range(4):
    frame = canvas()
    body = sleep.resize((sleep.width, sleep.height + lift * 2), Image.Resampling.LANCZOS)
    frame.alpha_composite(body, (18, 237 - body.height))
    frames.append(frame)

for step in range(9):
    frame = canvas()
    frame.alpha_composite(burrow, (36, 240 - burrow.height))
    # The near lip occludes the animal as it drops below ground.
    lip = 240 - burrow.height // 2 + 4
    visible = round(sentry.height * (1 - max(0, step - 2) / 6))
    if visible:
        frame.alpha_composite(sentry.crop((0, 0, sentry.width, visible)), (42, lip - visible))
    frame.alpha_composite(eagle, (159 - step * 14, 5))
    frames.append(frame)

atlas = Image.new("RGBA", (SIZE * len(frames), SIZE))
for index, frame in enumerate(frames):
    atlas.alpha_composite(frame, (index * SIZE, 0))
atlas.save(ROOT / "activity-atlas.png")
