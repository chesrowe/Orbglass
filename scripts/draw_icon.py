"""Makes the exe's icon from the logo's two drawings in docs/logo/.

    pip install pillow resvg-py
    python scripts/draw_icon.py                 # into crates/pricer-app/assets/
    python scripts/draw_icon.py --sheet FOLDER  # and pictures of every size, on dark and light

Writes poe2-pricer.ico (the exe, its windows and the tray; every size, as
PNGs), icon-32.png (what the tray falls back on if the exe's own icon
can't be loaded) and icon-64.png (the logo on the floating menu button). To change the logo, edit the SVGs and run this again: the
SVGs are the one source, and nothing here draws.
"""
import argparse
import io
import struct
from pathlib import Path

import resvg_py
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
LOGO = ROOT / "docs" / "logo"
ASSETS = ROOT / "crates" / "pricer-app" / "assets"
# Every size Windows asks for at 100% to 250% scaling (small icons 16-40,
# window and taskbar icons 32-80, Explorer's up to 256), so none is stretched.
SIZES = [16, 20, 24, 28, 30, 32, 36, 40, 48, 56, 60, 64, 72, 80, 96, 128, 192, 256]
# Up to here the plainer drawing is used: the full one's marks and thin
# lines are less than a pixel wide at these sizes.
SMALL_UP_TO = 24
# Drawn this much larger and then shrunk: Lanczos keeps the edges crisper
# than letting the renderer's own antialiasing work at 16 px.
OVERSAMPLE = 8


def render(size):
    """The logo at `size` px, from whichever drawing suits that size."""
    name = "orbglass-small.svg" if size <= SMALL_UP_TO else "orbglass.svg"
    big = size * OVERSAMPLE
    png = resvg_py.svg_to_bytes(svg_path=str(LOGO / name), width=big, height=big)
    icon = Image.open(io.BytesIO(bytes(png))).convert("RGBA").resize((size, size), Image.LANCZOS)
    # Lanczos rings beside an edge, which leaves solid pixels there a hair
    # see-through (253 of 255) and empty ones a hair visible. Put both back.
    icon.putalpha(icon.getchannel("A").point(lambda a: 255 if a >= 248 else 0 if a <= 7 else a))
    return icon


def png_bytes(icon):
    buf = io.BytesIO()
    icon.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def write_ico(path, icons):
    """An .ico whose entries are PNGs (Windows reads them since Vista)."""
    blobs = [png_bytes(icon) for icon in icons]
    head = struct.pack("<HHH", 0, 1, len(icons))
    offset = 6 + 16 * len(icons)
    entries = b""
    for icon, blob in zip(icons, blobs):
        w = icon.width if icon.width < 256 else 0  # the format writes 256 as 0
        entries += struct.pack("<BBBBHHII", w, w, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    path.write_bytes(head + entries + b"".join(blobs))


def write_sheet(path, icons, background):
    """Every size in a row, to look at them on a dark or a light taskbar."""
    sheet = Image.new("RGBA", (sum(SIZES) + 10 * len(SIZES) + 10, 276), background)
    x = 10
    for icon in icons:
        sheet.alpha_composite(icon, (x, 10))
        x += icon.width + 10
    sheet.save(path)


def main():
    args = argparse.ArgumentParser(description="Makes the exe's icon from docs/logo/.")
    args.add_argument("--sheet", type=Path, metavar="FOLDER", help="also save pictures of every size here")
    sheet = args.parse_args().sheet
    icons = [render(size) for size in SIZES]
    write_ico(ASSETS / "poe2-pricer.ico", icons)
    for size in (32, 64):
        (ASSETS / f"icon-{size}.png").write_bytes(png_bytes(icons[SIZES.index(size)]))
    if sheet:
        sheet.mkdir(parents=True, exist_ok=True)
        write_sheet(sheet / "sheet.png", icons, (40, 44, 52, 255))
        write_sheet(sheet / "sheet-light.png", icons, (236, 236, 236, 255))


if __name__ == "__main__":
    main()
