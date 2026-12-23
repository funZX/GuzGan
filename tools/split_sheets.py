#!/usr/bin/env python3
"""Slice the user-authored sheet SVGs in design/ into per-cell SVG files.

Run from the repository root:

    python3 tools/split_sheets.py [--out DIR] [--results-only]
                                                (default DIR = assets/vector)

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
- result.svg    (1024x512): 4 cols x 2 rows, cell 256 -> eight result icons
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
RESULT_SLICES = [
    ("timeout_win", 0, 0, "Win on Time (Gold Stopwatch)"),
    ("timeout", CELL, 0, "Timeout Loss Clock"),
    ("stalemate", 2 * CELL, 0, "Stalemate / Draw Scales"),
    ("agreement", 3 * CELL, 0, "Draw by Agreement (Handshake)"),
    ("mate", 0, CELL, "Win / Checkmate Crown"),
    ("mate_loss", CELL, CELL, "Loss by Checkmate (Tilted Red Crown)"),
    ("resignation", 2 * CELL, CELL, "Resignation (White Flag)"),
    ("other_draw", 3 * CELL, CELL, "Draw by Other Rules (1/2 - 1/2 Score Plaque)"),
]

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
for name, x, y, _comment in RESULT_SLICES:
    SLICES.append(("result.svg", f"result_{name}.svg", x, y))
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


def validate_result_source(svg_text):
    comments = {
        (int(x), int(y)): label.strip()
        for x, y, label in re.findall(
            r"<!--\s*Col \d+ \(x:\s*(\d+), y:\s*(\d+)\):\s*([^>]*)-->",
            svg_text,
        )
    }
    for name, x, y, expected_label in RESULT_SLICES:
        if comments.get((x, y)) != expected_label:
            raise RuntimeError(
                f"result_{name}.svg at ({x},{y}) does not match its source comment"
            )


def validate_result_crop(path, x0, y0):
    root = ET.parse(path).getroot()
    expected_view_box = (x0, y0, CELL, CELL)
    try:
        view_box = tuple(float(value) for value in (root.get("viewBox") or "").split())
    except ValueError as error:
        raise RuntimeError(f"{path} has an invalid viewBox") from error
    if not root.tag.endswith("svg") or view_box != expected_view_box:
        raise RuntimeError(f"{path} has the wrong root or viewBox")


def main():
    out = "assets/vector"
    if "--out" in sys.argv:
        out = sys.argv[sys.argv.index("--out") + 1]

    results_only = "--results-only" in sys.argv
    if results_only:
        with open("design/result.svg") as f:
            result_source = f.read()
        validate_result_source(result_source)
        slices = [("result.svg", f"result_{name}.svg", x, y)
                  for name, x, y, _comment in RESULT_SLICES]
        sheets = {"result.svg": result_source}
    else:
        slices = SLICES
        sheets = {}
        for name in ["pieces.svg", "highlights.svg", "icons.svg", "result.svg", "promotion.svg"]:
            with open(f"design/{name}") as f:
                sheets[name] = f.read()

    written = []
    result_positions = {
        f"result_{name}.svg": (x, y)
        for name, x, y, _comment in RESULT_SLICES
    }
    for sheet, out_name, x0, y0 in slices:
        text = crop_to_cell(sheets[sheet], x0, y0, CELL, CELL)
        path = f"{out}/{out_name}"
        try:
            with open(path) as f:
                existing = f.read()
        except FileNotFoundError:
            existing = None
        if existing != text:
            with open(path, "w") as f:
                f.write(text)
        if out_name in result_positions:
            validate_result_crop(path, *result_positions[out_name])
        written.append(out_name)

    if not results_only:
        shutil.copyfile("design/board.svg", f"{out}/board.svg")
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
