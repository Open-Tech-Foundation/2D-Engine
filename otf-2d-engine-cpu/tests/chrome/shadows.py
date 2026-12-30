#!/usr/bin/env python3
"""Renders the box-shadow references with headless Chrome (D-99).

Each case is one box with no background on a transparent page, so the
screenshot's alpha channel is the shadow alone. `tests/shadow.rs` draws the
same cases and compares alpha with these; alpha composites identically in
any blend space, so the comparison is fair to both.

Run from this directory: `python3 shadows.py [path-to-chrome]`. The cases
here and in `tests/shadow.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

# name: (canvas w, h, box x, y, w, h, border-radius, box-shadow)
CASES = {
    # Tailwind v4's shadow-sm to shadow-2xl and inset-shadow-sm.
    "shadow_sm": (256, 224, 80, 56, 96, 64, "12px",
                  "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)"),
    "shadow_md": (256, 224, 80, 56, 96, 64, "12px",
                  "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)"),
    "shadow_lg": (256, 224, 80, 56, 96, 64, "12px",
                  "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)"),
    "shadow_xl": (256, 224, 80, 56, 96, 64, "12px",
                  "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)"),
    "shadow_2xl": (256, 224, 80, 56, 96, 64, "12px", "0 25px 50px -12px rgb(0 0 0 / 0.25)"),
    "inset_shadow_sm": (256, 224, 80, 56, 96, 64, "12px", "inset 0 2px 4px rgb(0 0 0 / 0.05)"),
    # Strong enough that the shape, not just the tint, is compared.
    "inset_strong": (256, 224, 80, 56, 96, 64, "16px",
                     "inset 0 6px 16px 4px rgb(0 0 0 / 0.7)"),
    "spread": (256, 224, 80, 56, 96, 64, "4px 24px 40px 0",
               "0 4px 10px 8px rgb(30 60 200 / 0.8)"),
    "large_blur": (400, 360, 140, 120, 120, 80, "20px", "0 12px 80px 0 rgb(0 0 0 / 0.9)"),
    # Elliptical corners (D-119).
    "ellipse_outer": (320, 200, 50, 60, 220, 60, "50%", "0 8px 14px 0 rgb(0 0 0 / 0.8)"),
    "ellipse_spread": (320, 200, 60, 70, 180, 50, "50%", "4px 4px 6px 24px rgb(0 0 0 / 0.8)"),
    "ellipse_negative": (320, 200, 30, 30, 260, 110, "50%", "0 30px 8px -12px rgb(0 0 0 / 0.8)"),
    "ellipse_inset": (320, 200, 30, 40, 260, 100, "50%", "inset 6px 10px 12px 5px rgb(0 0 0 / 0.6)"),
    "ellipse_corners": (320, 200, 60, 50, 180, 90,
                        "90px 20px 60px 0 / 30px 50px 12px 40px",
                        "-6px 10px 9px 14px rgb(0 0 0 / 0.8)"),
    # No blur (D-120): hard on whole pixels, antialiased elsewhere.
    "sharp_offset": (256, 224, 80, 56, 96, 64, "0", "12px 9px 0 0 rgb(0 0 0 / 0.8)"),
    "sharp_spread": (256, 224, 80, 56, 96, 64, "0",
                     "0 0 0 7px rgb(200 30 40 / 0.6), -20px 14px 0 -5px rgb(0 0 0 / 0.8)"),
    "sharp_inset": (256, 224, 80, 56, 96, 64, "0", "inset 6px -4px 0 3px rgb(0 0 0 / 0.8)"),
    "sharp_fraction": (256, 224, 80, 56, 96, 64, "0", "10.5px 6.25px 0 0 rgb(0 0 0 / 0.8)"),
    "sharp_round": (256, 224, 80, 56, 96, 64, "16px", "10px 12px 0 4px rgb(0 0 0 / 0.8)"),
    "sharp_ellipse": (320, 200, 50, 60, 220, 60, "50%", "4px 6px 0 14px rgb(0 0 0 / 0.8)"),
    "sharp_ellipse_inset": (320, 200, 50, 60, 220, 60, "50%",
                            "inset 4px 3px 0 8px rgb(0 0 0 / 0.8)"),
    "zero_size": (256, 224, 128, 112, 0, 0, "0", "0 0 12px 10px rgb(0 0 0 / 0.8)"),
}

PAGE = """<!doctype html><html><head><style>
html, body {{ margin: 0; background: transparent; }}
div {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; height: {h}px;
       border-radius: {radius}; box-shadow: {shadow}; }}
</style></head><body><div></div></body></html>
"""


def main():
    chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, (cw, ch, x, y, w, h, radius, shadow) in CASES.items():
            page = os.path.join(work, name + ".html")
            with open(page, "w") as f:
                f.write(PAGE.format(x=x, y=y, w=w, h=h, radius=radius, shadow=shadow))
            out = os.path.join(here, name + ".png")
            subprocess.run([
                chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--force-device-scale-factor=1", "--default-background-color=00000000",
                f"--user-data-dir={os.path.join(work, 'profile')}",
                f"--window-size={cw},{ch}", f"--screenshot={out}", "file://" + page,
            ], check=True, capture_output=True)
            print(name)


if __name__ == "__main__":
    main()
