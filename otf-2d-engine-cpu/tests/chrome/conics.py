#!/usr/bin/env python3
"""Renders the conic-gradient references with headless Chrome (D-118).

Each case is one box over the whole page with a CSS conic gradient.
`tests/conic.rs` paints the same gradients and compares every pixel.

Run from this directory: `python3 conics.py [path-to-chrome]`. The cases
here and in `tests/conic.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 120, 80
CASES = {
    "conic_plain": "conic-gradient(rgb(206 68 44), rgb(250 220 90), rgb(24 42 196))",
    "conic_from": "conic-gradient(from 50deg at 30px 50px, rgb(206 68 44), rgb(24 142 96) 30%, "
                  "rgb(24 42 196) 80%)",
    "conic_pie": "conic-gradient(rgb(206 68 44) 0 25%, rgb(250 220 90) 0 60%, rgb(24 42 196) 0)",
    "conic_repeating": "repeating-conic-gradient(from 20deg at 60px 40px, rgb(206 68 44) 10deg, "
                       "rgb(250 220 90) 50deg)",
    "conic_outside": "conic-gradient(rgb(206 68 44) -90deg, rgb(24 42 196) 450deg)",
    "conic_alpha": "conic-gradient(at 130px 90px, rgb(206 68 44 / 0) 70%, rgb(24 42 196) 100%)",
}

PAGE = """<!doctype html><html><head><style>
html, body {{ margin: 0; background: #fff; }}
div {{ width: {w}px; height: {h}px; background: {background}; }}
</style></head><body><div></div></body></html>
"""


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, background in CASES.items():
            page = os.path.join(work, name + ".html")
            with open(page, "w") as f:
                f.write(PAGE.format(w=WIDTH, h=HEIGHT, background=background))
            out = os.path.join(here, name + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--force-color-profile=srgb",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + page,
            ], check=True, capture_output=True)
            print(name)


if __name__ == "__main__":
    main()
