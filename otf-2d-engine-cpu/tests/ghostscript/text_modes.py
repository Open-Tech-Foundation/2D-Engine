#!/usr/bin/env python3
"""Renders text-render-mode references with Ghostscript (D-106).

One PDF page for each `Tr` 0 to 7: two glyphs, named by glyph ID, filled in
blue and stroked in red, then stripes, which modes 4 to 7 clip to the text.
`tests/text_mode.rs` builds the same scenes.

Run from this directory: `python3 text_modes.py [path-to-gs]`. The numbers
here and in `tests/text_mode.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 96, 64
FONT = "../../../otf-2d-engine-testing/fonts/NotoSansHebrew-Regular.ttf"
SIZE = 56
GLYPHS = [(10, 8), (13, 50)]  # glyph ID, x
BASELINE = 48


def rgb(color):
    return " ".join(f"{c / 255:.6f}" for c in color)


def pdf(mode, font):
    page = "q BT /F %d Tf %d Tr 2 w 1 j\n" % (SIZE, mode)
    page += rgb((24, 42, 96)) + " rg " + rgb((206, 68, 44)) + " RG\n"
    for glyph, x in GLYPHS:
        page += f"1 0 0 1 {x} {HEIGHT - BASELINE} Tm <{glyph:04x}> Tj\n"
    page += "ET\n" + rgb((230, 150, 40)) + " rg\n"
    for y in range(0, HEIGHT, 8):
        page += f"0 {HEIGHT - y - 4} {WIDTH} 4 re f\n"
    page += "Q\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 %d %d] /Contents 4 0 R "
        b"/Resources << /Font << /F 5 0 R >> >> >>" % (WIDTH, HEIGHT),
        b"<< /Length %d >>\nstream\n%s\nendstream" % (len(page), page.encode()),
        b"<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H "
        b"/DescendantFonts [6 0 R] >>",
        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test /CIDToGIDMap /Identity "
        b"/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> "
        b"/FontDescriptor 7 0 R >>",
        b"<< /Type /FontDescriptor /FontName /Test /Flags 4 /FontBBox [-1000 -1000 2000 2000] "
        b"/ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 8 0 R >>",
        b"<< /Length %d /Length1 %d >>\nstream\n%s\nendstream" % (len(font), len(font), font),
    ]
    out, offsets = b"%PDF-1.7\n", []
    for n, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (n, body)
    start = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % o for o in offsets)
    return out + (b"trailer << /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n"
                  % (len(objects) + 1, start))


def main():
    ghostscript = sys.argv[1] if len(sys.argv) > 1 else "gs"
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, FONT), "rb") as f:
        font = f.read()
    with tempfile.TemporaryDirectory() as work:
        for mode in range(8):
            source = os.path.join(work, "case.pdf")
            with open(source, "wb") as f:
                f.write(pdf(mode, font))
            target = os.path.join(here, f"text_mode_{mode}.png")
            subprocess.run([ghostscript, "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE",
                            "-sDEVICE=png16m", "-r72", "-dTextAlphaBits=4",
                            "-dGraphicsAlphaBits=4", f"-sOutputFile={target}", source],
                           check=True)
            print(target)


if __name__ == "__main__":
    main()
