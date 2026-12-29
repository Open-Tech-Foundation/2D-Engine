#!/usr/bin/env python3
"""Renders the references of `tests/spans.rs` with headless Chrome (D-112, D-113).

Each page sets one paragraph of several spans in the test fonts. The cases
here and in `tests/spans.rs` must be kept the same.

Run from this directory: `python3 spans.py [path-to-chrome]`.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 320, 160
HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "../../../otf-2d-engine-testing/fonts")
CASES = {
    # Sizes, weights and colours on lines that wrap across the spans.
    "spans_styles": ("", 'Hamburg is <span style="font-size:32px;color:#2b7fff">a fine</span>'
                     '<span style="font-weight:700"> stone fountain</span> to rest at '
                     '<span style="font-size:14px;color:#fb2c36">in summer</span> as rivers run'),
    "spans_shadow": ("text-shadow:3px 3px 0 #ffb900,0 0 12px #2b7fff",
                     'Hamburg <span style="font-size:36px;color:#fb2c36">rests</span> in green'),
    # A span that may not wrap, one that breaks inside words, one spaced out.
    "wrap_spans": ("", 'Hamburg is <span style="white-space:nowrap;color:#2b7fff">a fine stone '
                   'fountain</span> to rest at in <span style="word-break:break-all;color:#fb2c36">'
                   'summer as rivers run over stones</span>'
                   '<span style="word-spacing:12px"> a green forest</span>'),
    # Spaces and line breaks as they are given.
    "wrap_spaces": ("white-space:pre-wrap",
                    'Hamburg   a   fine\n    stone fountain to rest       <span style="color:#fb2c36">'
                    'in summer</span>\n\nas rivers'),
}


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    with tempfile.TemporaryDirectory() as work:
        for name, (style, text) in CASES.items():
            source = os.path.join(work, name + ".html")
            with open(source, "w") as f:
                f.write(
                    "<!doctype html><meta charset=utf-8><style>"
                    f"@font-face{{font-family:T;src:url('file://{FONTS}/NotoSansVF-Subset.ttf');"
                    "font-weight:100 900}body{margin:0;background:#fff}"
                    "p{margin:0;position:absolute;left:10px;top:10px;width:300px;"
                    f"font:20px/1.4 T;color:#0f172a;{style}}}</style><p>{text}</p>")
            out = os.path.join(HERE, name + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--force-color-profile=srgb",
                "--allow-file-access-from-files", "--disable-lcd-text",
                "--font-render-hinting=none", "--virtual-time-budget=2000",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + source,
            ], check=True, capture_output=True)
            print(name)


if __name__ == "__main__":
    main()
