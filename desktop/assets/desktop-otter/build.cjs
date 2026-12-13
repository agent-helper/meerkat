// Photographic 2D rig: one fixed body plate, skinned forelimbs and a rigid scallop
// hammered onto the chest stone three times per loop, with shutter motion blur,
// a small head nod and wet spray on every contact.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
process.chdir(__dirname);
const SIZE = 512, K = SIZE / 256, OUTPUT = 256, FPS = 30, SHUTTER = 6;
// Every strike starts at contact. The uneven heavy/light/medium rhythm keeps the
// 3.75 Hz loop frantic without looking mechanical; amp scales lift, nod and spray.
const STRIKES = [
  { frames: 9, amp: 1, tilt: -4, sway: -1.2 },
  { frames: 6, amp: 0.55, tilt: 3, sway: 1 },
  { frames: 9, amp: 0.8, tilt: -2, sway: 0.6 },
];
const COUNT = STRIKES.reduce((sum, s) => sum + s.frames, 0);
// 256px units: lift of the scallop at amp 1, how far contact presses it into the
// stone, wrist rotation at full lift and the head nod on a full-strength hit.
const LIFT = 12, PRESS = 6, ARM_DEG = 16, NOD = 1.5;
const SHELL_CENTER = [126, 112], SHELL_TIP = 129;
// Moving pixels (paws, scallop, spray, nod) must stay inside this 256px box.
const ACTION = { x0: 44, x1: 207, y1: 161 };
function run(args, input) {
  const result = spawnSync('ffmpeg', ['-v', 'error', '-y', ...args], {
    input, maxBuffer: 64 * 1024 * 1024,
  });
  if (result.status !== 0) throw new Error(result.stderr.toString());
  return result.stdout;
}
function decode(path) {
  const bytes = run(['-i', path, '-vf', `scale=${SIZE}:${SIZE}:flags=lanczos`,
    '-frames:v', '1', '-f', 'rawvideo', '-pix_fmt', 'rgba', '-']);
  const out = new Float32Array(bytes.length);
  for (let i = 0; i < bytes.length; i += 4) {
    const a = bytes[i + 3] / 255;
    for (let c = 0; c < 3; c++) out[i + c] = bytes[i + c] / 255 * a;
    out[i + 3] = a;
  }
  return out;
}
const original = decode('source-front.png'), clean = decode('source-clean-plate.png');
const left = [[56,137],[59,127],[65,116],[77,110],[92,107],[106,109],
  [111,114],[111,124],[104,130],[99,133],[87,138],[74,142],[60,143]];
const right = [[141,116],[146,111],[157,110],[173,112],[185,122],
  [193,136],[195,143],[180,144],[165,141],[153,137],[143,130],[139,123]];
const shell = [[126.5,94.5],[136.5,96],[142.5,101],[145,106],[143,111],
  [137,119],[131,126],[126.5,129],[122,128],[114.5,119],[110,112],
  [106.5,104],[107.5,100],[113,96]];
const chest = [[51,130],[59,115],[73,106],[98,104],[105,91],[148,91],
  [155,105],[180,106],[194,122],[200,148],[177,152],[70,150],[51,143]];
