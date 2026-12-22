#!/usr/bin/env python3
"""Renders the blend-mode references with headless Chrome (D-103).

One page per CSS `mix-blend-mode`: six opaque columns, and across them five
rows of a source blended as one element each. `tests/blend.rs` builds the
same page as a scene and compares every pixel.

Run from this directory: `python3 blends.py [path-to-chrome]`. The colours
here and in `tests/blend.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

MODES = ["normal", "multiply", "screen", "overlay", "darken", "lighten",
         "color-dodge", "color-burn", "hard-light", "soft-light",
         "difference", "exclusion", "hue", "saturation", "color", "luminosity"]
COLUMNS = ["255 255 255", "0 0 0", "128 128 128", "206 68 44", "24 142 96", "40 60 210"]
# colour, alpha, and the element's own opacity
ROWS = [("230 180 40", "1", "1"), ("24 42 196", "1", "1"), ("90 200 160", "0.6", "1"),
        ("200 40 120", "1", "0.5"), ("128 128 128", "0.8", "0.75")]
CELL_W, CELL_H = 20, 16
WIDTH, HEIGHT = CELL_W * len(COLUMNS), CELL_H * len(ROWS)


def page(mode):
    rects = [f'<i style="left:{i * CELL_W}px;top:0;width:{CELL_W}px;height:{HEIGHT}px;'
             f'background:rgb({c})"></i>' for i, c in enumerate(COLUMNS)]
    # Two pixels of bare backdrop above and below each source.
    rects += [f'<i style="left:0;top:{i * CELL_H + 2}px;width:{WIDTH}px;height:{CELL_H - 4}px;'
              f'background:rgb({c} / {a});opacity:{o};mix-blend-mode:{mode}"></i>'
              for i, (c, a, o) in enumerate(ROWS)]
    return ("<!doctype html><style>html,body{margin:0;background:#fff}"
            "i{position:absolute}</style>" + "".join(rects))


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for mode in MODES:
            source = os.path.join(work, mode + ".html")
            with open(source, "w") as f:
                f.write(page(mode))
            out = os.path.join(here, "blend_" + mode.replace("-", "_") + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--force-color-profile=srgb",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + source,
            ], check=True, capture_output=True)
            print(mode)


if __name__ == "__main__":
    main()
