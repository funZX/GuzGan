#!/usr/bin/env python3
"""Slice the user-authored sheet SVGs in design/ into per-cell SVG files.

Run from the repository root:

    python3 tools/split_sheets.py [--out DIR] [--results-only]
    python3 tools/split_sheets.py [--out DIR] [--personalities-only]
                                                (default DIR = assets/vector)

Method: pure viewBox cropping. Non-icon sheets keep the entire source document
and rewrite the root <svg> tag to cover one cell. Icon crops keep the shared
defs and only that cell's top-level group, so sibling icons are not copied into
each output. No geometry is moved.

Cell maps (verified against the sheets' own <use> placements and comments):
- pieces.svg    (1536x512): 6 cols x 2 rows, cell 256; cols K,Q,R,B,N,P;
                row 0 = white, row 1 = black  -> piece_{w,b}{k,q,r,b,n,p}.svg
- highlights.svg(1024x256): 4 cols, cell 256 -> highlight_{dot,capture,check,lastmove}.svg
- icons.svg     (1024x512): row 0           -> icon_{flip,takeback,resign,draw}.svg
                 row 1 cols 0-3             -> icon_{new,prev,next,chess960}.svg
- result.svg    (1024x512): 4 cols x 2 rows, cell 256 -> eight result icons
- promotion.svg (1024x512): 4 cols x 2 rows; cols Q,N,R,B (user-confirmed);
                 row 0 = white, row 1 = black -> promo_{w,b}{q,n,r,b}.svg
- personalities.svg (1024x1024): 4 cols x 4 rows, cell 256; stable profile names
                  -> personality_{name}.svg
- board.svg     (square, full-bleed 8x8 — any size): copied verbatim -> board.svg

Use --personalities-only to generate the 16 personality crops without
touching any pre-existing generated assets.
"""

import copy
import re
import shutil
import sys
import xml.etree.ElementTree as ET