function mask(polygon, x, y, feather = 0.65) {
  let inside = false, distance = Infinity;
  for (let i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
    const [ax, ay] = polygon[j], [bx, by] = polygon[i], dx = bx - ax, dy = by - ay;
    if ((ay > y) !== (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax) inside = !inside;
    const t = Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)));
    distance = Math.min(distance, Math.hypot(x - ax - t * dx, y - ay - t * dy));
  }
  return inside ? Math.min(1, distance / feather) : 0;
}
// All layers are premultiplied floats in 0..1, so blur and resampling never fringe.
function cut(polygon, exclude) {
  const out = new Float32Array(SIZE * SIZE * 4);
  for (let y = 0; y < SIZE; y++) for (let x = 0; x < SIZE; x++) {
    const px = (x + 0.5) / K, py = (y + 0.5) / K, i = (y * SIZE + x) * 4;
    let m = mask(polygon, px, py);
    if (exclude) m *= 1 - mask(exclude, px, py, 0.3);
    for (let c = 0; c < 4; c++) out[i + c] = original[i + c] * m;
  }
  return out;
}
const LEFT = { layer: cut(left, shell), pivot: [65, 136], grip: [110, 118], side: 1 };
const RIGHT = { layer: cut(right, shell), pivot: [188, 136], grip: [141, 122], side: -1 };
const shellLayer = cut(shell);
// Only the paw/shell area is replaced with generated wet fur; head, feet, stone
// and water keep the approved original pixels in every frame.
const body = Float32Array.from(original);
for (let y = 0; y < SIZE; y++) for (let x = 0; x < SIZE; x++) {
  const px = (x + 0.5) / K, py = (y + 0.5) / K, i = (y * SIZE + x) * 4;
  const stone = Math.hypot((px - 122) / 22, (py - 138.5) / 7);
  const m = mask(chest, px, py, 2) * Math.max(0, Math.min(1, (stone - 1) * 4));
  for (let c = 0; c < 4; c++) body[i + c] = original[i + c] * (1 - m) + clean[i + c] * m;
}
// Bilinear sample at a 256px-space point.
function sample(layer, x, y, out) {
  x = x * K - 0.5; y = y * K - 0.5;
  out[0] = out[1] = out[2] = out[3] = 0;
  if (x < 0 || y < 0 || x >= SIZE - 1 || y >= SIZE - 1) return out;
  const xx = Math.floor(x), yy = Math.floor(y), fx = x - xx, fy = y - yy;
  const a = (yy * SIZE + xx) * 4, b = a + 4, c = a + SIZE * 4, d = c + 4;
  for (let ch = 0; ch < 4; ch++) out[ch] = layer[a + ch] * (1 - fx) * (1 - fy)
    + layer[b + ch] * fx * (1 - fy) + layer[c + ch] * (1 - fx) * fy + layer[d + ch] * fx * fy;
  return out;
}
function over(dst, i, src, opacity = 1) {
  const keep = 1 - src[3] * opacity;
  for (let c = 0; c < 4; c++) dst[i + c] = src[c] * opacity + dst[i + c] * keep;
}
const smooth = (a, b, x) => {
  const u = Math.max(0, Math.min(1, (x - a) / (b - a)));
  return u * u * (3 - 2 * u);
};
function strikeAt(t) {
  t = ((t % COUNT) + COUNT) % COUNT;
  for (let i = 0, start = 0; ; start += STRIKES[i++].frames)
    if (t < start + STRIKES[i].frames) return { strike: STRIKES[i], age: t - start };
}
// Scallop height above its resting grip: pressed on the stone, a quick ease-out
// lift, a one-pixel wind-up, then an accelerating slam back into contact.
function height({ strike: { frames, amp }, age }) {
  const dwell = 0.7, top = frames * 0.55, hang = frames * 0.68, peak = amp * LIFT;
  if (age < dwell) return -PRESS;
  if (age < top) return -PRESS + (peak + PRESS) * (1 - (1 - (age - dwell) / (top - dwell)) ** 3);
  if (age < hang) return peak + amp * smooth(top, hang, age);
  return peak + amp - (peak + amp + PRESS) * ((age - hang) / (frames - hang)) ** 3;
}
function pose(t) {
  const s = strikeAt(t), h = height(s), lift = Math.max(0, h) / LIFT;
  // Lifting brings the shell slightly toward the camera; contact squashes it
  // against the stone with its lower tip pinned.
  const squash = s.age < 0.7 ? s.strike.amp : s.strike.amp * Math.max(0, 1 - (s.age - 0.7) / 0.8);
  const sx = (1 + 0.05 * lift) * (1 + 0.04 * squash), sy = (1 + 0.05 * lift) * (1 - 0.07 * squash);
  const tilt = s.strike.tilt * lift * Math.PI / 180;
  return {
    h, sx, sy, cos: Math.cos(tilt), sin: Math.sin(tilt),
    shift: [s.strike.sway * lift, -h + (1 - sy) * (SHELL_TIP - SHELL_CENTER[1])],
  };
}
function shellForward([x, y], P) {
  const [cx, cy] = SHELL_CENTER, dx = (x - cx) * P.sx, dy = (y - cy) * P.sy;
  return [cx + P.shift[0] + dx * P.cos - dy * P.sin, cy + P.shift[1] + dx * P.sin + dy * P.cos];
}
function shellInverse(x, y, P) {
  const [cx, cy] = SHELL_CENTER, dx = x - cx - P.shift[0], dy = y - cy - P.shift[1];
  return [cx + (dx * P.cos + dy * P.sin) / P.sx, cy + (-dx * P.sin + dy * P.cos) / P.sy];
}
// Linear-blend skinning: the shoulder end stays welded to the body, the paw is a
// rigid wrist rotation that lands exactly on the scallop's grip point.
function armRig(arm, P) {
  const angle = -arm.side * ARM_DEG * P.h / LIFT * Math.PI / 180;
  const c = Math.cos(angle), s = Math.sin(angle), [px, py] = arm.pivot, [gx, gy] = arm.grip;
  const [tx, ty] = shellForward(arm.grip, P);
  const ox = tx - px - (gx - px) * c + (gy - py) * s, oy = ty - py - (gx - px) * s - (gy - py) * c;
  const vx = gx - px, vy = gy - py, vv = vx * vx + vy * vy;
  return (qx, qy) => {
    let x = qx, y = qy;
    for (let n = 0; n < 24; n++) {
      const w = smooth(0.2, 0.8, ((x - px) * vx + (y - py) * vy) / vv);
      const ax = px + (x - px) * c - (y - py) * s + ox, ay = py + (x - px) * s + (y - py) * c + oy;
      x = qx - w * (ax - x); y = qy - w * (ay - y);
    }
    return [x, y];
  };
}
// Deterministic spray: droplets leave the contact point, fly ballistically and fade.
let seed = 0x5eaf00d;
const random = (a, b) => {
  seed = (seed * 1664525 + 1013904223) >>> 0;
  return a + (b - a) * seed / 2 ** 32;
};
const sprays = [];
for (let i = 0, start = 0; i < STRIKES.length; start += STRIKES[i++].frames) {
  const { amp } = STRIKES[i];
  for (let n = Math.round(5 + 6 * amp); n > 0; n--) {
    const x = 125 + random(-10, 10);
    sprays.push({ start, x, y: 134 + random(-2, 1), vx: random(-3, 3) + (x - 125) * 0.3,
      vy: -random(2.5, 5) * Math.sqrt(amp), life: random(4, 6.5),
      r: random(0.9, 1.8) * (0.7 + 0.3 * amp) });
  }
}
const BOX = { x0: 96, x1: 416, y0: 140, y1: 312 };
const W = BOX.x1 - BOX.x0, H = BOX.y1 - BOX.y0;
function renderMoving(acc, t) {
  const P = pose(t), rigs = [[LEFT.layer, armRig(LEFT, P)], [RIGHT.layer, armRig(RIGHT, P)]];
  const pixel = [0, 0, 0, 0], layer = new Float32Array(W * H * 4);
  for (let y = BOX.y0; y < BOX.y1; y++) for (let x = BOX.x0; x < BOX.x1; x++) {
    const qx = (x + 0.5) / K, qy = (y + 0.5) / K, i = ((y - BOX.y0) * W + x - BOX.x0) * 4;
    for (const [source, inverse] of rigs) {
      const [px, py] = inverse(qx, qy);
      if (sample(source, px, py, pixel)[3] > 0) over(layer, i, pixel);
    }
    const [sx, sy] = shellInverse(qx, qy, P);
    if (sample(shellLayer, sx, sy, pixel)[3] > 0) over(layer, i, pixel);
  }
  for (const drop of sprays) {
    const age = ((t - drop.start) % COUNT + COUNT) % COUNT;
    if (age >= drop.life) continue;
    const cx = (drop.x + drop.vx * age) * K, cy = (drop.y + drop.vy * age + 0.45 * age * age) * K;
    const r = drop.r * K, fade = 0.9 * (1 - age / drop.life) ** 1.2;
    for (let y = Math.floor(cy - r - 1); y <= Math.ceil(cy + r + 1); y++)
      for (let x = Math.floor(cx - r - 1); x <= Math.ceil(cx + r + 1); x++) {
        const d = Math.hypot(x + 0.5 - cx, y + 0.5 - cy), a = fade * Math.max(0, Math.min(1, r - d + 0.5));
        if (a <= 0 || x < BOX.x0 || x >= BOX.x1 || y < BOX.y0 || y >= BOX.y1) continue;
        const core = 1 - 0.2 * d / r;
        over(layer, ((y - BOX.y0) * W + x - BOX.x0) * 4, [0.9 * core, 0.96 * core, core, 1], a);
      }
  }
  for (let i = 0; i < layer.length; i++) acc[i] += layer[i] / SHUTTER;
}
function nodAt(t) {
  const { strike, age } = strikeAt(t);
  return age < 3 ? NOD * strike.amp * (1 - age / 3) ** 2 : 0;
}
const frames = [];
for (let f = 0; f < COUNT; f++) {
  // The head (above the neck ramp) dips on impact; nothing below it moves.
  const frame = Float32Array.from(body), nod = nodAt(f + 0.25), pixel = [0, 0, 0, 0];
  if (nod > 0) for (let y = 0; y < 110 * K; y++) for (let x = ACTION.x0 * K; x < ACTION.x1 * K; x++) {
    const qy = (y + 0.5) / K, i = (y * SIZE + x) * 4;
    sample(body, (x + 0.5) / K, qy - nod * (1 - smooth(92, 110, qy)), pixel);
    for (let c = 0; c < 4; c++) frame[i + c] = pixel[c];
  }
  // A leading shutter keeps contact frames crisp and smears the slam before them.
  const acc = new Float32Array(W * H * 4);
  for (let s = 0; s < SHUTTER; s++) renderMoving(acc, f + 0.5 * s / SHUTTER);
  for (let y = BOX.y0; y < BOX.y1; y++) for (let x = BOX.x0; x < BOX.x1; x++)
    over(frame, (y * SIZE + x) * 4, acc.subarray(((y - BOX.y0) * W + x - BOX.x0) * 4));
  // Premultiplied 2x2 reduction to the runtime size, then straight 8-bit RGBA.
  const out = Buffer.alloc(OUTPUT * OUTPUT * 4);
  for (let y = 0; y < OUTPUT; y++) for (let x = 0; x < OUTPUT; x++) {
    const sum = [0, 0, 0, 0];
    for (const [dx, dy] of [[0, 0], [1, 0], [0, 1], [1, 1]]) {
      const i = ((2 * y + dy) * SIZE + 2 * x + dx) * 4;
      for (let c = 0; c < 4; c++) sum[c] += frame[i + c] / 4;
    }
    const o = (y * OUTPUT + x) * 4, a = sum[3];
    for (let c = 0; c < 3; c++) out[o + c] = a > 0 ? Math.round(Math.min(1, sum[c] / a) * 255) : 0;
    out[o + 3] = Math.round(a * 255);
  }
  frames.push(out);
}
// Independent invariants on the runtime pixels: belly, feet, water and both sides
// stay byte-identical; the paws, scallop and head must visibly move.
let motion = 0;
for (let f = 1; f < COUNT; f++) for (let y = 0; y < OUTPUT; y++) for (let x = 0; x < OUTPUT; x++) {
  const i = (y * OUTPUT + x) * 4;
  const changed = !frames[0].subarray(i, i + 4).equals(frames[f].subarray(i, i + 4));
  if (changed && (x < ACTION.x0 || x >= ACTION.x1 || y >= ACTION.y1)) throw Error(`Body moved at ${x},${y}`);
  if (changed) motion++;
}
if (motion === 0) throw Error('Empty animation');
run(['-f', 'rawvideo', '-pix_fmt', 'rgba', '-s', `${OUTPUT}x${OUTPUT}`, '-r', `${FPS}`, '-i', '-',
  '-vf', `tile=${COUNT}x1`, '-frames:v', '1', 'otter-atlas.png'], Buffer.concat(frames));
// Preview is assembled from the exact runtime atlas, using the same 30 FPS.
run(['-loop', '1', '-framerate', `${FPS}`, '-i', 'otter-atlas.png', '-filter_complex',
  `[0:v]trim=end_frame=${COUNT},crop=256:256:x='mod(n,${COUNT})*256':y=0,split[a][b];` +
  '[a]palettegen=reserve_transparent=1[p];[b][p]paletteuse=alpha_threshold=128[out]',
  '-map', '[out]', '-t', `${COUNT / FPS}`, '-loop', '0', 'otter-preview.gif']);
fs.writeFileSync('rig.json', JSON.stringify({ frames: COUNT, fps: FPS,
  cycle_ms: Math.round(COUNT / FPS * 1000), strikes: STRIKES, lift: LIFT, press: PRESS,
  arm_degrees: ARM_DEG, head_nod: NOD, shutter_samples: SHUTTER,
  left_pivot: LEFT.pivot, right_pivot: RIGHT.pivot, action_box: ACTION }, null, 2) + '\n');
console.log(`Built ${COUNT} poses (${STRIKES.length} strikes); fixed body verified; ${motion} moving pixels.`);
