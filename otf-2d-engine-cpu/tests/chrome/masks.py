#!/usr/bin/env python3
"""Renders the soft-mask references with headless Chrome (D-109).

Inline SVG: six opaque columns, and over them a faded group behind a
`<mask>` of ten bars, one page per `mask-type`. `tests/mask.rs` builds the
same picture as a scene and compares every pixel, so every edge is on a
whole pixel.

Run from this directory: `python3 masks.py [path-to-chrome]`. The numbers
here and in `tests/mask.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 120, 80
COLUMNS = ["255 255 255", "0 0 0", "128 128 128", "206 68 44", "24 142 96", "40 60 210"]
# The mask's bars, left to right: colour and alpha.
BARS = [("255 255 255", 1), ("0 0 0", 1), ("255 0 0", 1), ("0 255 0", 1), ("0 0 255", 1),
        ("128 128 128", 1), ("255 255 255", 0.5), ("230 180 40", 0.6), ("0 0 0", 0.3),
        ("90 200 160", 0.8)]


def rect(x, y, w, h, color, alpha=1):
    return (f'<rect x="{x}" y="{y}" width="{w}" height="{h}" '
            f'fill="rgb({color.replace(" ", ",")})" fill-opacity="{alpha}"/>')


def page(kind):
    columns = "".join(rect(i * 20, 0, 20, HEIGHT, c) for i, c in enumerate(COLUMNS))
    bars = "".join(rect(10 + i * 10, 8, 10, 56, c, a) for i, (c, a) in enumerate(BARS))
    # One bar across the rest, so the mask's own content overlaps.
    bars += rect(10, 30, 100, 12, "255 255 255", 0.5)
    return ("<!doctype html><style>html,body{margin:0;background:#fff}svg{display:block}</style>"
            f'<svg width="{WIDTH}" height="{HEIGHT}">'
            f'<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="{WIDTH}" '
            f'height="{HEIGHT}" style="mask-type:{kind}">{bars}</mask>{columns}'
            '<g mask="url(#m)" opacity="0.8">'
            + rect(5, 4, 110, 72, "230 180 40") + rect(20, 16, 80, 40, "24 42 196", 0.6)
            + "</g></svg>")


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, kind in [("mask_alpha", "alpha"), ("mask_luminosity", "luminance")]:
            source = os.path.join(work, name + ".html")
            with open(source, "w") as f:
                f.write(page(kind))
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
