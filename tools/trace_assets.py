#!/usr/bin/env python3
"""Reproduce assets/vector/*.svg from the raster images in data/.

Run from the repository root (requires: python3 with Pillow, potrace >= 1.16):

    python3 tools/trace_assets.py

Pipeline (decisions recorded 2026-12-22):
- data/pieces.png (1536x512, 2 rows x 6 cols of 256x256): each piece is traced as TWO
  potrace paths: the full alpha silhouette (body) plus the dark-pixel mask (outline and
  internal details). White pieces: body #F0F0E0 + details #202020; black pieces:
  body #403030 + details #101010.
- data/highlights.png (1024x256, 4 cells): single mask per cell at alpha > 16, filled with
  the cell's median color at its mean alpha (soft glows become translucent flat shapes).
- data/icons.png / data/result.png / data/promotion.png: per-cell color-cluster tracing —
  each significant color cluster (>=3% of pixels, clusters within L1<60 merged) becomes one
  potrace path with that cluster's fill; badge circle, glyph and accents compose in z-order.
- data/board.jpg: NOT traced. Its average square colors are sampled
  (light (195,187,169), dark (130,126,99)) and the board is drawn as flat vector squares.
"""

import os
import re
import statistics
import subprocess

from PIL import Image

OUT = "assets/vector"
os.makedirs(OUT, exist_ok=True)


def l1(a, b):
    return abs(a[0] - b[0]) + abs(a[1] - b[1]) + abs(a[2] - b[2])


def write_pbm(path, mask, w, h):
    with open(path, "wb") as f:
        f.write(f"P4\n{w} {h}\n".encode())
        for y in range(h):
            row = bytearray()
            for xb in range((w + 7) // 8):
                byte = 0
                for i in range(8):
                    x = xb * 8 + i
                    if x < w and mask[y * w + x]:
                        byte |= 1 << (7 - i)
                row.append(byte)
            f.write(bytes(row))


POTRACE = ["potrace", "-s", "-t", "10", "--flat"]


def trace_mask(mask, w, h):
    write_pbm(f"{OUT}/tmp.pbm", mask, w, h)
    subprocess.run(POTRACE + ["-o", f"{OUT}/tmp.svg", f"{OUT}/tmp.pbm"], check=True, capture_output=True)
    text = open(f"{OUT}/tmp.svg").read()
    m = re.search(r'd="([^"]+)"', text)
    return m.group(1) if m else None


def save_svg(name, w, h, paths):
    body = "\n".join(f'  <path d="{d}" fill="{fill}" fill-opacity="{op:.3f}"/>' for d, fill, op in paths)
    # potrace emits path data in a 10x-scaled, y-flipped coordinate space and wraps it
    # in exactly this transform; keep it so the paths land inside the viewBox.
    wrap = f'<g transform="translate(0.000000,{h}.000000) scale(0.100000,-0.100000)">'
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">\n'
        f"{wrap}\n{body}\n</g>\n</svg>\n"
    )
    with open(f"{OUT}/{name}", "w") as f:
        f.write(svg)
    return len(svg)


def px(cell):
    return list(cell.getdata())


# ---- A. pieces.png: two-tone compose ----
pieces = Image.open("data/pieces.png").convert("RGBA")
BASE = {0: (240, 240, 224), 1: (64, 48, 48)}
BASEHEX = {0: "#F0F0E0", 1: "#403030"}
DETAIL = {0: "#202020", 1: "#101010"}
names = ["k", "q", "r", "b", "n", "p"]
for r in (0, 1):
    for c in range(6):
        cell = pieces.crop((c * 256, r * 256, (c + 1) * 256, (r + 1) * 256))
        P = px(cell)
        body = [1 if A > 64 else 0 for (_, _, _, A) in P]
        det = [1 if (A > 64 and l1((R, G, B), BASE[r]) > 60) else 0 for (R, G, B, A) in P]
        d1, d2 = trace_mask(body, 256, 256), trace_mask(det, 256, 256)
        n = f"piece_{'w' if r == 0 else 'b'}{names[c]}.svg"
        save_svg(n, 256, 256, [(d1, BASEHEX[r], 1.0), (d2, DETAIL[r], 1.0)])

