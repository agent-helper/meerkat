"""Rebuild the sea otter desktop pet atlases and previews using only Python stdlib + ffmpeg.

Outputs in desktop/assets/desktop-otter/:
  - otter-atlas.png   : 6144x256 RGBA (24 frames @ 30 FPS = 800ms loop, 5 rapid horizontal strikes = 6.25 Hz)
  - otter-preview.gif : exact runtime shell-smash loop at 30 FPS
  - sleep-atlas.png   : 6144x256 RGBA (24 frames @ 10 FPS = 2.4s loop, fixed water patch + swaying hand-holding otters + radiating ripples)
  - sleep-preview.gif : exact runtime sleep drift loop at 10 FPS
  - rig.json          : frame counts, timing, strike schedule, and invariant metadata

Sources:
  - source-shell-keyframes.png : transparent 2x2 horizontal-grip shell-smash keyframe sheet
  - source-sleep.png           : transparent hand-holding sleeping sea otters floating in water
  - source-sleep-water.png     : matching transparent water-only background plate
"""

from __future__ import annotations

import collections
import json
import math
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent
WORK_SIZE = 384
OUT_SIZE = 256
SHELL_FRAMES = 24
SHELL_FPS = 30
SLEEP_FRAMES = 24
SLEEP_FPS = 10

# At 256px, all shell-smash motion stays inside x in [44, 207), y < 161 so the
# lower belly, hind flippers, and outer water patch stay byte-identical across frames.
ACTION_256 = {"x0": 44, "x1": 207, "y1": 161}
ACTION_X0 = round(ACTION_256["x0"] * WORK_SIZE / OUT_SIZE)  # 66
ACTION_X1 = round(ACTION_256["x1"] * WORK_SIZE / OUT_SIZE)  # 310
ACTION_Y1 = round(ACTION_256["y1"] * WORK_SIZE / OUT_SIZE)  # 241


def run_ffmpeg(args: list[str], data: bytes | None = None) -> bytes:
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", *args],
        input=data,
        capture_output=True,
        check=True,
    )
    return proc.stdout


def load_rgba(path: Path, vf: str | None = None) -> bytearray:
    args = ["-i", str(path)]
    if vf:
        args += ["-vf", vf]
    args += ["-f", "rawvideo", "-pix_fmt", "rgba", "-"]
    return bytearray(run_ffmpeg(args))


def premultiply(buf: bytearray) -> bytearray:
    out = bytearray(len(buf))
    for i in range(0, len(buf), 4):
        a = buf[i + 3]
        out[i] = (buf[i] * a + 127) // 255
        out[i + 1] = (buf[i + 1] * a + 127) // 255
        out[i + 2] = (buf[i + 2] * a + 127) // 255
        out[i + 3] = a
    return out


