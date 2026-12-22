#!/usr/bin/env python3
"""Renders draw's box-shadow references with headless Chrome (D-102).

Each case is one box with a background on a white page, so the screenshot
shows the shadows, the background and their order in CSS's own colours.
`tests/shadow.rs` draws the same cases with `build` and compares them.

Run from this directory: `python3 shadows.py [path-to-chrome]`. The cases
here and in `tests/shadow.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 200, 140
OUTER = "3px 4px 6px 1px rgb(206 68 44 / 0.6), -8px 10px 14px 4px rgb(24 42 96 / 0.5)"
INSET = ("inset 0 4px 8px 2px rgb(24 42 96 / 0.6), "
         "inset -10px -6px 10px 0 rgb(206 68 44 / 0.5)")

# name: (box x, y, w, h, border-radius, box-shadow)
CASES = {
    "box_shadow_rect_outer": (50, 36, 100, 60, "14px", OUTER),
    "box_shadow_rect_inset": (50, 36, 100, 60, "14px", INSET),
    "box_shadow_text_outer": (40, 44, 120, 44, "0", OUTER),
    "box_shadow_text_inset": (40, 44, 120, 44, "0", INSET),
}

PAGE = """<!doctype html><html><head><style>
html, body {{ margin: 0; background: #fff; }}
div {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; height: {h}px;
       background: #e2e8f0; border-radius: {radius}; box-shadow: {shadow}; }}
</style></head><body><div></div></body></html>
"""


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, (x, y, w, h, radius, shadow) in CASES.items():
            page = os.path.join(work, name + ".html")
            with open(page, "w") as f:
                f.write(PAGE.format(x=x, y=y, w=w, h=h, radius=radius, shadow=shadow))
            out = os.path.join(here, name + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + page,
            ], check=True, capture_output=True)
            print(name)


if __name__ == "__main__":
    main()
