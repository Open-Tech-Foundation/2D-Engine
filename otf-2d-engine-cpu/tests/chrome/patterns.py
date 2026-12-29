#!/usr/bin/env python3
"""Renders `pattern_origins.svg` with headless Chrome (D-114).

The SVG is what `otf-2d-engine-svg` writes for the scene of the same name in
`tests/pattern.rs`; that test holds it to the writer's output, and
`OTF_BLESS=1` rewrites it. Run this afterwards, from this directory:
`python3 patterns.py [path-to-chrome]`.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 96, 64


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "pattern_origins.svg")) as f:
        svg = f.read()
    with tempfile.TemporaryDirectory() as work:
        source = os.path.join(work, "page.html")
        with open(source, "w") as f:
            f.write("<!doctype html><meta charset=utf-8><style>html,body{margin:0;"
                    "background:#fff}svg{display:block}</style>" + svg)
        subprocess.run([
            chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
            "--force-device-scale-factor=1", "--force-color-profile=srgb",
            f"--user-data-dir={os.path.join(work, 'profile')}",
            f"--window-size={WIDTH},{HEIGHT}",
            f"--screenshot={os.path.join(here, 'pattern_origins.png')}", "file://" + source,
        ], check=True, capture_output=True)


if __name__ == "__main__":
    main()