def unpremultiply(buf: bytearray) -> bytearray:
    out = bytearray(len(buf))
    for i in range(0, len(buf), 4):
        a = buf[i + 3]
        if a > 0:
            out[i] = min(255, (buf[i] * 255 + a // 2) // a)
            out[i + 1] = min(255, (buf[i + 1] * 255 + a // 2) // a)
            out[i + 2] = min(255, (buf[i + 2] * 255 + a // 2) // a)
            out[i + 3] = a
    return out


def smoothstep(a: float, b: float, x: float) -> float:
    u = max(0.0, min(1.0, (x - a) / (b - a)))
    return u * u * (3.0 - 2.0 * u)


def bilinear(img: bytearray, w: int, h: int, x: float, y: float) -> tuple[float, float, float, float]:
    if x < 0.0 or y < 0.0 or x >= w - 1.0 or y >= h - 1.0:
        if x < -1.0 or y < -1.0 or x >= w or y >= h:
            return (0.0, 0.0, 0.0, 0.0)
        x = max(0.0, min(w - 1.001, x))
        y = max(0.0, min(h - 1.001, y))
    xx = int(x)
    yy = int(y)
    fx = x - xx
    fy = y - yy
    x1 = xx + 1
    y1 = yy + 1
    w00 = (1.0 - fx) * (1.0 - fy)
    w10 = fx * (1.0 - fy)
    w01 = (1.0 - fx) * fy
    w11 = fx * fy
    i00 = (yy * w + xx) * 4
    i10 = (yy * w + x1) * 4
    i01 = (y1 * w + xx) * 4
    i11 = (y1 * w + x1) * 4
    return (
        img[i00] * w00 + img[i10] * w10 + img[i01] * w01 + img[i11] * w11,
        img[i00 + 1] * w00 + img[i10 + 1] * w10 + img[i01 + 1] * w01 + img[i11 + 1] * w11,
        img[i00 + 2] * w00 + img[i10 + 2] * w10 + img[i01 + 2] * w01 + img[i11 + 2] * w11,
        img[i00 + 3] * w00 + img[i10 + 3] * w10 + img[i01 + 3] * w01 + img[i11 + 3] * w11,
    )


def signed_area2(a: tuple[float, float], b: tuple[float, float], c: tuple[float, float]) -> float:
    return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])


def circumcircle(
    a: tuple[float, float], b: tuple[float, float], c: tuple[float, float]
) -> tuple[float, float, float] | None:
    d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]))
    if abs(d) < 1e-8:
        return None
    aa = a[0] * a[0] + a[1] * a[1]
    bb = b[0] * b[0] + b[1] * b[1]
    cc = c[0] * c[0] + c[1] * c[1]
    x = (aa * (b[1] - c[1]) + bb * (c[1] - a[1]) + cc * (a[1] - b[1])) / d
    y = (aa * (c[0] - b[0]) + bb * (a[0] - c[0]) + cc * (b[0] - a[0])) / d
    return (x, y, (x - a[0]) ** 2 + (y - a[1]) ** 2)


def triangulate(pts: list[tuple[float, float]]) -> list[tuple[int, int, int]]:
    n = len(pts)
    ps = [*pts, (-2000.0, -2000.0), (2000.0, -2000.0), (0.0, 3000.0)]
    tris = [(n, n + 1, n + 2)]
    for k in range(n):
        bad = []
        for t in tris:
            cc = circumcircle(ps[t[0]], ps[t[1]], ps[t[2]])
            if cc and (ps[k][0] - cc[0]) ** 2 + (ps[k][1] - cc[1]) ** 2 <= cc[2] + 1e-6:
                bad.append(t)
        edge_counts: dict[tuple[int, int], int] = {}
        for t in bad:
            for j in range(3):
                e = (t[j], t[(j + 1) % 3])
                if e[0] > e[1]:
                    e = (e[1], e[0])
                edge_counts[e] = edge_counts.get(e, 0) + 1
        bad_set = set(bad)
        tris = [t for t in tris if t not in bad_set]
        for (u, v), count in edge_counts.items():
            if count == 1:
                tris.append((u, v, k))
    return [t for t in tris if t[0] < n and t[1] < n and t[2] < n]


def make_shell_mesh(p: dict[str, tuple[float, float]]) -> list[tuple[float, float]]:
    """Non-overlapping anatomical landmarks inside the active upper action box (384x384)."""
    return [
        # Fixed outer box boundary (0..7)
        (float(ACTION_X0), 0.0),
        (192.0, 0.0),
        (float(ACTION_X1), 0.0),
        (float(ACTION_X1), 120.0),
        (float(ACTION_X1), float(ACTION_Y1)),
        (192.0, float(ACTION_Y1)),
        (float(ACTION_X0), float(ACTION_Y1)),
        (float(ACTION_X0), 120.0),
        # Head & facial landmarks (8..13)
        p["crown"],
        p["ear_l"],
        p["ear_r"],
        p["eye_l"],
        p["eye_r"],
        p["nose"],
        # Forepaws & horizontal scallop landmarks (14..17)
        p["paw_l"],
        p["paw_r"],
        p["shell_top"],
        p["shell_bot"],
    ]


def warp_single_pm(
    label: str,
    base_pm: bytearray,
    img_pm: bytearray,
    src_pts: list[tuple[float, float]],
    dst_pts: list[tuple[float, float]],
) -> bytearray:
    """Warp img_pm from src_pts -> dst_pts inside ACTION box (used to stabilize head height)."""
    tris = triangulate(dst_pts)
    for i0, i1, i2 in tris:
        sa = signed_area2(src_pts[i0], src_pts[i1], src_pts[i2])
        sb = signed_area2(dst_pts[i0], dst_pts[i1], dst_pts[i2])
        if sa * sb <= 0:
            raise ValueError(f"Folded triangle ({i0},{i1},{i2}) in {label}: src={sa:.1f}, dst={sb:.1f}")

    out = bytearray(base_pm)
    for i0, i1, i2 in tris:
        p, q, r = dst_pts[i0], dst_pts[i1], dst_pts[i2]
        d = (q[1] - r[1]) * (p[0] - r[0]) + (r[0] - q[0]) * (p[1] - r[1])
        if abs(d) < 1e-7:
            continue
        inv_d = 1.0 / d
        minx = max(ACTION_X0, math.floor(min(p[0], q[0], r[0])))
        maxx = min(ACTION_X1 - 1, math.ceil(max(p[0], q[0], r[0])))
        miny = max(0, math.floor(min(p[1], q[1], r[1])))
        maxy = min(ACTION_Y1 - 1, math.ceil(max(p[1], q[1], r[1])))
        s0, s1, s2 = src_pts[i0], src_pts[i1], src_pts[i2]
        qr_y = q[1] - r[1]
        rq_x = r[0] - q[0]
        rp_y = r[1] - p[1]
        pr_x = p[0] - r[0]
        rx, ry = r[0], r[1]
        for y in range(miny, maxy + 1):
            dy = y - ry
            row_off = y * WORK_SIZE
            for x in range(minx, maxx + 1):
                dx = x - rx
                w1 = (qr_y * dx + rq_x * dy) * inv_d
                w2 = (rp_y * dx + pr_x * dy) * inv_d
                w3 = 1.0 - w1 - w2
                if w1 < -1e-5 or w2 < -1e-5 or w3 < -1e-5:
                    continue
                sx = s0[0] * w1 + s1[0] * w2 + s2[0] * w3
                sy = s0[1] * w1 + s1[1] * w2 + s2[1] * w3
                ca = bilinear(img_pm, WORK_SIZE, WORK_SIZE, sx, sy)
                oi = (row_off + x) * 4
                out[oi] = min(255, max(0, round(ca[0])))
                out[oi + 1] = min(255, max(0, round(ca[1])))
                out[oi + 2] = min(255, max(0, round(ca[2])))
                out[oi + 3] = min(255, max(0, round(ca[3])))
    return out


def morph_upper_pm(
    label: str,
    base_pm: bytearray,
    img_a_pm: bytearray,
    pts_a: list[tuple[float, float]],
    img_b_pm: bytearray,
    pts_b: list[tuple[float, float]],
    u: float,
    tri_cache: dict[str, list[tuple[int, int, int]]],
) -> bytearray:
    """Fold-verified piecewise-affine warp in premultiplied RGBA inside ACTION box."""
    if label not in tri_cache:
        mid_ref = [((pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5) for pa, pb in zip(pts_a, pts_b)]
        tris = triangulate(mid_ref)
        for i0, i1, i2 in tris:
            sa = signed_area2(pts_a[i0], pts_a[i1], pts_a[i2])
            sb = signed_area2(pts_b[i0], pts_b[i1], pts_b[i2])
            if sa * sb <= 0:
                raise ValueError(
                    f"Folded triangle ({i0},{i1},{i2}) in {label}: areaA={sa:.1f}, areaB={sb:.1f}"
                )
        tri_cache[label] = tris
    tris = tri_cache[label]

    mid = [(pa[0] * (1.0 - u) + pb[0] * u, pa[1] * (1.0 - u) + pb[1] * u) for pa, pb in zip(pts_a, pts_b)]
    out = bytearray(base_pm)
    inv_u = 1.0 - u

    for i0, i1, i2 in tris:
        p, q, r = mid[i0], mid[i1], mid[i2]
        d = (q[1] - r[1]) * (p[0] - r[0]) + (r[0] - q[0]) * (p[1] - r[1])
        if abs(d) < 1e-7:
            continue
        inv_d = 1.0 / d
        minx = max(ACTION_X0, math.floor(min(p[0], q[0], r[0])))
        maxx = min(ACTION_X1 - 1, math.ceil(max(p[0], q[0], r[0])))
        miny = max(0, math.floor(min(p[1], q[1], r[1])))
        maxy = min(ACTION_Y1 - 1, math.ceil(max(p[1], q[1], r[1])))
        pa0, pa1, pa2 = pts_a[i0], pts_a[i1], pts_a[i2]
        pb0, pb1, pb2 = pts_b[i0], pts_b[i1], pts_b[i2]
        qr_y = q[1] - r[1]
        rq_x = r[0] - q[0]
        rp_y = r[1] - p[1]
        pr_x = p[0] - r[0]
        rx, ry = r[0], r[1]

        for y in range(miny, maxy + 1):
            dy = y - ry
            row_off = y * WORK_SIZE
            for x in range(minx, maxx + 1):
                dx = x - rx
                w1 = (qr_y * dx + rq_x * dy) * inv_d
                w2 = (rp_y * dx + pr_x * dy) * inv_d
                w3 = 1.0 - w1 - w2
                if w1 < -1e-5 or w2 < -1e-5 or w3 < -1e-5:
                    continue
                ax = pa0[0] * w1 + pa1[0] * w2 + pa2[0] * w3
                ay = pa0[1] * w1 + pa1[1] * w2 + pa2[1] * w3
                bx = pb0[0] * w1 + pb1[0] * w2 + pb2[0] * w3
                by = pb0[1] * w1 + pb1[1] * w2 + pb2[1] * w3
                ca = bilinear(img_a_pm, WORK_SIZE, WORK_SIZE, ax, ay)
                cb = bilinear(img_b_pm, WORK_SIZE, WORK_SIZE, bx, by)
                oi = (row_off + x) * 4
                out[oi] = min(255, max(0, round(ca[0] * inv_u + cb[0] * u)))
                out[oi + 1] = min(255, max(0, round(ca[1] * inv_u + cb[1] * u)))
                out[oi + 2] = min(255, max(0, round(ca[2] * inv_u + cb[2] * u)))
                out[oi + 3] = min(255, max(0, round(ca[3] * inv_u + cb[3] * u)))
    return out


def shift_and_lock_quad(
    quad_pm: bytearray, base_pm: bytearray, dx: float, dy: float
) -> bytearray:
    """Shift a keyframe by (dx, dy) and feather-lock outside the ACTION box onto base_pm."""
    out = bytearray(base_pm)
    for y in range(ACTION_Y1):
        wy = 1.0 - smoothstep(ACTION_Y1 - 24, ACTION_Y1 - 2, y)
        for x in range(ACTION_X0, ACTION_X1):
            wx = smoothstep(ACTION_X0, ACTION_X0 + 14, x) * (1.0 - smoothstep(ACTION_X1 - 14, ACTION_X1, x))
            w = wx * wy
            if w <= 0.0:
                continue
            ca = bilinear(quad_pm, WORK_SIZE, WORK_SIZE, x - dx, y - dy)
            oi = (y * WORK_SIZE + x) * 4
            inv = 1.0 - w
            out[oi] = min(255, max(0, round(ca[0] * w + base_pm[oi] * inv)))
            out[oi + 1] = min(255, max(0, round(ca[1] * w + base_pm[oi + 1] * inv)))
            out[oi + 2] = min(255, max(0, round(ca[2] * w + base_pm[oi + 2] * inv)))
            out[oi + 3] = min(255, max(0, round(ca[3] * w + base_pm[oi + 3] * inv)))
    return out


def overlay_ballistic_sprays(
    frame_pm: bytearray, frame_idx: int, sprays: list[dict[str, float]]
) -> None:
    """Draw crisp bright water spray droplets launched from flat shell-stone contact."""
    for drop in sprays:
        age = (frame_idx - drop["start"]) % SHELL_FRAMES
        if age >= drop["life"]:
            continue
        cx = drop["x"] + drop["vx"] * age
        cy = drop["y"] + drop["vy"] * age + 0.85 * age * age
        r = drop["r"]
        fade = 0.90 * (1.0 - age / drop["life"]) ** 1.15
        minx = max(ACTION_X0 + 2, math.floor(cx - r - 1))
        maxx = min(ACTION_X1 - 3, math.ceil(cx + r + 1))
        miny = max(2, math.floor(cy - r - 1))
        maxy = min(ACTION_Y1 - 3, math.ceil(cy + r + 1))
        for y in range(miny, maxy + 1):
            for x in range(minx, maxx + 1):
                d = math.hypot(x + 0.5 - cx, y + 0.5 - cy)
                a = fade * max(0.0, min(1.0, r - d + 0.55))
                if a <= 0.0:
                    continue
                core = 1.0 - 0.16 * min(1.0, d / max(0.5, r))
                sr = 232.0 * core * a
                sg = 246.0 * core * a
                sb = 255.0 * core * a
                sa = 255.0 * a
                oi = (y * WORK_SIZE + x) * 4
                keep = 1.0 - a
                frame_pm[oi] = min(255, round(sr + frame_pm[oi] * keep))
                frame_pm[oi + 1] = min(255, round(sg + frame_pm[oi + 1] * keep))
                frame_pm[oi + 2] = min(255, round(sb + frame_pm[oi + 2] * keep))
                frame_pm[oi + 3] = min(255, round(sa + frame_pm[oi + 3] * keep))


def downscale_pm_to_256(buf_pm: bytearray) -> bytearray:
    """Downscale 384x384 premultiplied RGBA to 256x256 straight RGBA cleanly via ffmpeg Lanczos."""
    straight = unpremultiply(buf_pm)
    return bytearray(
        run_ffmpeg(
            [
                "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{WORK_SIZE}x{WORK_SIZE}", "-i", "-",
                "-vf", f"scale={OUT_SIZE}:{OUT_SIZE}:flags=lanczos",
                "-f", "rawvideo", "-pix_fmt", "rgba", "-",
            ],
            bytes(straight),
        )
    )


def build_shell_smash() -> dict:
    """Build 24-frame rapid horizontal-grip shell-smash animation with steady head (minimal recoil)."""
    source = ROOT / "source-shell-keyframes.png"
    raw_quads: dict[str, bytearray] = {}
    quad_layout = {
        "rest": (0, 0),
        "mid": (1, 0),
        "high": (0, 1),
        "impact": (1, 1),
    }
    for name, (col, row) in quad_layout.items():
        buf = load_rgba(
            source,
            f"crop=iw/2:ih/2:iw/2*{col}:ih/2*{row},scale={WORK_SIZE}:{WORK_SIZE}:flags=lanczos",
        )
        raw_quads[name] = premultiply(buf)

    # Align rest onto centered framing (-3, -9 at 384px = -4, -12 at 512px)
    base_shift = (-3.0, -9.0)
    base_pm = bytearray(WORK_SIZE * WORK_SIZE * 4)
    for y in range(WORK_SIZE):
        for x in range(WORK_SIZE):
            c = bilinear(raw_quads["rest"], WORK_SIZE, WORK_SIZE, x - base_shift[0], y - base_shift[1])
            oi = (y * WORK_SIZE + x) * 4
            base_pm[oi] = min(255, max(0, round(c[0])))
            base_pm[oi + 1] = min(255, max(0, round(c[1])))
            base_pm[oi + 2] = min(255, max(0, round(c[2])))
            base_pm[oi + 3] = min(255, max(0, round(c[3])))

    # Pairwise alignment offsets (512px calibration * 0.75 + base_shift)
    quad_shifts = {
        "rest": base_shift,
        "mid": (0.0 + base_shift[0], 0.0 + base_shift[1]),
        "high": (-1.0 * 0.75 + base_shift[0], 31.0 * 0.75 + base_shift[1]),
        "impact": (0.0 + base_shift[0], 31.0 * 0.75 + base_shift[1]),
    }

    aligned_pm: dict[str, bytearray] = {"rest": base_pm}
    for name in ("mid", "high", "impact"):
        dx, dy = quad_shifts[name]
        aligned_pm[name] = shift_and_lock_quad(raw_quads[name], base_pm, dx, dy)

    # Measured raw landmarks in 384x384 aligned space
    raw_lm_dict: dict[str, dict[str, tuple[float, float]]] = {
        "rest": {
            "crown": (192.0, 49.0), "ear_l": (118.0, 87.0), "ear_r": (266.0, 94.0),
            "eye_l": (157.0, 86.0), "eye_r": (226.0, 94.0), "nose": (193.0, 114.0),
            "paw_l": (148.0, 198.0), "paw_r": (238.0, 198.0),
            "shell_top": (193.0, 179.0), "shell_bot": (193.0, 208.0),
        },
        "mid": {
            "crown": (192.0, 39.0), "ear_l": (117.0, 78.0), "ear_r": (266.0, 86.0),
            "eye_l": (156.0, 78.0), "eye_r": (226.0, 86.0), "nose": (193.0, 107.0),
            "paw_l": (146.0, 178.0), "paw_r": (240.0, 178.0),
            "shell_top": (193.0, 155.0), "shell_bot": (193.0, 184.0),
        },
        "high": {
            "crown": (192.0, 41.0), "ear_l": (119.0, 79.0), "ear_r": (266.0, 90.0),
            "eye_l": (157.0, 81.0), "eye_r": (229.0, 90.0), "nose": (193.0, 110.0),
            "paw_l": (146.0, 168.0), "paw_r": (240.0, 168.0),
            "shell_top": (193.0, 143.0), "shell_bot": (193.0, 182.0),
        },
        "impact": {
            "crown": (192.0, 46.0), "ear_l": (118.0, 89.0), "ear_r": (266.0, 94.0),
            "eye_l": (157.0, 84.0), "eye_r": (228.0, 89.0), "nose": (193.0, 110.0),
            "paw_l": (148.0, 202.0), "paw_r": (238.0, 202.0),
            "shell_top": (193.0, 186.0), "shell_bot": (193.0, 214.0),
        },
    }

    # Stabilize head positions across keyframes so the head stays naturally steady:
    # only a restrained ~1.5-2.0px (at 256px) micro-recoil on impact, while the
    # forepaws and horizontal shell carry the crisp, rapid hammering travel!
    head_keys = ("crown", "ear_l", "ear_r", "eye_l", "eye_r", "nose")
    head_dy_target = {"rest": 0.0, "mid": -1.2, "high": -2.2, "impact": 2.8}
    rest_dict = raw_lm_dict["rest"]

    steady_pm: dict[str, bytearray] = {"rest": aligned_pm["rest"]}
    lm: dict[str, list[tuple[float, float]]] = {"rest": make_shell_mesh(rest_dict)}
    for name in ("mid", "high", "impact"):
        src_pts = make_shell_mesh(raw_lm_dict[name])
        dst_dict = dict(raw_lm_dict[name])
        dy_h = head_dy_target[name]
        for hk in head_keys:
            rx, ry = rest_dict[hk]
            dst_dict[hk] = (rx, ry + dy_h)
        dst_pts = make_shell_mesh(dst_dict)
        steady_pm[name] = warp_single_pm(f"stabilize_{name}", base_pm, aligned_pm[name], src_pts, dst_pts)
        lm[name] = dst_pts

    # Authentic real sea otter rapid-fire hammering schedule (24 frames @ 30 FPS = 800ms):
    # 5 crisp rapid horizontal strikes (6.25 Hz!) with natural burst rhythm.
    # Impacts land on frames 0, 4, 8, 13, 17 -> 133ms, 133ms, 167ms, 133ms, 233ms.
    schedule: list[tuple[str, str, float]] = [
        # Strike 1 (frames 0..3 = 133ms, rapid tap)
        ("impact", "impact", 0.0),  # 0: IMPACT 1
        ("impact", "mid", 0.72),    # 1: snappy rebound lift
        ("mid", "high", 0.48),      # 2: rapid mid-high lift
        ("mid", "impact", 0.62),    # 3: fast flat slam down
        # Strike 2 (frames 4..7 = 133ms, rapid tap)
        ("impact", "impact", 0.0),  # 4: IMPACT 2
        ("impact", "mid", 0.75),    # 5: snappy rebound lift
        ("mid", "high", 0.32),      # 6: quick light lift
        ("mid", "impact", 0.65),    # 7: fast flat slam down
        # Strike 3 (frames 8..12 = 167ms, brisk higher whack)
        ("impact", "impact", 0.0),  # 8: IMPACT 3
        ("impact", "mid", 0.60),    # 9: lift
        ("mid", "high", 0.60),      # 10: rising high
        ("high", "high", 0.0),      # 11: PEAK HORIZONTAL LIFT
        ("high", "impact", 0.62),   # 12: power flat slam down
        # Strike 4 (frames 13..16 = 133ms, quick follow-up tap)
        ("impact", "impact", 0.0),  # 13: IMPACT 4
        ("impact", "mid", 0.75),    # 14: fast lift
        ("mid", "high", 0.42),      # 15: quick lift
        ("mid", "impact", 0.64),    # 16: slam down
        # Strike 5 + brief re-grip + high lift into Frame 0 (frames 17..23 = 233ms)
        ("impact", "impact", 0.0),  # 17: IMPACT 5
        ("impact", "rest", 0.75),   # 18: brief flat contact settle
        ("rest", "mid", 0.48),      # 19: brisk lift
        ("mid", "high", 0.40),      # 20: rising lift
        ("mid", "high", 0.85),      # 21: high lift
        ("high", "high", 0.0),      # 22: PEAK LIFT
        ("high", "impact", 0.64),   # 23: fast slam -> frame 0 IMPACT!
    ]
    assert len(schedule) == SHELL_FRAMES

    # Deterministic ballistic water sprays on every impact frame.
    seed = 0x5EAF00D
    def rand(a: float, b: float) -> float:
        nonlocal seed
        seed = (seed * 1664525 + 1013904223) & 0xFFFFFFFF
        return a + (b - a) * (seed / 2**32)

    impact_frames = [(0, 1.0), (4, 0.75), (8, 0.9), (13, 1.1), (17, 0.85)]
    sprays: list[dict[str, float]] = []
    for start_f, amp in impact_frames:
        count = round(6 + 5 * amp)
        for _ in range(count):
            x = 192.0 + rand(-26.0, 26.0)
            sprays.append({
                "start": start_f,
                "x": x,
                "y": 210.0 + rand(-6.0, 4.0),
                "vx": rand(-6.5, 6.5) + (x - 192.0) * 0.25,
                "vy": -rand(5.0, 10.5) * math.sqrt(amp),
                "life": rand(2.5, 4.2),
                "r": rand(1.3, 2.5) * (0.75 + 0.25 * amp),
            })

    tri_cache: dict[str, list[tuple[int, int, int]]] = {}
    frames_256: list[bytearray] = []
    for f, (ka, kb, u) in enumerate(schedule):
        if ka == kb or u <= 0.0:
            work_pm = bytearray(steady_pm[ka])
        elif u >= 1.0:
            work_pm = bytearray(steady_pm[kb])
        else:
            work_pm = morph_upper_pm(
                f"{ka}->{kb}", base_pm, steady_pm[ka], lm[ka], steady_pm[kb], lm[kb], u, tri_cache
            )
        overlay_ballistic_sprays(work_pm, f, sprays)
        frames_256.append(downscale_pm_to_256(work_pm))

    # Enforce exact byte-identity outside ACTION_256.
    ref0 = frames_256[0]
    x0, x1, y1 = ACTION_256["x0"], ACTION_256["x1"], ACTION_256["y1"]
    motion = 0
    head_motion = 0
    for f in range(1, SHELL_FRAMES):
        cur = frames_256[f]
        for y in range(OUT_SIZE):
            row = y * OUT_SIZE
            for x in range(OUT_SIZE):
                oi = (row + x) * 4
                if x < x0 or x >= x1 or y >= y1:
                    cur[oi : oi + 4] = ref0[oi : oi + 4]
                elif cur[oi : oi + 4] != ref0[oi : oi + 4]:
                    motion += 1
                    if y < 80:
                        head_motion += 1
    if motion <= 100_000 or head_motion == 0:
        raise RuntimeError(f"Insufficient shell-smash motion: total={motion}, head={head_motion}")

    raw_all = b"".join(frames_256)
    run_ffmpeg(
        [
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", f"{OUT_SIZE}x{OUT_SIZE}", "-r", str(SHELL_FPS), "-i", "-",
            "-vf", f"tile={SHELL_FRAMES}x1", "-frames:v", "1",
            str(ROOT / "otter-atlas.png"),
        ],
        raw_all,
    )
    run_ffmpeg(
        [
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", f"{OUT_SIZE}x{OUT_SIZE}", "-r", str(SHELL_FPS), "-i", "-",
            "-filter_complex",
            "split[a][b];[a]palettegen=reserve_transparent=1:stats_mode=diff[p];"
            "[b][p]paletteuse=alpha_threshold=128:dither=bayer:bayer_scale=3",
            "-loop", "0", str(ROOT / "otter-preview.gif"),
        ],
        raw_all,
    )
    print(f"Built otter-atlas.png ({SHELL_FRAMES} frames @ {SHELL_FPS} FPS, 5 horizontal strikes = 6.25 Hz; motion={motion}, head={head_motion}).")
    return {
        "frames": SHELL_FRAMES,
        "fps": SHELL_FPS,
        "cycle_ms": round(SHELL_FRAMES / SHELL_FPS * 1000),
        "grip": "horizontal",
        "strikes_per_cycle": len(impact_frames),
        "strikes_hz": round(len(impact_frames) / (SHELL_FRAMES / SHELL_FPS), 2),
        "impact_frames": [f for f, _ in impact_frames],
        "action_box": ACTION_256,
    }


def extract_sleeping_otters_layer(s384: bytearray, w384: bytearray) -> tuple[bytearray, list[float]]:
    """Separate the two hand-holding sea otters cleanly from the surrounding teal water patch.
    Returns (otters_pm, water_edge_weight) in 384x384 space.
    """
    n = WORK_SIZE * WORK_SIZE
    is_water = bytearray(n)

    def water_like(idx: int) -> bool:
        o = idx * 4
        if s384[o + 3] < 32:
            return True
        r, g, b = s384[o], s384[o + 1], s384[o + 2]
        wr, wg, wb = w384[o], w384[o + 1], w384[o + 2]
        cool = (b - r) >= 12 and (g - r) >= 4
        very_cool = (b - r) >= 20
        diff = abs(r - wr) + abs(g - wg) + abs(b - wb)
        return very_cool or (cool and diff < 160)

    q: collections.deque[int] = collections.deque()
    for x in range(WORK_SIZE):
        for idx in (x, (WORK_SIZE - 1) * WORK_SIZE + x):
            if not is_water[idx] and water_like(idx):
                is_water[idx] = 1
                q.append(idx)
    for y in range(1, WORK_SIZE - 1):
        for idx in (y * WORK_SIZE, y * WORK_SIZE + WORK_SIZE - 1):
            if not is_water[idx] and water_like(idx):
                is_water[idx] = 1
                q.append(idx)
    while q:
        idx = q.popleft()
        y, x = divmod(idx, WORK_SIZE)
        for ni in (
            idx - 1 if x > 0 else -1,
            idx + 1 if x + 1 < WORK_SIZE else -1,
            idx - WORK_SIZE if y > 0 else -1,
            idx + WORK_SIZE if y + 1 < WORK_SIZE else -1,
        ):
            if ni >= 0 and not is_water[ni] and water_like(ni):
                is_water[ni] = 1
                q.append(ni)

    # Keep ONLY the single largest connected non-water component (the two hand-holding otters)
    comp = bytearray(n)
    best_pixels: list[int] = []
    for i in range(n):
        if not is_water[i] and not comp[i]:
            cur: list[int] = []
            cq: collections.deque[int] = collections.deque([i])
            comp[i] = 1
            while cq:
                u = cq.popleft()
                cur.append(u)
                y, x = divmod(u, WORK_SIZE)
                for ni in (
                    u - 1 if x > 0 else -1,
                    u + 1 if x + 1 < WORK_SIZE else -1,
                    u - WORK_SIZE if y > 0 else -1,
                    u + WORK_SIZE if y + 1 < WORK_SIZE else -1,
                ):
                    if ni >= 0 and not is_water[ni] and not comp[ni]:
                        comp[ni] = 1
                        cq.append(ni)
            if len(cur) > len(best_pixels):
                best_pixels = cur

    otter_mask = bytearray(n)
    for u in best_pixels:
        otter_mask[u] = 1

    # Compute distance inward from the otter boundary (0..4) for soft waterline alpha feathering
    dist_in = bytearray([255] * n)
    dq: collections.deque[int] = collections.deque()
    for i in range(n):
        if not otter_mask[i]:
            dist_in[i] = 0
            dq.append(i)
    while dq:
        u = dq.popleft()
        d = dist_in[u]
        if d >= 4:
            continue
        y, x = divmod(u, WORK_SIZE)
        for ni in (
            u - 1 if x > 0 else -1,
            u + 1 if x + 1 < WORK_SIZE else -1,
            u - WORK_SIZE if y > 0 else -1,
            u + WORK_SIZE if y + 1 < WORK_SIZE else -1,
        ):
            if ni >= 0 and dist_in[ni] > d + 1:
                dist_in[ni] = d + 1
                dq.append(ni)

    otters_rgba = bytearray(n * 4)
    for i in range(n):
        if not otter_mask[i]:
            continue
        o = i * 4
        y = i // WORK_SIZE
        # Soft feather: 2px along upper head/shoulders, 3.5px at submerged lower waterline
        feather = 3.5 if y > 250 else 1.8
        a_scale = min(1.0, dist_in[i] / feather)
        a = round(s384[o + 3] * a_scale)
        otters_rgba[o] = s384[o]
        otters_rgba[o + 1] = s384[o + 1]
        otters_rgba[o + 2] = s384[o + 2]
        otters_rgba[o + 3] = a

    # Also compute distance inward from the fixed water patch outer silhouette so
    # internal water ripples smoothly fade to 0 at the outer rim (keeping outline rock-solid fixed!).
    wdist = bytearray([255] * n)
    wq: collections.deque[int] = collections.deque()
    for i in range(n):
        if w384[i * 4 + 3] < 200:
            wdist[i] = 0
            wq.append(i)
    while wq:
        u = wq.popleft()
        d = wdist[u]
        if d >= 22:
            continue
        y, x = divmod(u, WORK_SIZE)
        for ni in (
            u - 1 if x > 0 else -1,
            u + 1 if x + 1 < WORK_SIZE else -1,
            u - WORK_SIZE if y > 0 else -1,
            u + WORK_SIZE if y + 1 < WORK_SIZE else -1,
        ):
            if ni >= 0 and wdist[ni] > d + 1:
                wdist[ni] = d + 1
                wq.append(ni)

    water_inner = [smoothstep(2.0, 20.0, float(d)) for d in wdist]
    return premultiply(otters_rgba), water_inner


def build_sleep_drift() -> dict:
    """Build 24-frame seamless loop: FIXED organic water patch silhouette, while the two
    hand-holding sleeping sea otters gently sway/bob inside the water and stir radiating ripples.
    """
    s384 = load_rgba(ROOT / "source-sleep.png", f"scale={WORK_SIZE}:{WORK_SIZE}:flags=lanczos")
    w384 = load_rgba(ROOT / "source-sleep-water.png", f"scale={WORK_SIZE}:{WORK_SIZE}:flags=lanczos")
    water_pm = premultiply(w384)
    otters_pm, water_inner = extract_sleeping_otters_layer(s384, w384)

    # Subtle sunlit sparkle glints on the fixed water surface
    sparkles = [
        (68.0, 146.0, 0.00, 3.0),
        (56.0, 212.0, 0.28, 2.8),
        (82.0, 298.0, 0.56, 3.2),
        (316.0, 154.0, 0.42, 3.0),
        (328.0, 234.0, 0.72, 3.0),
        (294.0, 304.0, 0.16, 3.0),
        (192.0, 336.0, 0.86, 3.4),
        (140.0, 78.0, 0.62, 2.8),
        (248.0, 82.0, 0.20, 2.8),
    ]

    # Otters' buoyancy center in 384x384 space (centered between their clasped paws/chests)
    cx0, cy0 = 194.0, 206.0
    frames_256: list[bytearray] = []

    for f in range(SLEEP_FRAMES):
        t = f / SLEEP_FRAMES
        phase = math.tau * t

        # ONLY the two hand-holding otters sway back & forth inside the fixed water patch!
        drift_x = 11.5 * math.sin(phase)                # ±7.7px at 256px inside fixed water
        bob_y = 2.6 * math.sin(2.0 * phase + 0.55)      # ±1.7px gentle ocean bob
        rot = math.radians(1.6 * math.cos(phase))       # ±1.6° soft buoyant rocking
        breath = 0.016 * (0.5 - 0.5 * math.cos(phase))  # gentle rhythmic chest breathing
        vel_x = math.cos(phase)                         # horizontal sway velocity direction

        cos_r = math.cos(-rot)
        sin_r = math.sin(-rot)
        ocx = cx0 + drift_x
        ocy = cy0 + bob_y

        work_pm = bytearray(WORK_SIZE * WORK_SIZE * 4)

        for y in range(WORK_SIZE):
            row_off = y * WORK_SIZE
            for x in range(WORK_SIZE):
                oi = (row_off + x) * 4
                base_a = water_pm[oi + 3]

                # 1. Fixed water base with concentric ripples radiating outward from swaying otters
                r_pm = g_pm = b_pm = a_pm = 0.0
                if base_a > 0:
                    wi = water_inner[row_off + x]
                    if wi > 0.005:
                        # Elliptical distance from the swaying otters' body center
                        dx_o = x - ocx
                        dy_o = y - (ocy + 18.0)
                        dist_e = math.hypot(dx_o / 1.15, dy_o / 0.92)
                        inv_d = 1.0 / max(1.0, math.hypot(dx_o, dy_o))
                        nx, ny = dx_o * inv_d, dy_o * inv_d

                        # Outward-propagating concentric ripple wave driven by the otters' sway
                        wave_env = wi * math.exp(-max(0.0, dist_e - 88.0) / 85.0)
                        rip_phase = dist_e * 0.24 - phase * 2.0
                        # Stronger push-wave on the side the otters are currently drifting toward
                        dir_boost = 1.0 + 0.45 * nx * vel_x
                        disp = wave_env * 2.8 * dir_boost * math.sin(rip_phase)
                        # Gentle ambient horizontal water swell inside the fixed patch
                        amb_x = wi * 1.1 * math.sin(phase + y * 0.085)
                        amb_y = wi * 0.7 * math.cos(phase + x * 0.075)

                        wc = bilinear(water_pm, WORK_SIZE, WORK_SIZE, x - nx * disp + amb_x, y - ny * disp + amb_y)
                        r_pm, g_pm, b_pm, a_pm = wc[0], wc[1], wc[2], float(base_a)

                        # Keep exact fixed outer water alpha silhouette
                        if wc[3] > 1.0:
                            scale_a = a_pm / wc[3]
                            r_pm = min(a_pm, r_pm * scale_a)
                            g_pm = min(a_pm, g_pm * scale_a)
                            b_pm = min(a_pm, b_pm * scale_a)

                        # Soft sunlit highlight on outward-traveling ripple crests
                        crest = max(0.0, math.cos(rip_phase)) ** 2 * wave_env * dir_boost
                        if crest > 0.05 and dist_e > 76.0:
                            shimmer = min(0.32, crest * 0.24) * a_pm
                            r_pm = min(a_pm, r_pm + shimmer * 0.85)
                            g_pm = min(a_pm, g_pm + shimmer * 0.95)
                            b_pm = min(a_pm, b_pm + shimmer)

                        # Soft underwater shadow / contact darkening beneath the swaying otters
                        sx_e = dx_o / 122.0
                        sy_e = (y - (ocy + 34.0)) / 92.0
                        sd = math.hypot(sx_e, sy_e)
                        if sd < 1.25:
                            shad = 0.28 * (1.0 - smoothstep(0.75, 1.22, sd)) * wi
                            dark = 1.0 - shad
                            r_pm *= dark
                            g_pm *= dark
                            b_pm *= dark

                        # Subtle sunlit water sparkle glints
                        for gx, gy, gph, gr in sparkles:
                            d = math.hypot(x - gx, y - gy)
                            if d < gr * 2.1:
                                pulse = max(0.0, math.sin(phase + gph * math.tau)) ** 3
                                if pulse > 0.02:
                                    gl = min(0.45, pulse * math.exp(-(d * d) / (gr * gr)) * 0.36) * a_pm * wi
                                    r_pm = min(a_pm, r_pm + gl * 0.92)
                                    g_pm = min(a_pm, g_pm + gl * 0.98)
                                    b_pm = min(a_pm, b_pm + gl)
                    else:
                        r_pm = float(water_pm[oi])
                        g_pm = float(water_pm[oi + 1])
                        b_pm = float(water_pm[oi + 2])
                        a_pm = float(base_a)

                # 2. Sample swaying hand-holding otters layer and composite over the fixed rippling water
                dx_p = x - ocx
                dy_p = y - ocy
                rx = dx_p * cos_r - dy_p * sin_r + cx0
                ry = dx_p * sin_r + dy_p * cos_r + cy0
                if 0.0 <= rx < WORK_SIZE - 1.0 and 0.0 <= ry < WORK_SIZE - 1.0:
                    # Subtle rhythmic chest breathing
                    bx = (rx - 194.0) / 112.0
                    by = (ry - 230.0) / 68.0
                    b_env = math.exp(-(bx * bx + by * by))
                    ry_b = ry - (ry - 230.0) * breath * b_env

                    oc = bilinear(otters_pm, WORK_SIZE, WORK_SIZE, rx, ry_b)
                    if oc[3] > 0.5:
                        oa = oc[3] / 255.0
                        keep = 1.0 - oa
                        r_pm = oc[0] + r_pm * keep
                        g_pm = oc[1] + g_pm * keep
                        b_pm = oc[2] + b_pm * keep
                        a_pm = oc[3] + a_pm * keep

                work_pm[oi] = min(255, max(0, round(r_pm)))
                work_pm[oi + 1] = min(255, max(0, round(g_pm)))
                work_pm[oi + 2] = min(255, max(0, round(b_pm)))
                work_pm[oi + 3] = min(255, max(0, round(a_pm)))

        frames_256.append(downscale_pm_to_256(work_pm))

    raw_all = b"".join(frames_256)
    run_ffmpeg(
        [
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", f"{OUT_SIZE}x{OUT_SIZE}", "-r", str(SLEEP_FPS), "-i", "-",
            "-vf", f"tile={SLEEP_FRAMES}x1", "-frames:v", "1",
            str(ROOT / "sleep-atlas.png"),
        ],
        raw_all,
    )
    run_ffmpeg(
        [
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", f"{OUT_SIZE}x{OUT_SIZE}", "-r", str(SLEEP_FPS), "-i", "-",
            "-filter_complex",
            "split[a][b];[a]palettegen=reserve_transparent=1:stats_mode=diff[p];"
            "[b][p]paletteuse=alpha_threshold=128:dither=bayer:bayer_scale=3",
            "-loop", "0", str(ROOT / "sleep-preview.gif"),
        ],
        raw_all,
    )
    print(f"Built sleep-atlas.png ({SLEEP_FRAMES} frames @ {SLEEP_FPS} FPS = {SLEEP_FRAMES/SLEEP_FPS:.1f}s fixed-water ripple loop).")
    return {
        "frames": SLEEP_FRAMES,
        "fps": SLEEP_FPS,
        "cycle_ms": round(SLEEP_FRAMES / SLEEP_FPS * 1000),
        "fixed_water_outline": True,
    }


def main() -> None:
    shell_meta = build_shell_smash()
    sleep_meta = build_sleep_drift()
    rig = {
        "shell_smash": shell_meta,
        "sleep_drift": sleep_meta,
    }
    (ROOT / "rig.json").write_text(json.dumps(rig, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
