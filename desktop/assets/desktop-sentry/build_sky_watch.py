"""Rebuild the 25-frame sky-watching sentry-atlas.png using only Python stdlib + ffmpeg.

Frame map (25 columns x 1 row, 256x256 RGBA, lower body & tail fixed to key-00.png):
  0       : Front portrait (used only by sentry_portrait, never played in Sentry loop)
  1..=3   : Front -> UpCenter transition (unused in Sentry loop)
  4       : UpCenter (looking straight UP at the sky, central hub)
  5..=7   : UpCenter -> UpRight transition (3 in-betweens)
  8       : UpRight (scanning upper-right sky)
  9..=10  : UpCenter -> TiltRight transition (2 in-betweens)
  11      : TiltRight (spirited curious head-cock)
  12..=14 : UpCenter -> UpLeft transition (3 in-betweens, upper-region mirrored)
  15      : UpLeft (scanning upper-left sky)
  16..=17 : UpCenter -> TiltLeft transition (2 in-betweens, upper-region mirrored)
  18      : TiltLeft (spirited curious head-cock left)
  19..=20 : UpRight -> SideRight transition (2 in-betweens, brief horizon glance)
  21      : SideRight (horizon glance right)
  22..=23 : UpLeft -> SideLeft transition (2 in-betweens, upper-region mirrored)
  24      : SideLeft (horizon glance left)
"""

from __future__ import annotations

import math
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SIZE = 384
OUT_SIZE = 256
NECK_SEAM_Y = 190
NECK_RAMP = 45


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


def save_rgba(path: Path, w: int, h: int, buf: bytes | bytearray, vf: str | None = None) -> None:
    args = ["-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{w}x{h}", "-i", "-"]
    if vf:
        args += ["-vf", vf]
    args += ["-frames:v", "1", str(path)]
    run_ffmpeg(args, bytes(buf))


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


def clean_stray_fringe(buf: bytearray) -> bytearray:
    """Remove isolated faint bright whisker/fringe specks in the upper silhouette."""
    out = bytearray(buf)
    for y in range(1, NECK_SEAM_Y - 1):
        for x in range(1, SIZE - 1):
            i = (y * SIZE + x) * 4
            a = buf[i + 3]
            if a == 0:
                continue
            # Count solid opaque neighbors in 3x3
            solid = 0
            for ny in (y - 1, y, y + 1):
                for nx in (x - 1, x, x + 1):
                    if buf[(ny * SIZE + nx) * 4 + 3] >= 230:
                        solid += 1
            if solid <= 1 and a < 210:
                out[i : i + 4] = b"\x00\x00\x00\x00"
    return out


def shift_and_lock_lower(img: bytearray, ref: bytearray, dx: int, dy: int) -> bytearray:
    """Shift upper region by (dx, dy) and blend cleanly onto ref below NECK_SEAM_Y."""
    out = bytearray(ref)
    for y in range(NECK_SEAM_Y):
        sy = y - dy
        w_top = max(0.0, min(1.0, (NECK_SEAM_Y - y) / NECK_RAMP))
        for x in range(SIZE):
            sx = x - dx
            ri = (y * SIZE + x) * 4
            if 0 <= sx < SIZE and 0 <= sy < SIZE:
                si = (sy * SIZE + sx) * 4
                sr, sg, sb, sa = img[si], img[si + 1], img[si + 2], img[si + 3]
            else:
                sr = sg = sb = sa = 0
            rr, rg, rb, ra = ref[ri], ref[ri + 1], ref[ri + 2], ref[ri + 3]
            pa = sa * w_top + ra * (1.0 - w_top)
            if pa < 0.5:
                out[ri : ri + 4] = b"\x00\x00\x00\x00"
            else:
                out[ri] = min(255, max(0, round((sr * sa * w_top + rr * ra * (1.0 - w_top)) / pa)))
                out[ri + 1] = min(255, max(0, round((sg * sa * w_top + rg * ra * (1.0 - w_top)) / pa)))
                out[ri + 2] = min(255, max(0, round((sb * sa * w_top + rb * ra * (1.0 - w_top)) / pa)))
                out[ri + 3] = min(255, max(0, round(pa)))
    return clean_stray_fringe(out)


