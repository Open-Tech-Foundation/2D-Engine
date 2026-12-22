#!/usr/bin/env python3
"""Makes the photo backdrop and draws on it with Chrome's Canvas (D-107).

`photo.png` is generated, not taken: a dusk sky, a sun, hills and film
grain, opaque sRGB. On it a `<canvas>` draws three shapes under a
`globalCompositeOperation`; `tests/backdrop.rs` draws the same shapes onto
the same pixels.

Run from this directory: `python3 backdrop.py [path-to-chrome]`. The shapes
here and in `tests/backdrop.rs` must be kept the same. Needs Pillow.
"""
import base64
import math
import os
import random
import subprocess
import sys
import tempfile

from PIL import Image

WIDTH, HEIGHT = 120, 80
MODES = ["multiply", "screen"]
SHAPES = """
c.globalAlpha = 1; c.fillStyle = 'rgb(230 180 40)'; c.fillRect(8, 8, 44, 28);
c.globalAlpha = 0.6; c.fillStyle = 'rgb(24 42 196)'; c.fillRect(30, 24, 46, 36);
c.globalAlpha = 0.8; c.fillStyle = 'rgb(200 40 120)';
c.beginPath(); c.arc(90, 48, 22, 0, 2 * Math.PI); c.fill();
"""


def photo(path):
    grain = random.Random(7)
    image = Image.new("RGB", (WIDTH, HEIGHT))

    def mix(a, b, t):
        t = min(max(t, 0), 1)
        return [p + (q - p) * t for p, q in zip(a, b)]

    for y in range(HEIGHT):
        for x in range(WIDTH):
            color = mix((38, 52, 104), (248, 170, 110), y / 52)
            color = mix((255, 240, 200), color, (math.hypot(x - 84, y - 34) - 6) / 16)
            for base, height, wave, shade in ((46, 7, 17, (120, 84, 110)),
                                              (56, 6, 11, (58, 62, 74)),
                                              (68, 4, 7, (18, 30, 26))):
                edge = base - height * math.sin(x / wave + base)
                color = mix(color, shade, y - edge)
            noise = grain.gauss(0, 5)
            image.putpixel((x, y), tuple(min(max(round(v + noise), 0), 255) for v in color))
    image.save(path)


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    backdrop = os.path.join(here, "photo.png")
    photo(backdrop)
    with open(backdrop, "rb") as f:
        data = base64.b64encode(f.read()).decode()
    with tempfile.TemporaryDirectory() as work:
        for mode in MODES:
            source = os.path.join(work, mode + ".html")
            with open(source, "w") as f:
                f.write("<!doctype html><style>body{margin:0}canvas{display:block}</style>"
                        f"<canvas width={WIDTH} height={HEIGHT}></canvas>"
                        f'<img hidden src="data:image/png;base64,{data}"><script>'
                        "onload = () => { const c = document.querySelector('canvas')"
                        ".getContext('2d'); c.drawImage(document.querySelector('img'), 0, 0);"
                        f"c.globalCompositeOperation = '{mode}'; {SHAPES} }}</script>")
            out = os.path.join(here, f"backdrop_{mode}.png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--force-color-profile=srgb",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={out}", "file://" + source,
            ], check=True, capture_output=True, timeout=60)
            print(mode)


if __name__ == "__main__":
    main()
