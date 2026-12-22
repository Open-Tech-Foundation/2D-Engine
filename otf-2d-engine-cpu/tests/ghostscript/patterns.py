#!/usr/bin/env python3
"""Renders tiling-pattern references with Ghostscript (D-105).

Each case is a PDF page with one tiling pattern filling a rectangle, every
edge on a whole pixel. `tests/pattern.rs` builds the same scenes.

Run from this directory: `python3 patterns.py [path-to-gs]`. The numbers here
and in `tests/pattern.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 96, 64
# name: x step, y step, matrix (pattern to a page with y down), uncoloured
CASES = {
    "pattern_colored": (16, 12, (1, 0, 0, 1, 5, 3), False),
    "pattern_spaced": (20, 15, (2, 0, 0, 2, 7, 1), False),
    "pattern_turned": (16, 12, (0, 1, -1, 0, 40, 9), False),
    "pattern_uncolored": (18, 13, (1, 0, 0, 1, 5, 3), True),
}


def rect(x0, y0, x1, y1):
    # A hair inside its pixels: Ghostscript paints every pixel a shape
    # touches, and turned by 90 degrees an edge can touch the next column.
    a = 0.01
    return f"{x0 + a} {y0 + a} {x1 - x0 - 2 * a:.2f} {y1 - y0 - 2 * a:.2f} re f\n"


def rgb(color):
    return " ".join(f"{c / 255:.6f}" for c in color)


def pdf(x_step, y_step, matrix, uncolored):
    def paint(color):
        return "" if uncolored else rgb(color) + " rg\n"

    tile = (paint((230, 150, 40)) + rect(0, 0, 8, 6)
            + paint((24, 42, 96)) + rect(6, 4, 14, 10))
    a, b, c, d, e, f = matrix
    # A pattern's matrix maps to the page's own space, whose y goes up.
    flipped = f"[{a} {-b} {c} {-d} {e} {HEIGHT - f}]"
    if uncolored:
        page = ("1 0 0 -1 0 64 cm /Stencil cs\n"
                + rgb((206, 68, 44)) + " /P scn\n" + rect(4, 4, 50, 60)
                + rgb((24, 142, 96)) + " /P scn\n" + rect(50, 4, 92, 60))
    else:
        page = "1 0 0 -1 0 64 cm /Pattern cs /P scn\n" + rect(4, 4, 92, 60)
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] /Contents 4 0 R "
        "/Resources << /ColorSpace << /Stencil [/Pattern /DeviceRGB] >> "
        "/Pattern << /P 5 0 R >> >> >>",
        f"<< /Length {len(page)} >>\nstream\n{page}endstream",
        f"<< /Type /Pattern /PatternType 1 /PaintType {2 if uncolored else 1} /TilingType 1 "
        f"/BBox [0 0 16 12] /XStep {x_step} /YStep {y_step} /Matrix {flipped} "
        f"/Resources << >> /Length {len(tile)} >>\nstream\n{tile}endstream",
    ]
    out, offsets = "%PDF-1.7\n", []
    for n, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{n} 0 obj\n{body}\nendobj\n"
    start = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n"
    out += "".join(f"{o:010} 00000 n \n" for o in offsets)
    return out + f"trailer << /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"


def main():
    ghostscript = sys.argv[1] if len(sys.argv) > 1 else "gs"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for name, case in CASES.items():
            source = os.path.join(work, "case.pdf")
            with open(source, "w") as f:
                f.write(pdf(*case))
            subprocess.run([ghostscript, "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE",
                            "-sDEVICE=png16m", "-r72",
                            f"-sOutputFile={os.path.join(here, name + '.png')}", source],
                           check=True)
            print(name)


if __name__ == "__main__":
    main()