def mirror_upper(base: bytearray, pose: bytearray) -> bytearray:
    """Mirror only the head/upper neck onto the fixed lower body & tail of base."""
    out = bytearray(base)
    for y in range(NECK_SEAM_Y):
        w = max(0.0, min(1.0, (NECK_SEAM_Y - y) / NECK_RAMP))
        for x in range(SIZE):
            di = (y * SIZE + x) * 4
            si = (y * SIZE + (SIZE - 1 - x)) * 4
            sr, sg, sb, sa = pose[si], pose[si + 1], pose[si + 2], pose[si + 3]
            br, bg, bb, ba = base[di], base[di + 1], base[di + 2], base[di + 3]
            pa = sa * w + ba * (1.0 - w)
            if pa < 0.5:
                out[di : di + 4] = b"\x00\x00\x00\x00"
            else:
                out[di] = min(255, max(0, round((sr * sa * w + br * ba * (1.0 - w)) / pa)))
                out[di + 1] = min(255, max(0, round((sg * sa * w + bg * ba * (1.0 - w)) / pa)))
                out[di + 2] = min(255, max(0, round((sb * sa * w + bb * ba * (1.0 - w)) / pa)))
                out[di + 3] = min(255, max(0, round(pa)))
    return out


def make_mesh_points(p: dict[str, tuple[float, float]]) -> list[tuple[float, float]]:
    """Minimal, non-overlapping anatomical control points for fold-free warping."""
    return [
        # Outer boundary & fixed neck base (0..6)
        (0.0, 0.0),
        (190.0, 0.0),
        (383.0, 0.0),
        (383.0, float(NECK_SEAM_Y)),
        (232.0, float(NECK_SEAM_Y)),
        (150.0, float(NECK_SEAM_Y)),
        (0.0, float(NECK_SEAM_Y)),
        # Side mid-frame anchors (7..8)
        (0.0, 95.0),
        (383.0, 95.0),
        # Neck collar (9..10)
        (152.0, 148.0),
        (230.0, 148.0),
        # Head silhouette + facial anchors (11..18)
        p["crown"],
        p["ear_l"],
        p["ear_r"],
        p["cheek_l"],
        p["cheek_r"],
        p["left"],
        p["right"],
        p["nose"],
        p["jaw"],
    ]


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


def bilinear(img: bytearray, x: float, y: float) -> tuple[float, float, float, float]:
    x = max(0.0, min(SIZE - 1.001, x))
    y = max(0.0, min(SIZE - 1.001, y))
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
    i00 = (yy * SIZE + xx) * 4
    i10 = (yy * SIZE + x1) * 4
    i01 = (y1 * SIZE + xx) * 4
    i11 = (y1 * SIZE + x1) * 4
    return (
        img[i00] * w00 + img[i10] * w10 + img[i01] * w01 + img[i11] * w11,
        img[i00 + 1] * w00 + img[i10 + 1] * w10 + img[i01 + 1] * w01 + img[i11 + 1] * w11,
        img[i00 + 2] * w00 + img[i10 + 2] * w10 + img[i01 + 2] * w01 + img[i11 + 2] * w11,
        img[i00 + 3] * w00 + img[i10 + 3] * w10 + img[i01 + 3] * w01 + img[i11 + 3] * w11,
    )


