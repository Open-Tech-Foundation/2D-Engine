# SVG corpus (M3 gate, D-88)

761 test files from [resvg](https://github.com/linebender/resvg)'s regression
suite, tag `v0.51.0`, directory `crates/resvg/tests/tests/`, kept under their
original paths. Copyright the Resvg Authors, licensed MIT (see
`LICENSE-MIT`) or Apache-2.0.

Only the categories that exercise what the engine draws at M3 are here —
shapes, fills, strokes, dashes, markers, opacity, linear and radial
gradients, structure, transforms and clip paths — and within them, files
using text, images, masks, filters, patterns, blend modes,
`shape-rendering` or `color-interpolation` were left out.

`tests/svg_corpus.rs` parses each file with `usvg`, draws the tree through
the engine and through `resvg`, and compares the two. `manifest.txt` records
each file's outcome; see that test for the comparison and how to re-record.
