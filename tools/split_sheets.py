#!/usr/bin/env python3
"""Slice the user-authored sheet SVGs in data/ into per-cell SVG files.

Run from the repository root:

    python3 tools/split_sheets.py [--out DIR]   (default DIR = assets/vector)

Method: pure viewBox cropping. Each output file keeps the ENTIRE source
document (defs, groups, uses) but rewrites the root <svg> tag so the viewBox
covers exactly one cell. SVG clips to the viewBox, so all other cells simply
do not render. No geometry is moved or rewritten — the cells render exactly
as authored.

Cell maps (verified against the sheets' own <use> placements and comments):
- pieces.svg    (1536x512): 6 cols x 2 rows, cell 256; cols K,Q,R,B,N,P;
                row 0 = white, row 1 = black  -> piece_{w,b}{k,q,r,b,n,p}.svg
- highlights.svg(1024x256): 4 cols, cell 256 -> highlight_{dot,capture,check,lastmove}.svg
- icons.svg     (1024x512): row 0 only      -> icon_{flip,takeback,resign,draw}.svg
- result.svg    (1024x512): row 1 only (y=256) -> result_{mate,stalemate,timeout}.svg
- promotion.svg (1024x512): 4 cols x 2 rows; cols Q,N,R,B (user-confirmed);
                row 0 = white, row 1 = black -> promo_{w,b}{q,n,r,b}.svg
- board.svg     (square, full-bleed 8x8 — any size): copied verbatim -> board.svg
"""

import re
import shutil
import sys
import xml.etree.ElementTree as ET

PIECE_COLS = ["k", "q", "r", "b", "n", "p"]
PROMO_COLS = ["q", "n", "r", "b"]
CELL = 256

# (sheet, out_name, x0, y0)
SLICES = []
for ci, col in enumerate(PIECE_COLS):
    for ri, row in enumerate(["w", "b"]):
        SLICES.append(("pieces.svg", f"piece_{row}{col}.svg", ci * CELL, ri * CELL))
for name, x in [("dot", 0), ("capture", CELL), ("check", 2 * CELL), ("lastmove", 3 * CELL)]:
    SLICES.append(("highlights.svg", f"highlight_{name}.svg", x, 0))
for name, x in [("flip", 0), ("takeback", CELL), ("resign", 2 * CELL), ("draw", 3 * CELL)]:
    SLICES.append(("icons.svg", f"icon_{name}.svg", x, 0))
# Row 1 additions (2026-12-22): New Game, Left/Right navigation arrows.
for name, x in [("new", 0), ("prev", CELL), ("next", 2 * CELL)]:
    SLICES.append(("icons.svg", f"icon_{name}.svg", x, CELL))
for name, x in [("mate", 0), ("stalemate", CELL), ("timeout", 2 * CELL)]:
    SLICES.append(("result.svg", f"result_{name}.svg", x, CELL))
for ci, col in enumerate(PROMO_COLS):
    for ri, row in enumerate(["w", "b"]):
        SLICES.append(("promotion.svg", f"promo_{row}{col}.svg", ci * CELL, ri * CELL))


def crop_to_cell(svg_text, x0, y0, w, h):
    new_root = (
        f'<svg xmlns="http://www.w3.org/2000/svg" '
        f'viewBox="{x0} {y0} {w} {h}" width="{w}" height="{h}">'
    )
    cropped, n = re.subn(r"<svg\b[^>]*>", new_root, svg_text, count=1)
    if n != 1:
        raise RuntimeError("root <svg> tag not found")
    return cropped


def main():
    out = "assets/vector"
    if "--out" in sys.argv:
        out = sys.argv[sys.argv.index("--out") + 1]

    sheets = {}
    for name in ["pieces.svg", "highlights.svg", "icons.svg", "result.svg", "promotion.svg"]:
        with open(f"data/{name}") as f:
            sheets[name] = f.read()

    written = []
    for sheet, out_name, x0, y0 in SLICES:
        text = crop_to_cell(sheets[sheet], x0, y0, CELL, CELL)
        with open(f"{out}/{out_name}", "w") as f:
            f.write(text)
        written.append(out_name)

    shutil.copyfile("data/board.svg", f"{out}/board.svg")
    written.append("board.svg")

    # validate: every output must parse and carry the expected viewBox
    for name in written:
        path = f"{out}/{name}"
        root = ET.parse(path).getroot()
        assert root.tag.endswith("svg"), name
        if name == "board.svg":
            vb_b = (root.get("viewBox") or "").split()
            assert len(vb_b) == 4 and float(vb_b[2]) == float(vb_b[3]), name  # square, full-bleed
        else:
            vb = root.get("viewBox")
            assert vb and all(float(v) >= 0 for v in vb.split()), name
    print(f"wrote {len(written)} files to {out}/")


if __name__ == "__main__":
    main()
