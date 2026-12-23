#!/usr/bin/env python3
"""Renders the drop-shadow references with headless Chrome (D-110).

Each page is a white sheet with one element under CSS `filter:
drop-shadow(..)`, holding two overlapping boxes, the second translucent.
`tests/drop_shadow.rs` builds the same pictures as scenes and compares every
pixel. Every edge is on a whole pixel.

Run from this directory: `python3 drop_shadows.py [path-to-chrome]`. The
cases here and in `tests/drop_shadow.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 200, 160
BOXES = ('<i style="left:50px;top:40px;width:60px;height:50px;background:rgb(230 180 40)"></i>'
         '<i style="left:90px;top:70px;width:50px;height:40px;background:rgb(24 42 196 / 0.5)"></i>')
# name: the element's style
CASES = {
    "drop_soft": "filter:drop-shadow(6px 8px 5px rgb(0 0 0 / 0.6))",
    "drop_small": "filter:drop-shadow(3px 3px 1.2px rgb(160 20 60 / 0.9))",
    "drop_sharp": "filter:drop-shadow(-10px 6px 0 rgb(40 60 210))",
    "drop_wide": "filter:drop-shadow(0 12px 16px rgb(0 0 0 / 0.9))",
    # The second is cast by the first as well.
    "drop_chain": "filter:drop-shadow(12px 0 0 rgb(24 142 96)) "
                  "drop-shadow(0 14px 3px rgb(0 0 0 / 0.7))",
    # A child clipped: the shadow is of what is left, and is not clipped.
    "drop_clipped": "filter:drop-shadow(8px 8px 4px rgb(0 0 0 / 0.8))",
    "drop_faded": "opacity:0.5;filter:drop-shadow(8px 8px 4px rgb(0 0 0 / 0.8))",
    # A shadow of what is itself outside the page.
    "drop_from_outside": "left:-140px;filter:drop-shadow(140px 4px 3px rgb(200 40 120))",
    "drop_scaled": "transform-origin:0 0;transform:scale(1.5,0.75);"
                   "filter:drop-shadow(8px 8px 4px rgb(0 0 0 / 0.8))",
}


def page(name, style):
    boxes = BOXES
    if name == "drop_clipped":
        boxes = ('<b style="clip-path:polygon(60px 50px,120px 50px,120px 100px,60px 100px)">'
                 f'{BOXES}</b>')
    return ("<!doctype html><style>html,body{margin:0;background:#fff;overflow:hidden}"
            "i,b{position:absolute}b{left:0;top:0;width:200px;height:160px}</style>"
            f'<b style="{style}">{boxes}</b>')


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, style in CASES.items():
            source = os.path.join(work, name + ".html")
            with open(source, "w") as f:
                f.write(page(name, style))
            out = os.path.join(here, name + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--force-color-profile=srgb",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + source,
            ], check=True, capture_output=True)
            print(name)


if __name__ == "__main__":
    main()