def morph_frame(
    label: str,
    img_a_pm: bytearray,
    pts_a: list[tuple[float, float]],
    img_b_pm: bytearray,
    pts_b: list[tuple[float, float]],
    u: float,
) -> bytearray:
    """Fold-verified piecewise-affine landmark warp with premultiplied alpha interpolation."""
    mid_ref = [((pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5) for pa, pb in zip(pts_a, pts_b)]
    tris = triangulate(mid_ref)
    for i0, i1, i2 in tris:
        sa = signed_area2(pts_a[i0], pts_a[i1], pts_a[i2])
        sb = signed_area2(pts_b[i0], pts_b[i1], pts_b[i2])
        if sa * sb <= 0:
            raise ValueError(f"Folded triangle ({i0},{i1},{i2}) in {label}: areaA={sa:.1f}, areaB={sb:.1f}")

    mid = [(pa[0] * (1.0 - u) + pb[0] * u, pa[1] * (1.0 - u) + pb[1] * u) for pa, pb in zip(pts_a, pts_b)]
    out = bytearray(img_a_pm)
    inv_u = 1.0 - u

    for i0, i1, i2 in tris:
        p, q, r = mid[i0], mid[i1], mid[i2]
        d = (q[1] - r[1]) * (p[0] - r[0]) + (r[0] - q[0]) * (p[1] - r[1])
        if abs(d) < 1e-7:
            continue
        inv_d = 1.0 / d
        minx = max(0, math.floor(min(p[0], q[0], r[0])))
        maxx = min(SIZE - 1, math.ceil(max(p[0], q[0], r[0])))
        miny = max(0, math.floor(min(p[1], q[1], r[1])))
        maxy = min(NECK_SEAM_Y - 1, math.ceil(max(p[1], q[1], r[1])))
        pa0, pa1, pa2 = pts_a[i0], pts_a[i1], pts_a[i2]
        pb0, pb1, pb2 = pts_b[i0], pts_b[i1], pts_b[i2]
        qr_y = q[1] - r[1]
        rq_x = r[0] - q[0]
        rp_y = r[1] - p[1]
        pr_x = p[0] - r[0]
        rx, ry = r[0], r[1]

        for y in range(miny, maxy + 1):
            dy = y - ry
            row_off = y * SIZE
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
                ca = bilinear(img_a_pm, ax, ay)
                cb = bilinear(img_b_pm, bx, by)
                oi = (row_off + x) * 4
                out[oi] = min(255, max(0, round(ca[0] * inv_u + cb[0] * u)))
                out[oi + 1] = min(255, max(0, round(ca[1] * inv_u + cb[1] * u)))
                out[oi + 2] = min(255, max(0, round(ca[2] * inv_u + cb[2] * u)))
                out[oi + 3] = min(255, max(0, round(ca[3] * inv_u + cb[3] * u)))

    return unpremultiply(out)


def smoothstep(t: float) -> float:
    return t * t * (3.0 - 2.0 * t)


def build() -> None:
    keys_dir = ROOT / "keys"
    frames_dir = ROOT / "frames"
    keys_dir.mkdir(exist_ok=True)
    frames_dir.mkdir(exist_ok=True)

    # 1. Load baseline Front (key-00) and SideRight (key-05) from existing keys.
    front = load_rgba(keys_dir / "key-00.png")
    side_right = load_rgba(keys_dir / "key-05.png")

    # 2. Crop the 3 new sky-watch quadrants from transparent source-sky-watch.png (2x2).
    source_sky = ROOT / "source-sky-watch.png"
    quad_specs = {
        "up_center": (1, 0, -1, -7),
        "up_right": (0, 1, -2, -4),
        "tilt_right": (1, 1, -2, -2),
    }
    aligned: dict[str, bytearray] = {"front": front, "side_right": side_right}
    for name, (col, row, dx, dy) in quad_specs.items():
        raw = load_rgba(
            source_sky,
            f"crop=iw/2:ih/2:iw/2*{col}:ih/2*{row},scale={SIZE}:{SIZE}:flags=lanczos",
        )
        locked = shift_and_lock_lower(raw, front, dx, dy)
        save_rgba(keys_dir / f"sky-{name}.png", SIZE, SIZE, locked)
        aligned[name] = locked

    # 3. Fold-free anatomical landmarks in 384x384 aligned space.
    lm = {
        "front": make_mesh_points({
            "crown": (190, 20), "ear_l": (128, 66), "ear_r": (252, 66),
            "cheek_l": (136, 98), "cheek_r": (244, 98),
            "left": (166, 59), "right": (216, 59), "nose": (190, 80), "jaw": (190, 114),
        }),
        "up_center": make_mesh_points({
            "crown": (190, 31), "ear_l": (134, 80), "ear_r": (246, 80),
            "cheek_l": (140, 102), "cheek_r": (240, 102),
            "left": (168, 52), "right": (213, 52), "nose": (190, 56), "jaw": (190, 102),
        }),
        "up_right": make_mesh_points({
            "crown": (194, 24), "ear_l": (136, 74), "ear_r": (236, 40),
            "cheek_l": (150, 104), "cheek_r": (252, 82),
            "left": (187, 53), "right": (228, 46), "nose": (224, 62), "jaw": (214, 104),
        }),
        "tilt_right": make_mesh_points({
            "crown": (178, 25), "ear_l": (136, 88), "ear_r": (238, 46),
            "cheek_l": (154, 114), "cheek_r": (246, 86),
            "left": (170, 76), "right": (208, 57), "nose": (197, 82), "jaw": (206, 112),
        }),
        "side_right": make_mesh_points({
            "crown": (196, 18), "ear_l": (144, 66), "ear_r": (248, 40),
            "cheek_l": (154, 106), "cheek_r": (262, 86),
            "left": (207, 55), "right": (240, 52), "nose": (248, 70), "jaw": (216, 116),
        }),
    }

    pm = {k: premultiply(v) for k, v in aligned.items()}

    def transition(a: str, b: str, steps: int) -> list[bytearray]:
        return [
            morph_frame(f"{a}->{b}", pm[a], lm[a], pm[b], lm[b], smoothstep(s / (steps + 1)))
            for s in range(1, steps + 1)
        ]

    front_to_up = transition("front", "up_center", 3)          # frames 1, 2, 3
    up_to_upright = transition("up_center", "up_right", 3)     # frames 5, 6, 7
    up_to_tilt = transition("up_center", "tilt_right", 2)      # frames 9, 10
    upright_to_side = transition("up_right", "side_right", 2)  # frames 19, 20

    frames_384: list[bytearray] = [
        front,                                                   # 0: Front (portrait only)
        *front_to_up,                                            # 1..=3: Front -> UpCenter
        aligned["up_center"],                                    # 4: UpCenter
        *up_to_upright,                                          # 5..=7: UpCenter -> UpRight
        aligned["up_right"],                                     # 8: UpRight
        *up_to_tilt,                                             # 9..=10: UpCenter -> TiltRight
        aligned["tilt_right"],                                   # 11: TiltRight
        *[mirror_upper(front, f) for f in up_to_upright],        # 12..=14: UpCenter -> UpLeft
        mirror_upper(front, aligned["up_right"]),                # 15: UpLeft
        *[mirror_upper(front, f) for f in up_to_tilt],           # 16..=17: UpCenter -> TiltLeft
        mirror_upper(front, aligned["tilt_right"]),              # 18: TiltLeft
        *upright_to_side,                                        # 19..=20: UpRight -> SideRight
        aligned["side_right"],                                   # 21: SideRight
        *[mirror_upper(front, f) for f in upright_to_side],      # 22..=23: UpLeft -> SideLeft
        mirror_upper(front, aligned["side_right"]),              # 24: SideLeft
    ]
    assert len(frames_384) == 25

    for idx, buf in enumerate(frames_384):
        out_path = frames_dir / f"frame-{idx:03d}.png"
        save_rgba(out_path, SIZE, SIZE, buf, f"scale={OUT_SIZE}:{OUT_SIZE}:flags=lanczos")

    run_ffmpeg([
        "-y", "-framerate", "30",
        "-i", str(frames_dir / "frame-%03d.png"),
        "-frames:v", "25",
        "-vf", "tile=25x1",
        "-frames:v", "1",
        str(ROOT / "sentry-atlas.png"),
    ])
    print("Built 25-frame sky-watching sentry-atlas.png (6400x256 RGBA).")


if __name__ == "__main__":
    build()
