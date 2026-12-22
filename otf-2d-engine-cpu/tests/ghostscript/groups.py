#!/usr/bin/env python3
"""Renders transparency-group references with Ghostscript (D-104).

Each case is a PDF page: four opaque bands, and over them one transparency
group with its own isolation, knockout, opacity and blend mode. Inside, a
plain fill, a translucent one, a fill that blends, and a nested group; every
edge on a whole pixel. `tests/groups.rs` builds the same scenes.

Run from this directory: `python3 groups.py [path-to-gs]`. The numbers here
and in `tests/groups.rs` must be kept the same.
"""
import os
import subprocess
import sys
import tempfile

WIDTH, HEIGHT = 96, 64
BANDS = [(255, 255, 255), (206, 68, 44), (24, 142, 96), (40, 60, 210)]
# name suffix: opacity, blend mode
OUTER = {"plain": (1, "Normal"), "faded_multiply": (0.7, "Multiply")}
CASES = [(i, k, outer) for i in (0, 1) for k in (0, 1) for outer in OUTER]


def rect(color, x0, y0, x1, y1):
    r, g, b = (c / 255 for c in color)
    return f"{r:.6f} {g:.6f} {b:.6f} rg {x0} {y0} {x1 - x0} {y1 - y0} re f\n"


def pdf(isolated, knockout, outer):
    alpha, blend = OUTER[outer]
    states = {"N": (1, "Normal"), "Half": (0.5, "Normal"), "Screen": (0.8, "Screen"),
              "Diff": (1, "Difference"), "Inner": (0.6, "Normal"), "Outer": (alpha, blend)}
    gs = " ".join(f"/{n} << /ca {a} /BM /{m} >>" for n, (a, m) in states.items())
    inner = (rect((250, 220, 90), 40, 26, 72, 46)
             + "/Diff gs " + rect((90, 200, 160), 56, 34, 88, 54))
    group = (rect((230, 180, 40), 8, 8, 56, 30)
             + "/Half gs " + rect((24, 42, 196), 20, 4, 68, 22)
             + "/Screen gs " + rect((200, 40, 120), 4, 16, 48, 44)
             + "/Inner gs /X2 Do\n")
    page = "1 0 0 -1 0 64 cm\n" + "".join(
        rect(c, i * 24, 0, i * 24 + 24, HEIGHT) for i, c in enumerate(BANDS)) + "/Outer gs /X1 Do\n"

    def form(body, i, k, resources):
        head = (f"/Type /XObject /Subtype /Form /BBox [0 0 {WIDTH} {HEIGHT}] "
                f"/Group << /S /Transparency /I {str(bool(i)).lower()} /K {str(bool(k)).lower()} >> "
                f"/Resources << /ExtGState << {gs} >> {resources} >>")
        return f"<< {head} /Length {len(body)} >>\nstream\n{body}endstream"

    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] /Contents 4 0 R "
        f"/Group << /S /Transparency /CS /DeviceRGB /I true >> "
        f"/Resources << /ExtGState << {gs} >> /XObject << /X1 5 0 R >> >> >>",
        f"<< /Length {len(page)} >>\nstream\n{page}endstream",
        form(group, isolated, knockout, "/XObject << /X2 6 0 R >>"),
        form(inner, 0, 0, ""),
    ]
    out, offsets = "%PDF-1.7\n", []
    for n, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{n} 0 obj\n{body}\nendobj\n"
    start = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n"
    out += "".join(f"{o:010} 00000 n \n" for o in offsets)
    return out + f"trailer << /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"


def name(isolated, knockout, outer):
    kind = {(0, 0): "plain", (1, 0): "isolated", (0, 1): "knockout",
            (1, 1): "isolated_knockout"}[isolated, knockout]
    return f"group_{kind}" + ("" if outer == "plain" else "_" + outer)


def main():
    ghostscript = sys.argv[1] if len(sys.argv) > 1 else "gs"
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as work:
        for case in CASES:
            source = os.path.join(work, "case.pdf")
            with open(source, "w") as f:
                f.write(pdf(*case))
            subprocess.run([ghostscript, "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE",
                            "-sDEVICE=png16m", "-r72",
                            f"-sOutputFile={os.path.join(here, name(*case) + '.png')}", source],
                           check=True)
            print(name(*case))


if __name__ == "__main__":
    main()