PIECE_COLS = ["k", "q", "r", "b", "n", "p"]
PROMO_COLS = ["q", "n", "r", "b"]
CELL = 256
SVG_NAMESPACE = "http://www.w3.org/2000/svg"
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
PERSONALITY_SLICES = [
    ("amanda", 0, 0),
    ("ampere", CELL, 0),
    ("cloe", 2 * CELL, 0),
    ("deborah", 3 * CELL, 0),
    ("defender", 0, CELL),
    ("dynamic", CELL, CELL),
    ("grumpy", 2 * CELL, CELL),
    ("partisan", 3 * CELL, CELL),
    ("pawnsacker", 0, 2 * CELL),
    ("balanced", CELL, 2 * CELL),
    ("pedrita", 2 * CELL, 2 * CELL),
    ("preston", 3 * CELL, 2 * CELL),
    ("simple", 0, 3 * CELL),
    ("spitfire", CELL, 3 * CELL),
    ("strangler", 2 * CELL, 3 * CELL),
    ("swapper", 3 * CELL, 3 * CELL),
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
# Row 1 controls: New Game, navigation arrows, and Chess960.
for name, x in [("new", 0), ("prev", CELL), ("next", 2 * CELL), ("chess960", 3 * CELL)]:
    SLICES.append(("icons.svg", f"icon_{name}.svg", x, CELL))
for name, x, y, _comment in RESULT_SLICES:
    SLICES.append(("result.svg", f"result_{name}.svg", x, y))
for ci, col in enumerate(PROMO_COLS):
    for ri, row in enumerate(["w", "b"]):
        SLICES.append(("promotion.svg", f"promo_{row}{col}.svg", ci * CELL, ri * CELL))
for name, x, y in PERSONALITY_SLICES:
    SLICES.append(("personalities.svg", f"personality_{name}.svg", x, y))
PERSONALITY_ASSET_SLICES = [
    ("personalities.svg", f"personality_{name}.svg", x, y)
    for name, x, y in PERSONALITY_SLICES
]


def crop_to_cell(svg_text, x0, y0, w, h):
    new_root = (
        f'<svg xmlns="http://www.w3.org/2000/svg" '
        f'viewBox="{x0} {y0} {w} {h}" width="{w}" height="{h}">'
    )
    cropped, n = re.subn(r"<svg\b[^>]*>", new_root, svg_text, count=1)
    if n != 1:
        raise RuntimeError("root <svg> tag not found")
    return cropped


def crop_icon_to_cell(svg_text, x0, y0, preserve_comments=True):
    """Keep shared defs, the cell label, and one icon group."""
    parser = ET.XMLParser(target=ET.TreeBuilder(insert_comments=preserve_comments))
    source = ET.fromstring(svg_text, parser=parser)
    defs = next(
        (child for child in source if isinstance(child.tag, str) and child.tag.endswith("defs")),
        None,
    )
    transform = f"translate({x0}, {y0})"
    group_index = next(
        (
            index
            for index, child in enumerate(source)
            if isinstance(child.tag, str)
            and child.tag.endswith("g")
            and child.get("transform") == transform
        ),
        None,
    )
    group = source[group_index] if group_index is not None else None
    if defs is None or group is None:
        raise RuntimeError(f"icon cell at ({x0},{y0}) lacks shared defs or its group")
    cell_comment = None
    if preserve_comments:
        cell_comment = next(
            (
                child
                for child in reversed(list(source)[:group_index])
                if child.tag is ET.Comment
                and f"x: {x0}, y: {y0}" in (child.text or "")
            ),
            None,
        )
        if cell_comment is None:
            raise RuntimeError(f"icon cell at ({x0},{y0}) lacks its source comment")

    ET.register_namespace("", SVG_NAMESPACE)
    cropped = ET.Element(
        f"{{{SVG_NAMESPACE}}}svg",
        {
            "viewBox": f"{x0} {y0} {CELL} {CELL}",
            "width": str(CELL),
            "height": str(CELL),
        },
    )
    elements = (defs, cell_comment, group) if cell_comment is not None else (defs, group)
    for element in elements:
        copied = copy.deepcopy(element)
        for node in copied.iter():
            if isinstance(node.tag, str):
                local_name = node.tag.rsplit("}", 1)[-1]
                node.tag = f"{{{SVG_NAMESPACE}}}{local_name}"
            if node.text is not None and not node.text.strip():
                node.text = None
            if node.tail is not None and not node.tail.strip():
                node.tail = None
        cropped.append(copied)
    ET.indent(cropped, space="  ")
    return ET.tostring(cropped, encoding="unicode") + "\n"


def icon_cell_matches(svg_text, source_svg, x0, y0):
    """Recognize an unchanged icon cell in either old full-sheet or compact form."""
    try:
        return (
            crop_icon_to_cell(svg_text, x0, y0, preserve_comments=False)
            == crop_icon_to_cell(source_svg, x0, y0, preserve_comments=False)
        )
    except (ET.ParseError, RuntimeError):
        return False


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


def validate_crop_view_box(path, x0, y0):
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
    personalities_only = "--personalities-only" in sys.argv
    if results_only and personalities_only:
        raise RuntimeError("--results-only and --personalities-only cannot be combined")
    if results_only:
        with open("design/result.svg") as f:
            result_source = f.read()
        validate_result_source(result_source)
        slices = [("result.svg", f"result_{name}.svg", x, y)
                  for name, x, y, _comment in RESULT_SLICES]
        sheets = {"result.svg": result_source}
    elif personalities_only:
        with open("design/personalities.svg", newline="") as f:
            sheets = {"personalities.svg": f.read()}
        slices = PERSONALITY_ASSET_SLICES
    else:
        slices = SLICES
        sheets = {}
        for name in [
            "pieces.svg", "highlights.svg", "icons.svg", "result.svg", "promotion.svg",
            "personalities.svg",
        ]:
            newline = "" if name == "personalities.svg" else None
            with open(f"design/{name}", newline=newline) as f:
                sheets[name] = f.read()

    written = []
    result_positions = {
        f"result_{name}.svg": (x, y)
        for name, x, y, _comment in RESULT_SLICES
    }
    for sheet, out_name, x0, y0 in slices:
        if sheet == "icons.svg":
            text = crop_icon_to_cell(sheets[sheet], x0, y0)
        else:
            text = crop_to_cell(sheets[sheet], x0, y0, CELL, CELL)
        path = f"{out}/{out_name}"
        try:
            with open(path) as f:
                existing = f.read()
        except FileNotFoundError:
            existing = None
        if existing != text:
            unchanged_icon_cell = (
                sheet == "icons.svg"
                and existing is not None
                and icon_cell_matches(existing, sheets[sheet], x0, y0)
            )
            if not unchanged_icon_cell:
                with open(path, "w") as f:
                    f.write(text)
        if out_name in result_positions:
            validate_result_crop(path, *result_positions[out_name])
        elif out_name.startswith("personality_"):
            validate_crop_view_box(path, x0, y0)
        written.append(out_name)

    if not results_only and not personalities_only:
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