# ---- B. highlights.png: sampled color + alpha ----
hl = Image.open("data/highlights.png").convert("RGBA")
hlnames = ["highlight_dot", "highlight_capture", "highlight_check", "highlight_lastmove"]
for c in range(4):
    cell = hl.crop((c * 256, 0, (c + 1) * 256, 256))
    P = px(cell)
    m = [1 if A > 16 else 0 for (_, _, _, A) in P]
    on = [(R, G, B) for (R, G, B, A) in P if A > 16]
    col = tuple(int(statistics.median(ch)) for ch in zip(*on))
    op = statistics.mean([A for (_, _, _, A) in P if A > 16]) / 255
    d = trace_mask(m, 256, 256)
    save_svg(f"{hlnames[c]}.svg", 256, 256, [(d, f"#{col[0]:02X}{col[1]:02X}{col[2]:02X}", op)])

# ---- C/D. icons.png + result.png + promotion.png: cluster compose ----
def clusters(P, min_frac=0.03):
    h = {}
    for (R, G, B, A) in P:
        if A > 16:
            k = (R // 16 * 16, G // 16 * 16, B // 16 * 16)
            h[k] = h.get(k, 0) + 1
    total = sum(h.values())
    merged = []
    for k, v in sorted(h.items(), key=lambda x: -x[1]):
        if v / total < min_frac:
            continue
        for m in merged:
            if l1(k, m["color"]) < 60:
                m["count"] += v
                break
        else:
            merged.append({"color": k, "count": v})
    return [(m["color"], m["count"] / total) for m in sorted(merged, key=lambda x: -x["count"])]


def trace_cell_compose(cell, name):
    P = px(cell)
    w, h = cell.size
    paths = []
    for color, _frac in clusters(P):
        m = [1 if (A > 16 and l1((R, G, B), color) < 48) else 0 for (R, G, B, A) in P]
        if sum(m) < 40:
            continue
        d = trace_mask(m, w, h)
        if d:
            paths.append((d, f"#{color[0]:02X}{color[1]:02X}{color[2]:02X}", 1.0))
    save_svg(name, w, h, paths)


ic = Image.open("data/icons.png").convert("RGBA")
for c, nm in enumerate(["icon_flip", "icon_takeback", "icon_resign", "icon_draw"]):
    trace_cell_compose(ic.crop((c * 256, 0, (c + 1) * 256, 256)), f"{nm}.svg")

res = Image.open("data/result.png").convert("RGBA")
W, H = res.size
for i, nm in enumerate(["result_mate", "result_stalemate", "result_timeout"]):
    x0, x1 = round(i * W / 3), round((i + 1) * W / 3)
    trace_cell_compose(res.crop((x0, 0, x1, H)), f"{nm}.svg")

prom = Image.open("data/promotion.png").convert("RGBA")
for r in (0, 1):
    for c in range(4):
        trace_cell_compose(prom.crop((c * 256, r * 256, (c + 1) * 256, (r + 1) * 256)), f"promo_r{r}c{c}.svg")

# ---- E. board.jpg: sample flat square colors (no SVG) ----
b = Image.open("data/board.jpg").convert("RGB")
lights, darks = [], []
for r in range(8):
    for c in range(8):
        x0, y0 = c * 128, r * 128
        pts = [b.getpixel((x0 + dx, y0 + dy)) for dy in range(16, 112, 16) for dx in range(16, 112, 16)]
        mean = tuple(sum(p[i] for p in pts) / len(pts) for i in range(3))
        (lights if (r + c) % 2 == 0 else darks).append(mean)
L = tuple(round(sum(p[i] for p in lights) / len(lights)) for i in range(3))
D = tuple(round(sum(p[i] for p in darks) / len(darks)) for i in range(3))
print(f"BOARD_LIGHT={L} BOARD_DARK={D}")

os.remove(f"{OUT}/tmp.pbm")
os.remove(f"{OUT}/tmp.svg")
print(f"done: {len(os.listdir(OUT))} files in {OUT}/")
