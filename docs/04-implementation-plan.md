# 2D-Engine — Implementation Plan

**For:** autonomous coding agent
**Depends on:** Docs 01–03
**Read `docs/00-rules.md` before starting any task.**

No time estimates. No staffing. Work is ordered task units with machine-verifiable completion criteria. A task is done when its checks pass, not when it looks finished.

---

## 0. How to use this document

- Tasks execute **in listed order**. A task may not begin until every task it depends on has passing checks.
- Every task states **Done when** as commands that exit 0. If a criterion cannot be expressed as a command, it is not a criterion — it is a note.
- If a task cannot be completed as specified, **stop and report**. Do not substitute a simpler design.
- Do not skip ahead to make a later task easier. Ordering encodes hard constraints (SIMD, arena layout) that cannot be retrofitted.

---

## M0 — Repository & harness

### T0.1 Workspace skeleton
Create the crate layout from Doc 02 §1. Empty crates, correct dependency edges.

**Done when**
```
cargo build --workspace
cargo tree -p otf-2d-engine-scene | grep -qv wgpu
cargo tree -p otf-2d-engine-raster | grep -qv otf-2d-engine-cache
```

### T0.2 CI gates
Build matrix (x86-64, aarch64), clippy with `-D warnings`, `cargo fmt --check`, MSRV check, `no_std` check for `otf-2d-engine-geom`/`otf-2d-engine-color`/`otf-2d-engine-scene`.

**Done when** `tsr ci` and `tsr msrv` exit 0 (`ci/check.sh` until D-82; `no_std` until D-83).

### T0.3 Golden-image harness
Test runner that renders a scene twice — `bypass_caches: true` and `false` — and asserts byte equality, then compares against a stored reference PNG.

**Done when** harness runs with zero test cases registered and exits 0. It must fail loudly if a registered case diverges; verify with a deliberately corrupted fixture, then remove it.

### T0.4 Benchmark harness
Criterion-based. Records per-stage timings from `RenderStats`. Writes results to a tracked JSON file for regression comparison.

**Done when** `cargo bench` runs and emits the JSON with zero benchmarks registered.

---

## M1 — Foundations (no rendering)

### T1.1 `otf-2d-engine-geom`
Doc 02 §3. `Point`, `Vec2`, `Size`, `Rect`, `Affine`, `PathEl`, `PathBuilder`. `f64` public, arcs converted to cubics at build time. `rect` and `rounded_rect` as distinct primitives.

**Done when**
- Property tests: `affine.then(affine.inverse()) ≈ IDENTITY` over random inputs
- `Affine::max_scale` matches largest singular value computed independently
- `rounded_rect` output bounds equal input rect
- `no_std` build passes

### T1.2 `otf-2d-engine-color`
Doc 01 §7. Linear premultiplied `f32` model, `ColorSpace` enum, sRGB ⇄ linear conversion, premultiply/unpremultiply.

**Done when**
- Round-trip `srgb8 → linear → srgb8` is identity for all 256³ values *(exhaustive test, mark `#[ignore]` for normal runs)*
- Premultiply round-trip within 1 ULP for alpha > 0
- `no_std` build passes

### T1.3 Scene arena
Doc 02 §2. Structure-of-arrays buffers, `u32` handles, `reset()` retaining capacity. `NodeId`/`NodeHash` fields present but unused (Doc 03 §9). **`SceneUnit` field present and set at construction** — cannot be retrofitted, same category as the node fields.

**Done when**
- `static_assertions` proves `Scene: Send + Sync`
- Encode 1000-draw scene, `reset()`, re-encode: allocation count is 0 on the second pass *(use a counting allocator in tests)*
- Scene serialises to bytes and deserialises to an identical hash

### T1.4 `SceneBuilder` + validation
Doc 02 §5. All encode methods. Every `EncodeError` variant reachable and tested.

**Done when**
- One test per `EncodeError` variant, each asserting the specific error
- Fuzz target: random method call sequences never panic, always return `Ok` or a typed error
- No public method can produce a `Scene` that later panics in stage 2

### T1.5 Stage 2 — resolve
Doc 01 §4. Transform/clip collapse, culling, flat draw list output.

**Done when**
- Output contains no tree structure *(type-level: `ResolvedScene` has no recursive fields)*
- Nested transforms produce mathematically correct absolute affines *(property test against manual composition)*
- Draws fully outside the target are absent from output
- **Output is resolution-independent**: curves are still curves, no flattening tolerance applied *(assert `ResolvedScene` contains cubic/quad segments, not only lines)*. This is what the vector seam depends on — see Doc 01 §6

**M1 gate:** T1.1–T1.5 all green. The IR is now frozen for arena layout. Changing it after this point invalidates M2+. The one planned exception is D-77: the vector-interface additions (TV.6–TV.8), made before M3 builds further on the format.

---

## M2 — Rasterizer core

> **Binding constraint:** T2.3 and T2.4 must land in the same change. A scalar-only rasterizer is not an acceptable intermediate state (Doc 01 R1).

### T2.1 Stage 4 — binning
Sparse tile assignment. Tile geometry as **runtime parameters**, not constants (Q-01).

**Done when**
- Only touched tiles allocate *(assert allocation count scales with covered area, not surface area)*
- Tile height and wide-tile width are configurable; tests run at ≥2 configurations
- Segments within a tile are deterministically ordered *(same input → same order, 1000 runs)*

### T2.2 Stage 5 — strip generation
Analytic AA via signed-area accumulation. Alpha strips + solid runs.

**Done when**
- A full-surface opaque rect produces solid runs, not per-pixel alpha *(assert alpha-strip count is O(perimeter), not O(area))*
- Coverage sums to exact analytic area for axis-aligned and 45° edges, within 1/255
- No supersampling code path exists *(grep gate)*

### T2.3 Stage 6 — fine raster, scalar
Reference implementation. Correctness over speed.

### T2.4 Stage 6 — fine raster, SIMD
One target: NEON on aarch64, AVX2 or SSE4.2 on x86-64 (Q-02). Runtime dispatch. *(Superseded by D-124: one plain loop, vectorized by the compiler.)*

**Done when (T2.3 + T2.4 jointly)**
- SIMD output is **bit-identical** to scalar across the full golden corpus
- Both paths present in the same commit
- Runtime dispatch selects correctly and falls back on unsupported CPUs

### T2.5 Threaded dispatch
Caller-supplied pool. 2D-Engine spawns nothing (D-16).

**Done when**
- Output is identical at 1, 2, 4, 8 threads *(bit-equality across all four)*
- `threads: None` works and is single-threaded
- `grep -rn "thread::spawn\|rayon::" otf-2d-engine-*/src` returns nothing outside tests
- Throughput scales ≥3× from 1 to 4 threads on the fill benchmark

### T2.6 Solid fills end to end
`fill` with `Paint::Solid`, both fill rules, rectangular clip, `Pixmap` target, u8 pipeline.

**Done when**
- ≥20 golden-image cases registered and passing
- Reference-comparison test against an established renderer within stated tolerance
- Benchmark registered; baseline recorded in the tracked JSON

**M2 gate:** first pixels. Bit-equality invariants above are permanent — they run on every subsequent commit.

---

## M3 — Geometry & paint

### T3.1 Stage 3 — Euler-spiral flattening
Doc 01 §4. Not recursive midpoint subdivision.

**Done when**
- Max deviation from the true curve ≤ tolerance, verified by dense sampling over random Béziers
- Segment count is lower than recursive subdivision at equal tolerance *(comparative test, both implemented; delete the subdivision version after the test passes)*
- Tolerance derived from `Affine::max_scale`, not fixed

### T3.2 Stroke expansion
Offset curves, joins, caps. Not polyline approximation.

**Done when**
- Self-intersecting paths produce correct results *(golden cases)*
- Degenerate inputs handled without panic: zero-length segments, cusps, zero width, miter limit exceeded
- Fuzz target: random paths × random `StrokeStyle`, no panics, no non-finite output
- `grep -rn "polyline" otf-2d-engine-raster/src` returns nothing

### T3.3 Dashing
Path-to-path transform applied before expansion.

**Done when** dash application occurs in stage 3 and no dash logic exists in stages 5–6 *(grep gate)*.

### T3.4 Gradients
Linear and radial, all `Extend` modes, evaluated inline per span.

**Done when** no intermediate gradient buffer is allocated *(allocation-count test)*, and golden cases cover each extend mode.

### T3.5 Arbitrary path clipping
Mask-based.

**Done when** nested clips ≥4 deep produce correct intersection; rect clips still take the fast path *(assert via `RenderStats`)*.

### T3.6 Images
Nearest and bilinear sampling, for `draw_image` and for `Paint::Image` on fills and strokes. Pixels are the caller's, lent through `RenderParams::images` (D-84, D-85); sampling is evaluated inline per span, like gradients.

**Done when**
- Golden cases cover both samplers at identity, integer offset, 2× and 3× up, 0.5× down, non-uniform scale, 30° rotation and a skew; `draw_image` with alpha below 1; an image paint filling a star and stroking a path; images under a rect clip and under a 2-deep path clip; an image with transparent and half-transparent texels; and `Bgra8Premul` source pixels
- At identity and at an integer translation, both samplers reproduce the source bytes exactly in an `Rgba8Premul` target over a transparent base *(unit test)*
- Against `tiny-skia`'s pattern shader: edges pass the D-40 coverage tolerance, and opaque interior pixels match within 2 codes per channel *(reference test)*
- Scalar and AVX2 output stay bit-identical (I-5) and bypassed output byte-equal (I-6) across the new cases, through the existing corpus-wide gates
- Rendering an image scene again after warm-up allocates nothing (I-9), and no intermediate image buffer is allocated *(allocation-count test)*
- A missing `ImageRef`, a stride under `width × 4`, a buffer shorter than `stride × height` or a zero-sized image returns `RenderError` before any pixel is written, and the target is unchanged *(tests)*
- Random transforms — near-singular, scaled by 10⁶, and with samples on every image edge — never panic or read out of bounds *(property test; long run under `tsr test:exhaustive`)*
- `CpuBackend::capabilities().images` is `true`
- An image benchmark (a rotated 1024² image, bilinear, onto 1920×1080) is registered with its baseline recorded, and the existing benchmarks stay within the 5% gate

### T3.7 Layer stack
`push_layer`/`pop_layer`, `src-over`, group opacity. Layer buffers sized to resolved bounds, not full screen.

**Done when** a small layer on a 4K surface allocates proportional to the layer's bounds *(allocation-size assertion)*.

### T3.8 f32 pipeline + `Pipeline::Auto`
Settled as D-87.

**Done when** u8 and f32 outputs agree within tolerance across the golden corpus, and `Auto` selects u8 for opaque-sRGB scenes *(assert via `RenderStats`)*.

**M3 gate:** SVG test corpus renders correctly *(resvg's suite, D-88: `tests/svg_corpus.rs` against `tests/svg/manifest.txt`)*. Benchmark regression check passes against the M2 baseline.

---

## M4 — Text → **v1.0**

### T4.1 Outline extraction
Via `otf-fonts-core`, which wraps `skrifa` (Q-03, closed). Do not write a font parser. Fonts are lent per render, as images are (D-91).

**Done when**
- Every glyph of a TrueType, a CFF and a CFF2 test font matches `otf-fonts`' own outline exactly, in design units
- Variation values move a variable font's outlines and match `otf-fonts` at the same location, by `fvar` position (D-90)
- Too many or non-finite variation values are errors; damaged fonts are errors or empty outlines, never panics *(fuzzed)*
- Extracting outlines into a reused builder allocates nothing after warm-up *(assert via the counting allocator)*

### T4.2 Glyph rasterization to A8 atlas
Coverage only. Colour applied at blit time from the paint. How a run's glyphs reach stage 6 is D-92.

**Done when** one cached glyph renders correctly in ≥3 different colours without re-rasterization *(assert via `CacheStats`)*.

### T4.3 Glyph cache — Bet 3
Doc 03 §5 in full: `GlyphKey`, subpixel buckets, size quantisation, shelf packing, LRU, compaction, large-glyph bypass. Settled as D-93; the text benchmark corpus is `otf-2d-engine-bench/src/text.rs`.

**Done when**
- Hit rate ≥95% on the text benchmark corpus
- Atlas bytes never exceed budget over 10⁶ glyph draws *(soak test)*
- Compaction triggers and preserves correctness under forced fragmentation
- Glyphs above the size threshold bypass the atlas *(assert via `CacheStats`)*

### T4.4 Colour glyphs
COLRv1, separate RGBA atlas with its own budget. Settled as D-95; the colour data comes from otf-fonts-core 0.4's `paint_color` and `palette`.

**Done when**
- Every glyph of otf-fonts' `COLR` test font (each brush including sweep, transforms, glyph clips and clip boxes, composite modes, `PaintColrGlyph`, the foreground colour, variable paints, a COLRv0 glyph) renders to golden images at 1×, 2× and 3×, checked by eye
- Solid layers and gradients match the same shapes drawn as ordinary scene paths within 2 codes
- Each composite mode matches the W3C formulas on test pixels exactly (f32)
- Colour glyphs are cached in the RGBA atlas within `glyph_color_bytes`, and bypassing the cache changes no byte
- A damaged `COLR` (a cycle, a graph too deep) skips the glyph without panicking and leaves no partial paint
- No allocation after warm-up
- Palette 0 is used (choosing a palette is a later API addition)

### T4.5 Variable fonts, synthetic bold/oblique
Settled as D-94.

**Done when**
- Synthetic slant equals the outline sheared and filled as a path *(within the 2-code float rounding upright text already allows)*
- Synthetic bold widens a vertical stem by the requested amount within 1/8 px
- Both are part of the glyph cache key, and bypassing the cache changes no byte
- Zero values are byte-identical to no synthesis
- A variable font at several weights renders as otf-fonts' outlines at those weights

### T4.6 `draw_glyphs` end to end
**Done when** ≥15 text golden cases pass at 1×, 2×, 3× scale, and the text benchmark meets its recorded gate.

The cases are `otf-2d-engine-cpu/tests/text_golden.rs`; the benchmark is `text/page_1080p` and `text/page_uncached_1080p`, recorded with T4.3.

**M4 gate — v1.0.** Public API documented. Three example programs build and run.

---

## M5 — Tile caching → v1.1

### T5.1 Tile content hashing
### T5.2 Tile cache with LRU and budget
### T5.3 Damage computation from changed bounds
### T5.4 Scroll fast path
### T5.5 Adaptive policy (Doc 03 §7)

### T5.6 Chaos test
Random mutation sequences; incremental render compared against full re-render every frame.

**Done when**
- 10⁶ random mutations, zero divergence
- Steady-state UI trace rasterizes <10% of tiles *(assert via `RenderStats`)*
- Scroll trace performs zero full-surface rasterizations
- Adaptive policy disables caching on the animation trace *(assert via `CacheStats`)*
- 24-hour soak: budgets never exceeded

> **Blocker:** M5 requires recorded real scene traces. Synthetic scenes lack frame-to-frame coherence and will produce meaningless hit rates. Record traces during M4. If unavailable, **stop and report** — do not proceed against synthetic data.

---

## M6 — Structural sharing & effects → v1.2

### T6.1 Node cache — Bet 1 (Doc 03 §3)
### T6.2 Full Porter-Duff operators
### T6.3 Separable blend modes — done (D-103)
### T6.4 Blur and drop shadow — drop shadow done (D-110)
### T6.5 Conic and sweep gradients
**Done** (D-118): `Paint::ConicGradient`, checked against Chrome's `conic-gradient`.

### T6.6 Shaped text from `otf-fonts`
Shaping, fallback and bidi are `otf-fonts`' work (its phase F2), not a crate here (D-59). This task checks that what it produces renders correctly.

**Done when**
- Node cache hit rate ≥80% on a real consumer trace
- Encode time scales with changed nodes, not total nodes *(assert across trace with 1 vs 100 mutated nodes)*
- Glyph runs shaped by `otf-fonts` for Latin, Tamil, Devanagari, Arabic and CJK render correctly against reference output

> **Conditional:** T6.1 returns nothing unless a consumer supplies stable `NodeId`s. Verify before implementing; if no consumer does, skip and report.

---

## MV — Vector output interface

**TV.1, TV.2 and TV.6–TV.8 run now, after M1 and before T3.6 (D-77);** they change the scene format, so the sooner they land the less is built on the old one. **TV.5 waits for M3**, since it renders through the full raster path. Independent of M5/M6 — the milestone attaches at the stage-2 seam and touches no caching or rasterizer code.

2D-Engine writes no vector format (D-61). This milestone gives outside projects a public, stable way to read a scene, and a way to rasterize the parts their format cannot express. SVG output is `otf-svg`'s work; PDF output is `otf-pdf`'s.

### TV.1 Trait split
Separate `RasterBackend` and `VectorBackend` per Doc 02 §7. Refactor existing CPU backend onto `RasterBackend`.

**Done when** existing golden corpus passes unchanged after the refactor.

### TV.2 Vector read interface
`ResolvedScene` views, `DrawItem`, `PathView`, `ClipView`, `StrokeView`, `GlyphRunView`, `VectorParams`, `UnitRequired` — Doc 02 §7. Public and stable at 1.0 (Doc 02 §8).

**Done when**
- A `Logical`-unit scene returns `UnitRequired` from `physical_unit()`
- Round trip: a test reads every `DrawItem` from a resolved scene, rebuilds it through `SceneBuilder`, and the rebuilt scene resolves to an equal `ResolvedScene` — over the golden corpus and a proptest of random scenes
- Curves come out as `CubicTo`/`QuadTo`, strokes as styles, never flattened or expanded *(assert on items read)*
- Every `DrawItem` variant is reached by a test
- `#![deny(missing_docs)]` holds on the interface module; no arena buffer type appears in its public signatures *(grep gate)*

### ~~TV.3 SVG backend~~ — removed (D-61)
SVG output lives in `otf-svg` (closes Q-09).

### ~~TV.4 PDF backend~~ — removed (D-61)
PDF output lives in `otf-pdf` (closes Q-10).

### TV.5 Region rasterization
`Renderer::render_region`, `ScenePart`, `RegionParams` — Doc 02 §7. A helper for vector writers, not a fallback policy (D-62).

**Done when**
- `ScenePart::Items(0..n)` over the full extent at 1 pixel per unit is byte-identical to `Renderer::render` of the same scene
- `ScenePart::Layer(l)` is byte-identical to rendering a scene that contains only that layer
- A 1-inch square in `Point` and `Millimeter` scenes renders 300 × 300 pixels at `pixels_per_unit(300.0)`; `Logical` gives `None`
- A range that cuts a layer in half is a typed error, never a panic (I-8)
- I-6 holds: `bypass_caches` true and false are byte-equal

### TV.6 Source text on glyph runs
`SourceText` on `draw_glyphs`, the `text` and `clusters` buffers — Doc 02 §6, D-63.

**Done when**
- Text and clusters read back through `GlyphRunView` unchanged, including RTL runs whose cluster offsets decrease
- Each `InvalidSourceText` case is a test: wrong cluster count, offset past the text, offset inside a UTF-8 sequence
- A run with and without source text rasterizes byte-identically *(golden)*
- Reset-and-re-encode with source text allocates nothing (I-9)
- The builder fuzz target covers source text

### TV.7 Print colours and overprint
`Cmyk`, `ProcessColor`, `PaintColor`, `SceneBuilder::spot`, the `print_colors` buffer, `CmykConversion` — Doc 02 §4, D-64, D-67. `DrawOptions`, `OverprintMode` and the `*_with` draw methods — Doc 02 §5, D-76.

**Done when**
- Overprint reads back per draw as set, `None` by default, on fills, strokes and glyph runs; a scene with and without overprint rasterizes byte-identically
- CMYK values, spot names, tints and alternates read back through the interface bit-exact, in solids and gradient stops
- A spot renders byte-identically to its alternate drawn as a plain colour
- CMYK golden cases match the naive conversion; a caller table that encodes the naive formula renders byte-identically to no table, and an identity-shaped table is honoured over the default
- A malformed table (wrong grid size, non-finite entry) is a typed error before rendering (I-8)
- `spot` interns: the same name twice gives the same `SpotRef`
- `InvalidColor` is reachable for out-of-range tints and components

### TV.8 Content tags
`push_tag`/`pop_tag`, `ContentTag`, the `tags` buffer — Doc 02 §5, D-65.

**Done when**
- Tags read back as `BeginTag`/`EndTag`, nested as pushed
- `UnbalancedTag` (stray pop, tag crossing a layer) and `EmptyTag` are each a test
- `alt` and `lang` read back unchanged; a tag with only `alt` or `lang` is `EmptyTag` (they qualify a role or ID, they are not one)
- Dropping the builder with tags open closes them and `finish()` reports it (D-25)
- A scene with and without tags rasterizes byte-identically *(golden)*
- Changing only tags or source text changes no tile hash — checked once T5.1 exists (D-66)

---

## MP — Publishing

### TP.1 Publish geom, color and scene at 0.1.0
After TV.8 (D-78). Package metadata, a README per crate, a `release.toml` for the org `release` tool, version 0.1.0 across the workspace.

**Done when**
- `cargo publish --dry-run` passes for `otf-2d-engine-geom`, then `-color`, then `-scene`, each packaging only what it needs (no tests, benches or goldens)
- Every published crate has a README, a description, keywords and categories; `cargo doc` for each is warning-free
- The crates not being published carry `publish = false`
- The maintainer runs the release; nothing is published by an agent

### TP.2 Publish raster, cache, cpu and draw at 0.x
After TF.1's DA.1–DA.2 (D-78, amended). The same preparation as TP.1 for the renderer and the drawing API, which Typeset and PDF need from crates.io. First, `parse_color` in draw accepts CSS `oklab()` and `oklch()`, the notation of Tailwind v4's palette.

**Done when**
- `parse_color` reads `oklab()` and `oklch()` (numbers, percentages, angle units, `none`, alpha), each a test against reference values
- `cargo publish --dry-run` passes for `otf-2d-engine-raster`, then `-cache`, then `-cpu`, then `-draw`, each packaging only what it needs (no tests, benches or goldens)
- Each has a README, a description, keywords and categories; `cargo doc` for each is warning-free
- `otf-2d-engine-testing`, `-bench` and the `otf-2d-engine` facade keep `publish = false`
- The maintainer runs the release; nothing is published by an agent

---

## MF — Front-end crates

**Schedule against consumer demand; ES-Runtime is the first consumer.** Like MV, these build on the public API only and touch no rasterizer or caching code. See Doc 01 §1.1.

### TF.0 Remove `otf-2d-engine-text`
Shaping moved to `otf-fonts` (D-59).

**Done when**
- The workspace builds and `tsr ci` passes without the crate
- `scripts/check-invariants.sh` (then `ci/invariants.sh`) and the facade no longer name it
- Doc 02 §1 matches `Cargo.toml`

### TF.1 `otf-2d-engine-draw`
Drawing steps as plain data → one `Scene`. Designed in Doc 05, built in its phases DA.1–DA.6. Shapes, images and paints may start now (M3's strokes, gradients, clips, images and layers are done); the text box needs M4 and `otf-fonts` F3.

**Done when**
- Every step type has golden cases, including radius, gradient, opacity, rotation and blend
- A step list renders byte-identical to the same scene built by hand with `SceneBuilder`
- Text box goldens: wrapping, max lines with ellipsis, alignment, RTL, Tamil, and font fallback inside one box
- Invalid steps (NaN, negative sizes, empty text box width) are build errors, never panics (I-8)
- Steps are plain data: `Clone`, `PartialEq`, `Send + Sync`

### TF.2 `otf-2d-engine-canvas`
The Canvas 2D adapter. After TF.1 and M4; reuses TF.1's helpers. Canvas state lives in the adapter; the scenes it emits are immutable (Doc 01 §1.1).

**Done when**
- A recorded subset of the WPT Canvas 2D tests passes, with the pass rate tracked as a gate
- Reference charts from Chart.js render within the parity tolerance of a browser rendering
- `save`/`restore` and transform state never leak into the scene encoding *(grep gate: no state types in `-scene`)*

### TF.3 `otf-2d-engine-svg`
A scene → an SVG 1.1 string, the vector counterpart of `otf-pdf-write` (D-96). A front-end leaf over the public read interface; the core never depends on it.

**Done when**
- Paths (fill rule), strokes (dashes, caps, joins), solid colours, linear and radial gradients, clips, layers with opacity, transforms, images as `data:` URIs (PNG/JPEG bytes passed through) and glyph runs as outline paths are written; CMYK and spot inks fall back to sRGB
- Anything SVG 1.1 cannot express is an error, never dropped
- The same scene gives the same bytes; every value is escaped; no script, event attribute or external reference
- The golden corpora (geometry, layers, images, text, draw), written to SVG and rendered back through the CPU renderer, match within the parity tolerance
- Every document is well-formed XML; a proptest fuzz target over random scenes never panics
- A README, and ready to publish at 0.x (D-78)

---

## MD — Document-renderer support

**Schedule against consumer demand: `otf-pdf-render` (PDF repository) and `otf-svg`.** These are engine features that PDF and SVG rendering need and that no earlier task provides. Each is reached through `SceneBuilder`; none adds a stateful API.

### TD.1 Soft masks — done (D-109)
Luminosity and alpha masks from a subtree (PDF `SMask`, SVG `<mask>`). With `Backdrop::Target`, what a masked group is drawn on includes the target's own pixels (D-107).

### TD.2 Non-separable blend modes — done (D-103)
Hue, saturation, colour, luminosity. After T6.3.

### TD.3 Isolated and knockout groups — done (D-104)
PDF transparency group semantics on the layer stack.

### TD.4 Pattern paints — done (D-105)
PDF tiling patterns and SVG `<pattern>` (Doc 02 §4).

### TD.5 Mesh gradients
PDF shading types 4–7. Deferred in Doc 02 §4.

### TD.6 Text render modes — done (D-106)
PDF's `Tr` 0 to 7 on glyph runs, clips to text included (Doc 02 §6).

**Done when** (each task) golden cases match a reference renderer within the parity tolerance: pdfium or poppler for PDF constructs, resvg for SVG ones.

CMYK and spot colours are carried by the scene and converted when rasterizing (TV.7, D-64). Overprint is carried per draw and ignored when rasterizing (D-76); simulating it is Q-11.

---

## M7 — GPU backend → v2.0

### T7.1 `otf-2d-engine-gpu` on wgpu
### T7.2 Hybrid mode: stage 5 CPU, stage 6 GPU
### T7.3 Backend selection and CPU fallback
### T7.4 Optional surface-integration crate

**Done when** visual parity with CPU within stated tolerance — **not bit-exact** (D-14) — and a measurable win on the large-scene benchmark.

---

## M8 — Hardening

Ongoing, no gate. HDR, wide gamut completeness, wasm SIMD, conformance expansion, fuzzing at scale, API stabilisation to 1.0.

---

## Decision log

Settled. Do not relitigate; if a task appears to require violating one, **stop and report**.

| # | Decision | Rationale |
|---|---|---|
| D-01 | Build from scratch, not adopt `vello_cpu` | Org requirement |
| D-02 | Rust, ~~`no_std`-capable core~~ (superseded by D-83: `std` throughout) | Target requirement |
| D-03 | CPU-first, GPU at M7 | Determinism, testability, no driver surface |
| D-04 | Headless; caller owns window and event loop | Embeddability |
| D-05 | No font hinting | HiDPI universal; large legacy surface |
| D-06 | No subpixel RGB antialiasing | Breaks on rotation, transparency, OLED |
| D-07 | Glyph runs in, not strings | Consumer must shape before layout |
| D-08 | Linear premultiplied f32; u8 fast path | Wide gamut and HDR by construction |
| D-09 | Immutable scene, no stateful context | Enables off-thread encode, diffing, caching |
| D-10 | Sparse strips + analytic AA | Current state of the art |
| D-11 | Euler-spiral flattening | Fewer segments per error bound |
| D-12 | SIMD + threading designed in from M2 | Retrofit is a rewrite |
| D-13 | Innovate in caching, copy in rasterization | Caching failure costs a feature; rasterizer failure costs the project |
| D-14 | Visual CPU/GPU parity, not bit-exact | Bit-exact forfeits GPU advantage |
| D-15 | Own geometry types, no `kurbo`/`peniko` | Public API; must be stable |
| D-16 | Engine never spawns threads | Composability; wasm |
| D-17 | Two backend seams: vector after stage 2, raster after stage 4 | Flattening destroys what vector targets need |
| D-18 | Stage 2 output is resolution-independent | Prerequisite for D-17 |
| D-19 | `SceneUnit` on the scene; vector backends reject `Logical` | Guessing a physical unit produces silently wrong output on paper |
| D-20 | ~~Vector fidelity is partial, with rasterization fallback~~ **Superseded by D-62** | Blur and filters have no PDF equivalent; Skia and Cairo do the same |
| D-21 | `Scene` stores coordinates as `f64`; narrowing to `f32` happens in stage 2 | Doc 02 §2 and §3 contradicted each other. §3 carries the rationale — world coordinates are unbounded, a page can be 100k logical pixels tall — and D-17/D-18 depend on stage 2's input being device-independent. Costs 2× on `path_data` only |
| D-22 | The arena carries `path_verbs`, `strokes`, `dash_data` and `variations` buffers beyond the Doc 02 §2 sketch | `StrokeStyle`, `Dash` and `VariationsRef` are in the documented public API (Doc 02 §5, §6) and have nowhere else to live. Same SoA rules apply |
| D-23 | `StopsRef` and `VariationsRef` index run tables (`stop_runs`, `variation_runs`) rather than the data buffers directly | A handle that does not carry its own length forces the caller to pass the count alongside it, and a mismatched pair is a bounds error nothing can catch. The alternative — the builder keeping a side table — would allocate per frame and break I-9 |
| D-24 | `NodeScope` derefs to the builder instead of coexisting with it | Doc 03 §3's sketch is RAII (`hash on drop`) but its usage example keeps using `sb` while the scope is alive, which cannot borrow-check. Deref makes the scope *be* the builder for the subtree, keeping RAII and making an unbalanced node unrepresentable. The node hash itself stays `UNSET` until M6 defines what the cache hashes |
| D-25 | Dropping a `SceneBuilder` closes any layers still open; `finish()` reports that it had to | I-8 says a scene that encoded never panics downstream. An unbalanced layer stack reaching stage 6 is a panic or a leaked scratch buffer, and a consumer that unwound past its `pop_layer` cannot be relied on to clean up |
| D-26 | Stage 2 lives in `otf-2d-engine-scene`, not `otf-2d-engine-raster` | Doc 02 §1 assigns `-raster` stages 3–6, and Doc 01 §6 attaches vector backends after stage 2. Putting resolve in `-raster` would make a PDF backend depend on the rasterizer |
| D-27 | `Resolver` owns the buffers; `ResolvedScene<'a>` borrows them and the `Scene` | The output must not copy geometry — curves have to stay the arena's curves for the vector seam, and copying every path per frame would break I-9. Splitting the reusable storage from the borrowed view is what lets both hold |
| D-28 | Glyph runs and images resolve to `Rect::EVERYTHING` and are never culled in v1 | Glyph extents need outlines, which arrive with the glyph cache in M4; image extents live in the caller's registry. Culling either on a guessed em box risks dropping visible content, and a missing glyph is a worse failure than a draw that turns out to be off-screen. **Narrowed** by D-125: the CPU renderer measures them itself to size layers |
| D-29 | Strip coverage is `u8`, not `f32` | The T2.2 criterion is exactness within 1/255, and coverage is the fine loop's inner operand — `f32` would quadruple the hot buffer for precision the target cannot show. T3.8's `f32` pipeline is about colour, not coverage |
| D-30 | A constant span is emitted only for runs of 8 or more identical columns | A constant span costs `rows` bytes at any width, but committing one mid-edge also ends the per-pixel span either side, and a strip record costs more than a few alpha bytes. The interiors this exists to catch are hundreds of columns wide |
| D-31 | The u8 pipeline decodes, blends in linear light, and re-encodes (a scene may declare sRGB compositing instead: D-100) | Doc 01 §7 makes linear-light the model and u8 an optimisation that must land "within tolerance of the f32 path". Compositing sRGB bytes directly is tens of codes away from that on any antialiased edge — half-covered black on white is 128 rather than 188 — so the fast path saves storage, bandwidth and float arithmetic, not the transfer function |
| D-32 | A target byte is the sRGB encoding of the *premultiplied* linear value; alpha is linear | It makes decode → blend → encode exact, so an untouched pixel comes back bit-identical. For an opaque pixel — what the u8 fast path exists for — it coincides with every other premultiplied convention |
| D-33 | The stage 6 blend is entirely integer, with every transfer function a table lookup | I-5 demands bit-identity, not tolerance. Integer fixed point has nothing to round differently: no float rounding mode, no reciprocal estimate, no FMA contraction. Bit-identity becomes structural rather than measured, and a grep gate keeps FMA and `rcp`/`rsqrt` out of the crate |
| D-34 | The pool trait hands over byte chunks, not indices | "Run this closure for `0..n`" cannot give a worker exclusive access to part of the target without a per-frame allocation or unsafe aliasing. Handing over the buffer and a chunk size lets the pool split it with `chunks_mut` — safe, allocation-free, and exactly the shape `par_chunks_mut` already wants |
| D-35 | Bands are the unit of parallelism | A band is a run of whole scanlines written by exactly one worker, so nothing is shared and the output cannot depend on the schedule. Bit equality across thread counts is structural, not a property tested into existence |
| D-36 | A constant-coverage span wider than 96 pixels collapses into a byte-to-byte map | The blend is then a pure function of the destination byte, so the transfer functions leave the per-pixel loop entirely. Measured on a Skylake-class core: a full-HD translucent fill went from 3.24 to 2.98 ns/pixel scalar, and — because both kernels take this branch — it removed a 2.4× AVX2 regression on the dominant case |
| D-37 | The AVX2 kernel is kept and selected despite losing on the per-pixel-coverage path | Measured 9.19 vs 4.93 ns/pixel there: it is gather-bound, and `vpgatherdd` on Skylake is no faster than scalar loads. That path is O(perimeter) after D-36, a few percent of a frame, so selecting AVX2 is net neutral to positive. The real fix is an arithmetic transfer function rather than a table, which is future work — not a reason to ship untested dead code |
| D-38 | Rectangular clipping is done by clipping the *segments*, not by masking pixels | Clamping a segment's `x` to the rect and truncating its `y` preserves winding exactly, so the clip's own edges antialias for free and stage 6 needs no notion of clipping at all. Non-rectangular clips still need a mask, which is T3.5 |
| D-39 | Stage 3 in M2 is uniform-step subdivision, explicitly disposable | Doc 01 §4 requires Euler-spiral flattening, which is T3.1 — and T3.1's own criterion is a comparison against recursive subdivision, then deleting it. This is that comparison's other half. Making a throwaway fast would only make the comparison flattering |
| D-40 | The reference comparison converts both renders back to *coverage* before comparing | `tiny-skia` composites in sRGB byte space and 2D-Engine in linear light (D-31), so comparing bytes would measure that deliberate difference rather than the geometry. Coverage is what the two rasterizers should agree on, and they do: mean difference 0.0006–0.0018, areas within 0.35% |
| D-41 | Stage 6 dispatches only the bands its strips reach | Walking every band of the surface per draw makes a frame cost `draws × surface height`. Measured: 960 small rounded rects at 1080p went from 41.2 ms to 37.8 ms |
| D-42 | The Euler integral is a truncated power series with compile-time rational coefficients, not a lookup table or a runtime-built table | The series in `k0²` and `k1` has coefficients `i^(2p+q)·C(2p+q,q)/((2p+q)!·2^(2p+3q)·(2p+2q+1))`, all exactly representable, so a `const fn` builds the whole table at compile time — no initialisation, no `OnceLock`, nothing to make I-9 (zero allocation in the steady state) awkward. The truncation order is chosen per call from the total turn `0.5|k0| + 0.125|k1|`: 6 terms below 0.065 rising to 16 at 1.01. Checked against Simpson quadrature to better than 1e-9 across the whole reachable domain, and the adaptive order against the full order to the same bound |
| D-43 | A cubic is split at the roots of `cross(C', C'')` before any spiral is fitted | An Euler spiral has curvature linear in arc length, so it has no inflection and no cusp in its interior; asking one to cover a curve that does means the fit error never comes down and the halving runs to the depth limit. `cross(C', C'')` is a quadratic, so its roots are exact and cost three samples. Found by dense-sampling failures in the prototype, not by reasoning ahead |
| D-44 | Chord density is `max(A√\|k\|, B\|k\|, C)` — three terms, not just the error term | `A√\|k\|` is the deviation bound and alone is correct only asymptotically. `B\|k\|` caps the turn per chord at 1 radian, without which a tight arc gets a chord whose *midpoint* is fine but whose direction is not, which stage 4 then bins badly. `C = ∛(L\|k1\|/125·tol)` covers a spiral whose curvature varies fast enough that a local error model under-counts. All three have closed-form antiderivatives and closed-form inverses, so placing `n` chords is a walk, not a search |
| D-45 | The fit error is read as a graph over the chord, not by projecting onto the curve | Comparing spiral and cubic at equal parameter overstates the error by whatever the two parameterisations disagree about, which for a fitted spiral is most of it. Projecting each sample onto the cubic fixes that but costs a quadratic solve and a Newton on the distance, and the estimator is the hot spot of the whole stage. Since the caller has already cut at every inflection and capped the end angles, both curves run one way along their shared chord — so the point to compare against is the one directly across, found by two Newton steps on a *scalar*. Measured against dense sampling the estimate reads at most a quarter low, which is what `FIT_SAFETY` covers |
| D-46 | Chord placement is measured after the fact rather than budgeted for | The density is a sagitta model: short by up to a tenth on one spiral where the turn per chord is large, and without limit where a chord spans several spirals of very uneven curvature. Holding a fixed share of the tolerance back against both costs segments on every curve for a shortfall almost none of them have — 6% measured. So `chord_deviation` reads what the chords actually did and a run that misses is cut more finely. Inside a single spiral the curvature is monotone, so only the two end chords need reading and the check costs no walk at all |
| D-47 | The recursive-subdivision reference is kept as test-only code rather than deleted | T3.1's criterion is that Euler-spiral flattening uses measurably fewer segments than recursive subdivision. Deleting the thing being measured turns a standing assertion into a one-off claim in a commit message. It lives in `tests/flatten.rs`, so it ships in nothing, and the comparison re-runs on every commit: 9343 segments against 10895 over 400 random cubics |
| D-48 | The `k1` equation is solved by reverting it into a series, not by searching | `dth/2 − k1/8 + arg I(k0, k1) = 0` inverts directly: `arg I` is odd in `k1` and even in `k0`, so the whole left side reverts to `k1 = a₁(k0²)·T + a₃(k0²)·T³ + a₅(k0²)·T⁵` with `T = dth/2` and every coefficient an exact rational from the same expansion the `COEF` table comes from. It lands within `1e-5`, and differentiating it gives the Newton slope for free — so the fit costs two evaluations of the integral instead of four evaluations of the integral *and* its derivative, and the derivative half of the series is not needed at all. Derived here from scratch; it reproduces every constant in `kurbo`'s published polynomial, which is the check that the derivation is right |
| D-49 | A piece that doubles back over its own chord is refused, not measured | The graph reading in D-45 assumes the cubic runs one way along the chord. A piece that does not has two points across from the same place, and the search finds whichever is nearer — so a curve can loop a whole pixel out and back while every sample reads clean. The along-chord speed is a quadratic whose coefficients the estimator already has, so the check is its roots. Found by the deviation test, which had one such curve in 1800 and was 6.6% over the tolerance on it |
| D-50 | Splitting is *priced*, not triggered by a fixed share of the tolerance | A fit that spends more than its share is not wrong — the chord placement is told what is left and stays inside the budget either way — it is only more segments than a tighter fit would need. So the question is what a split is worth, and that is a number this stage can read directly: the density integral *is* the segment count, and halving cannot do better than drive the fit error to nothing. Split when that is worth a tenth of the piece's own count. A quarter of a large circle is what makes it matter — no spiral matches that cubic to a tenth of a pixel, because the cubic is not a circular arc and the gap grows with the radius — and a fixed share tore every one of them into four, at three extra fits apiece, to save 2.6% of the segments. Measured: 5.2 ms to 1.0 ms on 256 circles at 1080p |
| D-51 | An arc — `k1 = 0` — takes a closed form, not the series | `I(k0, 0)` is `sin(k0/2)/(k0/2)`, and the `k1⁰` column of the table is exactly that function's series, so it is one Horner pass down a single column: 24 ns to 6 ns, and the point evaluation under every chord from 34 ns to 17 ns. Circles, rounded corners and most glyph curves are all `k1 = 0` exactly, because a symmetric fit has `dth = 0` and D-48's series is odd in `dth` |
| D-52 | Strokes are expanded by fitting Euler spirals to the *parallel curve* of the centre line's spirals | The parallel curve of an Euler spiral keeps its tangent direction, runs its arc length at `1 − r·κ`, and has curvature `κ/(1 − r·κ)` — all closed forms in a curvature that is linear by construction, so where it turns over is the root of a linear function. That makes the same fit-and-halve stage 3 runs over a cubic run over the offset, and the same chord placement finish it. The alternative — approximating each offset with cubics and flattening those — adds a third error term nobody measures, and thick polylines are ruled out by Doc 01 §4 |
| D-53 | Where `1 − r·κ` turns negative the parallel curve is dropped, and the corner its neighbours make is emitted instead | Past the centre of curvature the pen has already swept that ground from the other side of the bend, so the curve there is inside the stroke, not its edge. Following it leaves a hole where two windings cancel: a ring stroked wider than twice its radius came out with its middle punched out. Dropping it and crossing the neighbouring tangent lines is also what the shape actually is — erode a rounded rectangle by more than its corner radius and the corner comes back square. A closed side of which no part is an edge is not emitted at all |
| D-54 | A join is emitted at every corner on both sides, and the fill rule sorts it out | Outside a bend the join is the shape the stroke has; inside it is a small loop the two parallel curves have already covered, and non-zero winding counts covered ground once either way. Deciding which side is outside costs a branch per corner to save geometry the fill does not charge for |
| D-55 | A closed subpath becomes two contours, an open one a single contour closed by its caps | It is the same construction either way — the left side of the path as it runs, and the left side of it run backwards — and reversing an Euler spiral is exact (`k0` negates, `k1` does not, and `I` is even in `k0`), so there is one code path for both sides and no second offset routine. The pair is filled non-zero, which is the only rule that describes it |
| D-56 | Strokes are expanded in path coordinates and transformed on the way out | A stroke is the shape a pen sweeps along the path, so the pen is carried by the transform with everything else: a path scaled twice over is stroked twice as thick, and one scaled unevenly is stroked by an ellipse. It is what SVG and CSS mean by a stroke, and it falls out of expanding before transforming rather than after |
| D-57 | A cubic whose two ends are the same point is halved, not dropped | It has no chord for a spiral to be fitted to, and the old code read that as nothing to draw — but a cubic that closes on itself is a loop, and the loop is the shape. Halving finds the two halves that do have chords. Found by a stroked lemniscate coming out as a dot; it was dropping filled loops too |
| D-58 | Higher-level drawing APIs are optional front-end crates in this repository (`otf-2d-engine-draw`, `otf-2d-engine-canvas`), built on the public `SceneBuilder` | 2D-Engine is the ecosystem's generic drawing home. Front-ends give consumers convenience without moving the core boundary (R4); the core never depends on them, and I-3 holds because the Canvas adapter keeps its own state. Signed off 2026-12-01 |
| D-59 | Shaping, bidi, fallback and font matching come from the sibling project `otf-fonts`, which replaces the planned `otf-2d-engine-text` | PDF creation, PDF text extraction and Pixels need fonts without a renderer; a crate here would force them to depend on 2D-Engine. One font stack, over Fontations and HarfRust, serves every project |
| D-60 | Renderers for document formats (PDF, SVG) live in their format's project and build scenes through the public API | They need that format's parser and hostile-input handling. 2D-Engine depending on otf-pdf, or carrying an XML/CSS parser, would break Doc 01 §1. What they need from the engine is milestone MD |
| D-61 | 2D-Engine writes no vector format. TV.1–TV.2 become a public, stable read interface over the resolved scene; SVG output lives in `otf-svg` and PDF output in `otf-pdf`. TV.3 and TV.4 are dropped. Closes Q-09 and Q-10 | One writer per format in the ecosystem. A PDF writer needs objects, compression (`otf-compress`) and font subsetting (`otf-fonts`); depending on them would break Doc 01 §1. Signed off 2026-12-02 |
| D-62 | Which constructs fall back to an image is the vector writer's decision; the engine offers region rasterization (TV.5) as a helper | Only the writer knows its target — SVG has filters PDF lacks. Supersedes D-20's fallback inside the engine. Signed off 2026-12-02 |
| D-63 | A glyph run may carry its source text and per-glyph cluster offsets, carried to vector writers and never read by the raster path | PDF needs it for searchable, copyable text, and the cluster map exists only at shaping time. This refines D-07 and "strings in the renderer API": strings the renderer would interpret stay out; strings it only carries are allowed. New arena buffers, as D-22; existing ones unchanged. Signed off 2026-12-02 |
| D-64 | CMYK and spot colours are scene data. The raster path converts them when it evaluates a paint; the vector interface returns them unchanged. A spot carries its alternate already evaluated at its tint | Converting before the scene loses the separations a print PDF must keep. Tint transforms are PDF functions — evaluating them is the producer's work, not the engine's. Settles the colour half of Q-11. Signed off 2026-12-02 |
| D-65 | Content tags (role and/or ID) via `push_tag`/`pop_tag`, nesting strictly with layers, never drawn | Tagged, accessible PDF needs structure roles; SVG keeps element IDs. Strict nesting maps onto PDF marked content, which cannot cross a transparency group, and onto SVG `<g>`. Signed off 2026-12-02 |
| D-66 | Carried-only data (source text, tags) is in the node hash and out of the tile hash | Vector writers read it from reused subtrees, so node reuse must see it; it changes no pixel, so editing it alone must rasterize nothing |
| D-67 | CMYK converts to sRGB by the naive formula (`r = (1−c)(1−k)`, likewise g, b) unless the caller supplies a 4-D lookup table on `RenderParams` | Correct print proofing needs the output-intent ICC profile, but a colour-management module is a large dependency the engine need not carry: `otf-pdf` can build the table from the profile and the engine only interpolates. Closes Q-12. Signed off 2026-12-02 |
| D-68 | Content tags also carry optional alternate text and language | PDF/UA requires alternate text on figures and a language where it differs from the document's; without them a tagged PDF is tagged but not accessible. SVG maps them to `<title>` and `xml:lang`. Signed off 2026-12-02 |
| D-69 | Dashing cuts the fitted centre line by arc length, and a subpath whose dashes would cost more than `MAX_DASH_VERTICES` (2²² outline vertices) is stroked solid | Dashing on the Euler spirals stage 3 already has is exact — arc length is native to them and a piece of one is another (`EulerSeg::subsegment`), so no refit. The budget is on output, not dash count: a solid stroke's outline grows with the path, a dashed one with the pattern, and one-unit dashes with thousand-wide round caps asked the fuzzer for an 8 GB allocation while well under a million-element cap. Solid is what a pattern too fine to afford looks like, and the bound keeps one draw from failing a scene that encoded (I-8). Patterns SVG and Canvas 2D reject — empty, a negative or non-finite length, nothing with length — also stroke solid, as they do there |
| D-70 | `Flattener` holds its `Stroker` behind a `Box` | Fills never touch the stroker, yet its inline size reached them: 88 bytes more of it, even padding nothing reads, cost curved fills 11%, measured side by side. The exact micro-architectural cause was not isolated (`perf` unavailable); the fix does not depend on it, because behind a pointer the flattener's size no longer moves with the stroke state. Declaration order cannot do this — Rust reorders fields. One allocation at construction, one pointer hop per stroke |
| D-71 | Gradient stops interpolate in gamma-encoded sRGB, premultiplied; the result is rounded to the target byte and then composited in linear light | It is what CSS, Canvas 2D, SVG and a PDF DeviceRGB shading do, so a gradient matches the document that described it. Premultiplied so a stop fading to transparent leaves no grey or tinted fringe. The interpolation space belongs to the paint and the blend to the pipeline (D-31); linear-light interpolation can become a per-paint option later without changing either |
| D-72 | Gradients have one scalar kernel, run for every `Simd` choice | I-5 holds by construction rather than by test. A gradient pixel costs an f64 evaluation and a stop lookup, not the blend, so vectorising the blend alone would buy little; a SIMD gradient kernel is an optimisation for later, measured against this one |
| D-73 | A path clip is a coverage mask filled non-zero, applied to each draw under it | The scene's `push_layer` carries no clip rule, and non-zero is the default of SVG, Canvas 2D and PDF's `W`; an even-odd clip (PDF `W*`, SVG `clip-rule`) needs a rule on the API and is not in it yet. Masks are rasterized by stages 3–5 like any fill, so a clip edge antialiases exactly as a filled edge does, and nested clips multiply. Applied per draw, overlapping draws can show a faint seam along an antialiased clip edge (each is clipped separately); clipping a layer as a whole, after its draws composite, is T3.7's |
| D-74 | `ResolvedClip` keeps `exact` — the rect clips alone — beside `rect`, which also intersects mask bounds | A mask's bounds are a box around its path, and the path's extreme edge lies on that box: cutting geometry there and applying the mask too halves the edge's coverage twice. A masked draw and its mask paths are cut to `exact`, and to the mask bounds only on whole pixels, where a cut changes no coverage, so every edge applies once. Checked: a rectangle drawn as a path clip matches the same rect clip to the byte |
| D-75 | `CpuRenderer` holds its `CoverageMask` behind a `Box` | The D-70 effect again: inline, the mask's 64 bytes cost `fill/rounded_rects_1080p` 7.5% (39.2 → 42.1 ms, reproduced, same machine), though unclipped draws never touch it; boxed, 39.2 ms. Cold, rarely used state in the renderer goes behind a pointer until the layout sensitivity is understood |
| D-76 | Overprint is per-draw scene data: `DrawOptions::overprint: Option<OverprintMode>` on fills, strokes and glyph runs, `Standard` (PDF `OPM 0`) or `Nonzero` (`OPM 1`). Carried through resolve and the read interface, ignored by every rasterizer | Overprint is graphics state in PDF, not a colour property, so it sits on the draw — one flag suffices because a draw is either a fill or a stroke, PDF's `op` or `OP`. I-3 rules out builder state, so it arrives as an argument: `fill_with`, `stroke_with` and `draw_glyphs_with` take `DrawOptions`, and the plain methods pass the default. Stored in the draw tag's flag bits; no record changes. Simulating it when rasterizing stays Q-11. Signed off 2026-12-02 |
| D-77 | TV.1, TV.2 and TV.6–TV.8 run now, after M1 and before T3.6; TV.5 waits for M3 | They change the scene format, which M2 onward builds on, and need nothing past M1 — the earlier they land, the less is built on the old format. `otf-pdf` needs them for searchable text, print and tagged PDF. Signed off 2026-12-02 |
| D-78 | `otf-2d-engine-geom`, `-color` and `-scene` are published to crates.io at 0.1.0 (TP.1), after TV.8, through the org `release` tool. *Amended 2026-12-15:* `-raster`, `-cache`, `-cpu` and `-draw` are published at 0.x too (TP.2), and `-svg` with them once TF.3 is done (D-96). `otf-2d-engine-testing`, `-bench` and the `otf-2d-engine` facade stay unpublished | `otf-pdf` depends on them to read scenes. 0.x makes no stability promise yet (Doc 02 §8 binds at 1.0), and publishing after TV.6–TV.8 means the first published format already has source text, print colours and tags. The maintainer runs the release; publishing is not an agent step. Signed off 2026-12-02. The amendment: Typeset and PDF need the renderer and the drawing API from crates.io; 0.x still carries no stability promise, and Doc 02 §8 still binds only at 1.0 |
| D-79 | `rust-version` is 1.98.1, the org-wide MSRV (PDF D36) | One MSRV across the ecosystem so no project breaks another's MSRV build; 1.93 was below what `otf-pdf` builds with anyway. Raised together with the other projects |
| D-80 | Content tags are `BeginTag`/`EndTag` entries in the draw stream with their strings in `content_tags`; stage 2 lists them in `ResolvedScene::tags()` apart from the draws; the builder bounds nesting at `MAX_TAG_DEPTH` = 256 | In the stream, tags keep their exact place among draws and layers, which is what a writer's structure tree needs. Apart from the resolved draws, the rasterizer's loop never sees one, so tags cost no raster work (D-66) and a CI gate can enforce that it never reads them. A fixed bound keeps the builder allocation-free (I-9), as `MAX_LAYER_DEPTH` does for layers. `CpuRenderer` boxes its `Resolver`, since the added tag lists, held inline, cost small fills 3% (as D-75) |
| D-81 | `RasterBackend` attaches after stage 2, not stage 4: `rasterize(resolved, target, params)`, plus `capabilities()` and `memory_usage()`. A generic `Renderer<B>` in `otf-2d-engine-raster` owns stage 2 and runs it before the backend; `RenderParams`, `RenderStats`, `RenderError` and `Pipeline` move there as the types every backend shares, and `CpuRenderer` is `Renderer<CpuBackend>` | The CPU backend runs stages 3–6 per draw, so no frame-wide `TileBins` exists to hand over; inventing one now would restructure the pipeline under TV.1's "goldens unchanged" check. Frame-level binning is due anyway — threaded dispatch per draw costs more than it saves on many-draw scenes, and M5's tile cache needs whole-frame bins — and the seam moves to stage 4 with it. The alias keeps every caller compiling |
| D-82 | Benchmarks run locally only; CI runs the checks that are the same on any machine, as `tsr` tasks from `tasks.toml` like the sibling projects | The baseline is recorded on a known machine, and a shared CI runner differs in CPU and neighbours, so a timing gate there failed or passed by the runner, not by the code. Locally the gate still blocks a regression, measured on a quiet machine with an A/B when close. One task file means what CI runs and what a contributor runs cannot drift; it replaces `ci/check.sh`. CI keeps the siblings' jobs plus `no_std`; `cross`, `package`, the exhaustive suites and benchmarks are local |
| D-83 | Shipped crates take no third-party dependency unless it comes from a top-tier provider and writing it would be a project of its own — the organisation's rule, as in `otf-compress`. Every crate uses `std`; `no_std` support is dropped. `bytemuck`, `smallvec` and `rustc-hash` are replaced by our own code, and `libm` goes with `no_std` | Every consumer runs on an operating system, `wasm32` included, so `no_std` served no one and needed `libm` for float maths. What the three crates did here is small: field-by-field little-endian encoding of plain records, a fixed-capacity inline array, and the FxHash function. Owning it removes six proc-macro build dependencies and every `unsafe` block outside the AVX2 kernel from the graph. Supersedes the `no_std` part of D-02 |
| D-84 | Image decoding and encoding are never part of the engine, now or after 1.0: they belong to `otf-pixels`. The engine draws pixels the caller has already decoded, lent through the image source in `RenderParams` (T3.6), and vector writers embed the caller's originals | `otf-pixels` already decodes PNG, JPEG, WebP, AVIF, JPEG XL, TIFF and GIF; a second set of decoders here would duplicate it. Doc 01 §1 already gives decoding to the consumer; the post-1.0 list contradicted it |
| D-85 | Images reach the rasterizer through `RenderParams::images: Option<&dyn ImageSource>`, which lends an `ImageView { width, height, stride, format, pixels: &[u8] }` for an `ImageRef` in one of the engine's `PixelFormat`s: 8-bit, premultiplied, gamma-encoded sRGB. Texel `(i, j)` covers `[i, i+1) × [j, j+1)` in image space; each device pixel centre is mapped back through the inverse transform and sampled there. Bilinear filters the premultiplied, gamma-encoded bytes, as D-71 interpolates gradient stops, and the result composites in linear light (D-31). The image covers exactly `[0, w] × [0, h]`, with analytic AA on that edge: `draw_image` draws nothing outside it, an image paint is transparent outside it, and bilinear clamps to the edge texel inside it. A missing or malformed image is a `RenderError`, checked before anything is drawn. Signed off 2026-12-08. Settled while implementing: "premultiplied sRGB" is the target's own convention (`PixelFormat`: each byte the sRGB encoding of the premultiplied linear value), which for an opaque pixel is every convention; an image paint's boundary is decided at the pixel centre, since the shape it fills, not the image, owns the antialiased edge; and `SceneBuilder::intern_transform` names a paint's placement | Premultiplied sRGB bytes are what `otf-pixels` decodes to and what browsers filter, so an image matches the document that placed it, as D-71 does for gradients; the formats are the ones the engine already writes, so no conversion table is new. The unit square is how Canvas `drawImage`, SVG `<image>` and a PDF image XObject place an image, and clamping inside it leaves no dark fringe at the border. Checking before drawing keeps I-8's whole-or-nothing output. A trait rather than a slice lets a caller lend pixels from whatever registry it keeps, `otf-pixels` tiles included |
| D-86 | A layer at full opacity, source-over, needs no buffer: its draws go straight to the destination. A layer with group opacity draws into a buffer in the target's own 8-bit format, sized to its resolved bounds in whole pixels and cut to the surface, and composites down with its alpha when it closes; a layer faded to nothing, or with nothing visible inside, is skipped with its contents. Path clips stay per draw inside a buffered layer as outside one (D-73). One buffer per nesting depth is kept across frames. Signed off 2026-12-08 | Source-over at full opacity composites exactly as its draws would alone, and every clip in a UI scene is such a layer, so clips stay as cheap as they were and no golden moves. The target's format lets every stage 6 kernel draw into a buffer unchanged, at the cost of one more rounding to a byte at composite; precision belongs to the f32 pipeline (T3.8). Keeping clips per draw makes a buffered layer behave as an unbuffered one does, seams included. Draws inside a buffer are moved by its whole-pixel origin once, before stage 3, so nothing below stage 2 knows about layers |
| D-87 | The `f32` pipeline (T3.8) works in linear light with sRGB primaries, premultiplied and **unclamped** (extended sRGB, as scRGB): a Display P3 or Rec.2020 colour outside sRGB keeps its components outside `0..=1`, and only encoding to 8 bits clamps. It writes a new `PixelFormat::Rgba32FPremul` target (four native-endian `f32`s, 16 bytes a pixel) directly, and an 8-bit target through a float working buffer, kept across frames, encoded once at the end as D-32 bytes. Its layers buffer in float. Gradients interpolate the same encoded, premultiplied stops as D-71 but without rounding to a byte; images sample the same bytes as D-85, decoded without a fixed-point step. `Pipeline::Auto` runs `F32` when the target is float or any colour the scene draws with — a paint, a gradient stop, the base colour, a CMYK table's output space when the scene has print colours — is Display P3 or Rec.2020; everything else, translucency and layers included, runs `U8`. `RenderStats::pipeline` says which ran. `U8` into a float target is `RenderError::PipelineTarget`, before any pixel is written; a float pixmap is not an image (`ImageError::FloatFormat`, D-85 images are 8-bit). Stage 6 in `f32` is one scalar implementation for every `Simd` choice (I-5), no fused multiply-add. Across the golden corpus the two pipelines agree within 1 code per channel, and the test helpers check it on every golden render. | Wide gamut and HDR need values beyond `0..=1`, and scRGB-style extended sRGB keeps one working space with no new parameter; rendering `f32` into 8-bit targets lets `Auto` choose per scene whatever the caller's target. Leaving translucent sRGB scenes on `u8` keeps UI frames on the fast path. | Signed off 2026-12-08 |
| D-88 | The M3 gate's "SVG test corpus" is **resvg's own test suite** (v0.51.0, MIT): the 761 files under `shapes`, `painting`, `paint-servers` (gradients), `structure` and `masking/{clip,clipPath,clip-rule}` that use nothing outside M3 — no text, images, masks, filters, patterns or blend modes — copied into `otf-2d-engine-cpu/tests/svg/` with resvg's licence. `usvg` parses each file once; `resvg` renders the reference and a test-only converter turns the *same* tree into a `Scene`, so the comparison is of rasterization alone. Both draw onto transparency and are compared unpremultiplied: interior pixels within 2 codes of alpha and 3 of colour (colour only where both are at least half opaque), edge pixels — any change in their 3×3 neighbourhood — within 48 codes of alpha, with at most 2% of them (and never more than 4 pixels' worth below that) beyond. A file passes against resvg at 1× **or** at 4× supersampled: the 4× reference takes away what tiny-skia does differently by design at 1× (hairline strokes under a pixel, coarser flattening, dashes measured along chords) and the conflation both renderers share. Both pipelines, `U8` and `F32`, must pass. `tests/svg/manifest.txt` records every file: `pass`, `unsupported: <feature>` (not drawn at M3: even-odd clips (D-73), `fr`, `linearRGB`, `miter-clip`, crisp edges), `blend: <why>` (alpha compared, colour differs by design: linear-light compositing D-31, premultiplied stops D-71) or `differs: <why>` (rendered through both pipelines, not compared: coincident or doubled-back 1px strokes where both references model coverage differently), the last two written by hand after checking the file. A changed outcome fails the test, so regressions and new passes both show. Result at the gate: 690 pass, 44 blend, 3 differs, 24 unsupported. `resvg` is a dev-dependency only, as `tiny-skia` is, and runs optimised in test builds; the corpus takes about 25 s in `tsr ci`. | The plan named a corpus without naming one; resvg's suite is the widest SVG rendering suite with a Rust reference renderer, and sharing the parse isolates exactly what M3 built | 2026-12-09 |
| D-89 | Stage 3's chords **straddle** the curve instead of lying inside it. Each interior vertex of a run moves outward, square to the line through its neighbours, by two thirds of the mean sagitta of the chords either side, with an end chord's counted twice, since only one of its vertices may move; no vertex moves further than the larger sagitta beside it, nor past the line budget. A chord within one spiral takes L²·κ/8 with κ at the middle of its stretch — exact there, the curvature being linear — and a chord across a spiral boundary is measured at the boundary, the spiral's own end, which can only fall short of its bow: an estimate there from the curvature either side can overshoot where the fitted curvature jumps, and broke the tolerance. Neither evaluates the curve again. The run's ends stay exactly on the curve. The segment count is unchanged. Alongside, three faults the SVG corpus (D-88) found: a piece flat enough to stop halving is now its **chord**, not the spiral through its end tangents (a control point 10⁻⁴ px from its end set a tangent the curve never follows, and the spiral swung into an S pixels wide); a flat piece that runs past an end and back — a cusp, a doubled-back line — is halved until it runs one way; and a straight piece's ends are always vertices, since the density walk sees no curvature there. A dash ending exactly where a closed subpath starts runs on into the first dash as one, joined, as Skia and the browsers draw it. | Chords inside the curve made every filled curve smaller by ⅔ of a sagitta along its whole edge — at the default tolerance edge pixels averaged 26 codes light against resvg's 5 — and it was all bias. Lowering the tolerance to 0.05 px cut it to 4 codes at 2.2× the segments; centring costs nothing per segment and halves the error against a near-exact render across all 38 goldens it moved. The worst deviation stays within the tolerance (`deviation_never_exceeds_the_tolerance` holds), and a circle's area now comes out within a tenth of the old one-sided bound, either way | 2026-12-09 |
| D-90 | A glyph run's variation coordinates (`intern_variations`, `GlyphOptions::variations`) are **one value per axis in the font's `fvar` order, in user-space units** (`wght` 700), not normalised and not tagged. Axes past the end take their defaults; an empty run is the default instance. The scene cannot check the count; a consumer that resolves the font refuses a run with more values than axes | Requested by the PDF project, which reads them this way (its D42), as `otf-fonts`' `Variations` take them and as `a_glyph_run_carries_its_variations` already passed `[400.0, 100.0]`. User units are what callers know from CSS and font tools; normalising is the font library's job. Text boxes (DA.4) and the M4 renderer use the same meaning | 2026-12-09 |
| D-91 | Fonts reach the renderer as `otf_fonts_core::Font`s, lent per render through a `FontRegistry` that maps a scene's `FontRef` to one (as images, D-85); the raster crate re-exports `otf_fonts_core` so callers name the same version. A caller loads each font once with `otf-fonts` and gives the shaper and the renderer the same `Font`, so nothing is parsed twice. `GlyphOutlines` resolves one font at one variation location (D-90 values, by `fvar` position) and reads unhinted outlines in design units, scaled by the caller's transform. A font the registry lacks, a damaged font, or too many or non-finite variation values fail the render before any pixel is written; a glyph ID the font has no outline for (past its end, bitmap-only) draws nothing. Signed off 2026-12-09 | Mirrors D-85, so one rule covers every resource a scene names by handle. Lending `otf-fonts`' type, not a wrapper, is what lets shaper and renderer share one parsed font (Doc 02 §6); the cost is that `otf-fonts-core`'s version is part of the raster crate's API. A missing font is a caller error, like a missing image; one odd glyph from a shaper should not blank a page, and browsers draw nothing for it too |
| D-92 | A glyph is rasterized once, through the same stages 3–5 as a fill, in device space at its exact 2×2 transform and subpixel offset, and kept as A8 coverage in the glyph cache (`otf-2d-engine-cache`); colour comes from the paint when it is drawn. A run's glyphs are added (saturating, as a fill's overlapping contours under non-zero) into one coverage buffer over the run's pixels, which becomes strips for the stage 6 every draw shares, so solid, gradient and image paints, clips, layers and both pipelines treat text as they treat paths. A rect clip's fractional edge scales the pixels along it by the area it leaves. Glyphs wider or taller than 128 px are not cached: they are rasterized for the run alone, cut to its clip. A glyph whose outline is damaged draws nothing and is counted, as one with no outline is; only problems with the font as a whole fail the render (D-91). `bypass_caches` rasterizes every glyph and keeps none, byte for byte the same. T4.2 keys glyphs exactly and keeps all of them; T4.3 adds quantised sizes and offsets, the byte budget, eviction and compaction, and bounds the resolved fonts too. Runs with synthetic bold or slant are skipped until T4.5. Signed off 2026-12-09 | Reusing stage 6 instead of a separate blit keeps one implementation of every paint, clip and pipeline, which is what I-5 and I-6 are checked against; summing glyphs first means overlapping glyphs (marks, tight kerning) composite once, as a path with several contours does. Text is flattened in device space, so a glyph under a skew equals its outline transformed and then filled; filled under the same transform instead, the flattener picks other chords within its tolerance. A damaged glyph is found only while drawing, after pixels are written, so it cannot fail the render under I-8; one odd glyph should not blank a page |
| D-93 | Glyph cache keys are quantised before rasterizing, whether the cache is used or bypassed (so I-6 holds): a glyph's origin snaps in device space to the nearest **1/4 px across and whole pixel down** (4×1 buckets), and its shape's 2×2 matrix to 1/4 px per em in each entry (size, scale, rotation, skew alike). Coverage lives in square A8 pages — 1024² when the budget holds one, 256² otherwise — never more pages than `CacheBudgets::glyph_coverage_bytes` (16 MiB by default) allows. Bitmaps pack into shelves of one height class (multiples of 4 px); a shelf whose glyphs are all gone is reused. When a bitmap does not fit, least recently used glyphs not drawn in the current frame are evicted, about an eighth of the budget at a time; if that frees no usable room the atlas is compacted, every live bitmap repacked tallest first. If even that fails — the atlas full of glyphs this frame draws — the glyph is drawn uncached. Resolved fonts are kept up to 64; past that the least recently used one this render has not drawn from is dropped with its glyphs. Signed off 2026-12-09 | 4×1 is Doc 03's standard trade: horizontal text has whole-pixel baselines in practice, and vertical buckets would cost 4× the cache pressure; a fractional baseline moves at most half a pixel. Quantising the whole matrix, not only the size, is what lets rotated and scaled text hit too. Pinning the current frame's glyphs is what lets a run read back glyphs it placed earlier; repacking instead of a free-list allocator keeps the allocator simple, and compaction is rare once the working set fits |
| D-94 | Synthetic slant shears the em, x += `synthetic_skew`·y with y up, folded into the glyph's 2×2 matrix before it is snapped (D-93), so slanted text is keyed and cached like any transform. Synthetic bold widens every stem by `synthetic_bold` em in total, half on each side: the outline is stroked in design units at that width with round joins, and its coverage united with the fill's pixel by pixel (the larger of the two). The widening is keyed in steps of 1/4096 em; zero or less draws none, and more than 1 em draws 1 em. The amounts a front-end asks for when a face lacks the bold or italic it was asked for are fixed here and nowhere else: 0.02 em of widening and a shear of 0.2 (about 11.3°), held as `GlyphOptions::SYNTHETIC_BOLD` and `GlyphOptions::SYNTHETIC_SKEW` beside the fields the renderer reads; the drawing API uses those constants (amended 2026-12-16). Signed off 2026-12-09 | Total widening matches FreeType's `FT_Outline_Embolden` strength and browsers' font synthesis. Stroking in design units keeps the widening proportional under any transform. Taking the larger coverage instead of filling stroke and outline together needs no assumption about the stroker's winding; at a stem's edge one of the two covers the pixel fully, so the difference is limited to where the two edges cross. The 1 em cap bounds the round joins' work: an unbounded value once took minutes for one glyph |
| D-95 | Colour glyphs (`COLR` v0 and v1) are painted by a private f32 painter in the CPU backend, not through the scene: each glyph into its own premultiplied RGBA bitmap in linear light (layers, the 28 composite modes by the W3C formulas, linear, two-circle radial and sweep gradients interpolated as D-71 does), encoded as D-85 and drawn like an image at whole pixels with nearest sampling. They are cached in an RGBA atlas under `CacheBudgets::glyph_color_bytes` and keyed like coverage, plus the text colour for a glyph whose graph names it. Palette 0; foreground entry 0xFFFF is a solid run's colour, opaque, and opaque black under any other paint; the run's alpha fades the whole glyph. An axis-aligned clip box cuts outlines geometrically; glyph clips and rotated boxes multiply coverage. A damaged graph (cycle, too deep, unbalanced) skips the glyph, counted, with nothing of it drawn. sbix and CBDT bitmap glyphs are not drawn yet: they need decoded pixels the engine does not make (D-84). Synthetic bold does not apply to colour glyphs. | T4.4 | Settled by the user 2026-12-10 |
| D-96 | Amends D-61: writing SVG is the front-end leaf `otf-2d-engine-svg` in this repository (TF.3). It reads the scene through the public read interface only, writes glyphs as outlines from `otf-fonts-core`, and refuses what SVG 1.1 cannot express. The core still writes no vector format, and PDF stays in `otf-pdf`. Reading SVG stays in `otf-svg` | Typeset needs SVG output now (its D9, T3b), and an SVG writer needs none of what kept PDF out — no compression, no font subsetting — so it keeps Doc 01 §1. Asked for by the maintainer, 2026-12-16 |
| D-97 | A scene records which face each `FontRef` stands for: a `FontDesc` per handle (handle, face index, the font file's `otf_fonts_core::Font::fingerprint`), sorted by handle, in a new arena buffer; format version 5. `SceneBuilder::add_font` adds one, once per handle, before a glyph run names it: a run naming a font not added is `EncodeError::UnknownFont`, another face for a recorded handle is `FontConflict`. The decoder refuses records out of order and runs naming a font with no record. The CPU renderer and the SVG writer compare every font they are lent, from a list or a `Collection`, with the record and refuse a mismatch (`FontMismatch`) before drawing. The drawing API adds the faces its text uses. The fingerprint catches mistakes and is not a security or integrity measure; it is fixed within an `otf-fonts-core` minor version, so a saved scene stops matching only when that changes, and fails rather than drawing | A glyph run named its face only by position, so fonts lent in another order, or another collection with as many faces, drew the wrong glyphs without an error. Recording the identity in the scene catches both, for every producer and both routes of lending fonts. `otf-fonts-core` 0.7 computes the fingerprint once per file and shares it with clones and a collection's fonts, so the check costs a comparison per run. Asked for by the maintainer, 2026-12-16 |
| D-98 | A render target may be a window onto a larger surface: `TargetMut::with_origin(x, y)` puts its top-left at device pixel `(x, y)`, which may be negative, and the window may reach past the surface; `RenderParams::width` and `height` stay the surface's. Without an origin the target is the whole surface and must be its size, as before. Stages 3 to 5 run in the surface's pixels (a layer's region of them, for a layer) exactly as a whole render does, and only stage 6 knows the window: it writes the pixels the window shows at their place in it. So a tile equals the matching region of a whole render byte for byte, by construction. A window skips draws whose bounds, grown by the flattening tolerance and a pixel, miss its rows or lie wholly to its right, and buffers a layer only where it meets the window. A draw left of the window in its rows is still drawn: coverage is summed along a scanline from the left, so a shape's rounding can leave a trace anywhere to its right. Pixels past the surface hold the base colour | Callers render a sub-rectangle of a large surface (a page in tiles, a viewport) without moving their coordinates. Folding the origin into the transform instead changes how device coordinates round to `f32`, which moved antialiased edges by a code and put a gradient's hard stop a pixel over; cutting geometry at the window moves the scanline sums the same way. A builder on the target rather than a field on `RenderParams` breaks no caller, and makes every stage 6 entry point in `otf-2d-engine-raster` honour windows too. Asked for by the maintainer, 2026-12-16 |
| D-99 | A scene can draw a box shadow: `SceneBuilder::box_shadow(&BoxShadow, Affine, PaintColor)`, one item per shadow of a CSS `box-shadow` list, last first. `BoxShadow` is a box with per-corner radii, an offset, a blur radius with CSS's meaning (σ = blur / 2), a spread, and an inset flag; spread grows the corners as CSS Backgrounds 3 specifies. An outer shadow is seen only outside its box, an inset one only inside it. Invalid values are `EncodeError::InvalidShadow`, and a decoded scene refuses them too. A `ShadowDesc` per shadow sits in a new arena buffer, drawn by a `DrawKind::Shadow` tag; format version 6. The CPU backend fills the shadow's extent less its box (even-odd; the box for an inset shadow), and paints each pixel with the colour times the shadow's density there, evaluated analytically: the shape in horizontal slices (corners cut at equal steps of angle, about 2πr/σ of them), each slice's blur along the row and weight down the column exact error functions. Under an axis-aligned transform those two factors are tabulated per draw, in buffers the renderer reuses (I-9). Device blur is never under 0.29 pixel. `otf_2d_engine_raster::shadow_mask` renders one shadow's density as a mask for vector writers; the SVG writer uses `feGaussianBlur` under a clip | Tailwind's `shadow-*` and `inset-shadow-*` (Typeset). Evaluating the Gaussian rather than blurring a rasterized mask makes every pixel a function of its position alone, so tiles equal the whole render (D-98) with no blur margin, and a mask at any resolution is the same shadow. Chrome approximates σ with three box blurs (σ 4.47 where CSS asks 5), so its shadows are a little narrower: Tailwind's differ from it by at most 3 alpha codes, a dense shadow by more, bounded per case in `tests/shadow.rs`. Asked for by the maintainer, 2026-12-16 |
| D-100 | **Amends D-31 without replacing it.** Linear light stays the engine's model and every scene's default; a scene may declare that its content's specification composites in gamma-encoded sRGB instead. `SceneBuilder::set_blend_space(BlendSpace)` sets `BlendSpace::LinearLight` or `BlendSpace::Srgb` once for the whole scene, before anything is drawn (`EncodeError::BlendSpaceTooLate` after); `Scene::reset` returns it to linear light. It is header byte 21 of the byte format, zero for linear light, so scenes that do not set it serialize as before; an unknown value is `SceneDecodeError::UnknownBlendSpace`. Front-ends read it from `Scene::blend_space` and `ResolvedScene::blend_space`, and it is part of the content hash. In an sRGB scene, fills, antialiasing coverage, layer opacity, images and shadows blend in encoded values in both pipelines: the u8 pipeline's tables become proportional (a level is the encoded value, 12-bit), and the f32 pipeline draws into its float working buffer in encoded values, extended ones kept (D-87). An 8-bit target then holds the encoded value premultiplied, as CSS, Canvas 2D and tiny-skia store it, in place of D-32's encoded premultiplied linear value; the two agree on every opaque pixel. A float target stays linear light (D-87) whatever the space: the picture is decoded into it at the end. Gradient interpolation is unchanged (D-71). A COLR glyph's own layers composite in the scene's space too, as browsers composite them (D-95's painter, keyed in the colour glyph cache by the space). The SVG writer needs no change: SVG composites in sRGB, so an sRGB scene maps exactly, and a linear-light scene keeps the difference D-62 leaves to the writer wherever it is translucent | CSS, Canvas 2D and PDF specify sRGB compositing: Typeset measured 60% white over black at 203 against Chrome's 153, and the SVG writer's output disagreed with the CPU render for the same reason. The model is unchanged; what changes is that a scene can say its content was specified otherwise, and the engine honours it rather than every producer working around it. A scene property rather than a per-draw one, as the unit is, because a page composites in one space. Asked for by the maintainer, 2026-12-16 |
| D-101 | `otf-fonts-core`, `-shape` and `-layout` move to 0.8. Breaking for this workspace although nothing they give us changed: `Font`, `Collection` and the layout types are in the public API of `-raster`, `-cpu`, `-svg` and `-draw`, so a consumer must use the same `otf-fonts` | One font type across Fonts, 2D-Engine, PDF and Typeset. It goes out with 0.5's other breaking changes so consumers update once. Asked for by the maintainer, 2026-12-22 |
| D-102 | Draw takes box shadows as `Style::shadows: Vec<Shadow>`, each with `offset_x`, `offset_y`, `blur`, `spread`, `color` and `inset` in CSS's meanings, built on the scene's shadow item (D-99). Only a `Rect` step and a text box are boxes; a shadow on an ellipse, line or path is `Problem::ShadowOnStep`, naming the step. The list is CSS's, the first on top: outer shadows under the fill or background, inset ones over it and under the stroke and text, all inside the step's opacity layer. The box is the step's own rectangle; a stroke does not widen it. `Limits::shadows` allows 64 per box | The list sits on `Style`, which every shape step carries, so a shadow that CSS has no meaning for is refused with a clear error instead of being unrepresentable in Rust and silently ignored by a JS binding. Rects and text boxes match Chrome within 6 codes away from rounded corners; at a corner's antialiased edge up to 48, because the shadow is cut by the box's coverage as CSS specifies, where Chrome paints it on beneath an opaque background. Asked for by the maintainer, 2026-12-22 |
| D-103 | Layers take the sixteen blend modes of the W3C's Compositing and Blending Level 1, which are PDF's: `BlendMode` in `-color` holds them with one set of formulas, `mix` and `blend_premul`, which the COLR glyph painter now uses too. A blend mixes in the scene's blend space (D-100), on components clamped to `0..=1`, where the formulas are defined. It sees everything painted before it: a layer inside a buffered layer blends with that buffer over the pixels of every layer around it, over the target. Such layers composite pixel by pixel in scalar `f32`, for both pipelines; source-over layers and draws keep their own path untouched. The resolver marks a layer with a blend inside reaching past it (`mixes`). The SVG writer writes `mix-blend-mode`, and refuses a blend inside a group that SVG would isolate from the page (`Unsupported::BlendThroughGroup`). Format version 7, which covers every scene change of 0.5 | T6.3 and TD.2, for Tailwind's `mix-blend-*` and PDF's `BM`. Every mode is within 2 codes of Chrome (`tests/blend.rs`). resvg agrees except where a colour leaves the gamut in the four luminosity modes, which tiny-skia clips differently: there Chrome and this engine agree. `mix-blend-mode` is CSS, not SVG 1.1, but browsers and resvg all read it in SVG, and the alternative was an error. Asked for by the maintainer |
| D-104 | A layer may be isolated and may knock out, as PDF 32000-1 §11.4 defines both: `LayerOptions { blend, alpha, isolated, knockout }` on `SceneBuilder::push_layer_with`, two flag bits in the layer record. A blend sees what is beneath it out to the nearest isolated layer. In a knockout layer each element, a draw or a whole layer, composites with what the layer began on and replaces what earlier elements left, by its shape: coverage of outline and clip, not opacity, so an element at opacity 0 still cuts a hole. A shadow's density and a colour glyph's alpha count as shape. The CPU backend draws each element twice into buffers of its own size, once as it is and once with every paint opaque for its shape, through the same stages 3 to 6. Buffers are taken only where the result needs one: an isolated layer with no blend inside is still drawn straight through. The SVG writer writes `isolation:isolate`, and a knockout layer only when painting over gives the same picture (every element after the first opaque); else `Unsupported::Knockout` (D-96) | TD.3, for PDF transparency groups. Drawing the shape through the same stages means coverage, clips and tiles behave as they do everywhere else, with no second rasterizer. Checked against Ghostscript 10.05 in all four combinations, within 3 codes, but for one place it departs from the standard's formula: a nested group knocking out earlier elements of a non-isolated group (`tests/groups.rs` has the arithmetic). Draw's `Group` does not expose the flags; nothing has asked for them |
| D-105 | Tiling patterns are a paint: `Paint::Pattern { pattern, transform, color }` repeats a `Tiling { rect, x_step, y_step, uncolored }` whose content is recorded between `push_pattern` and `pop_pattern`, as ordinary tags between two markers in the same arena. The CPU renderer draws one step, the **cell**, once at its device size (each side rounded up to whole pixels) in the target's format and blend space, isolated, and reads it per pixel, wrapping, with the bilinear weights of D-85. A step is refused above 64 MiB before anything is drawn; the check reads the whole scene, so culling cannot change it. Overlap is bounded at 8 tiles each way and nesting at 2. An uncoloured pattern's cell gives only alpha, so its colour is the paint's | A cell bounds the work: a pixel costs one lookup however small the tile, and tiles equal the whole render because the colour depends on the pixel's position alone. It is what Skia and resvg do. The cost is softness: when a step is not whole pixels, or the pattern is turned, the cell is resampled; on whole pixels it is exact, and byte for byte the tiles drawn by hand for opaque content. Tile edges fall on the cell's edge, so tiles that meet leave no seam. A second scene handle was the alternative to markers, and would have put a pointer or a registry in the IR (I-2). Content tags are refused inside: one structure element cannot stand in many places. Checked against Ghostscript 10.05 (placement, steps, turns, uncoloured) and resvg |
| D-106 | A glyph run has a text render mode, PDF's `Tr` 0 to 7 (`TextRenderMode`), and a stroke style and paint when the mode strokes: `SceneBuilder::draw_text_run(&TextRun)`. `SceneBuilder::push_text_clip` opens a layer clipped to the runs drawn in the current layer by the four clipping modes since the last text clip. The stroke follows the glyph's outline without synthetic bold, at the fill's snapped position, over the fill. The clip is the fill's coverage, bold included; a colour glyph clips to its alpha. draw's `TextBox::mode` clips the steps after it to the end of their list | One run keeps the text whole for vector front-ends, where a fill and a stroke drawn separately would put the text in a PDF twice. PDF's clip takes effect at `ET` and ends at `Q`; an explicit layer gives it an end, and the scene stays free of state (I-3). Stroke and fill share one position because glyphs are cached at quarter pixels across and whole pixels down, and an unsnapped stroke would part from its fill by up to half a pixel. Strokes are not cached: stroked text is rare and usually large. The SVG writer has no outline of a widened fill, so it refuses a clip to synthetic bold text (`Unsupported::BoldTextClip`). Checked against Ghostscript for all eight modes |
| D-107 | A render may draw onto the pixels its target already holds: `RenderParams::backdrop` is `Backdrop::BaseColor` (clear first, the default) or `Backdrop::Target`. The target's pixels are then what the scene is drawn on, for blend modes and knockout groups alike; an isolated group starts transparent as always. They are read as D-32, D-87 and D-100 say a render leaves them: an 8-bit target is premultiplied sRGB in an sRGB scene and encoded premultiplied linear light in a linear one, and a float target is linear light in both, converted to blend in sRGB. Where the f32 pipeline works in its own buffer, the target is decoded into it first, and a pixel still as it was read is not written back. The base colour is unused and does not pick the pipeline. Damage limits what is drawn; pixels of a window past the surface are left alone | It is how Canvas works, and lets a caller edit a photo or add to an earlier render without copying it into an image. Reading exactly what a render writes makes drawing A, then B onto the result, the same as drawing both: byte for byte in the u8 pipeline. Reading a float target as sRGB in an sRGB scene would have broken that, since a float render is always linear light. Not writing unchanged pixels keeps their bytes whatever the conversions round, colour above alpha and NaN included. A field beside `base_color` rather than an enum holding it leaves every caller that sets a base colour compiling. Soft masks (TD.1) follow the same rule (D-109). Checked against Chrome's Canvas |
| D-108 | `otf-fonts-core`, `-shape` and `-layout` move to 0.9. `layout_spans` now takes a paragraph's inline boxes; draw has none and passes `&[]`. Breaking for this workspace because Fonts types are in the public API of `-raster`, `-cpu`, `-svg` and `-draw` (D-101) | One font type across Fonts, 2D-Engine, PDF and Typeset. Goes out with 0.6's other breaking changes. Asked for by the maintainer, 2026-12-23 |
| D-109 | A soft mask (TD.1) is a layer's last child: `SceneBuilder::push_mask(MaskKind::Alpha or Luminosity)`, its content, `pop_layer`. Nothing may follow it in the layer, and it holds no content tag. It is an isolated group that is never shown; it multiplies the layer's finished content by its alpha, or by its Rec. 709 luminance over black in the scene's blend space, before the layer's opacity and blend apply. Where it draws nothing the layer is hidden. The masked layer is not isolated by it, so blends inside still see what is beneath, the target's pixels included (D-107). In a knockout group a mask is opacity, not shape (D-104). It counts against the layer depth. The SVG writer writes `<mask>`, `mask-type:alpha` for an alpha mask and `color-interpolation="linearRGB"` for light measured in a linear scene; a masked layer with a blend reaching through it is refused, since SVG isolates it. The scene format is version 8, once for all of 0.6 | A child group needs no reference, no second list of draws and no lifetime rules: the resolver, tiles, damage, patterns and the byte format all treat it as the layer it is. Last, so that a renderer has the content before it multiplies it, and one pass over the draws suffices. Measuring luminance in the blend space is what CSS and SVG do in sRGB and PDF does in its group's space. PDF's `BC` and `TR` are left to the producer: a backdrop colour is a rectangle drawn first. Checked against Chrome's `<mask>` and resvg within 2 codes |
| D-110 | A layer may cast drop shadows of any shape: `SceneBuilder::push_layer_with_shadows(&LayerOptions, &[DropShadow { offset, sigma, color }], transform, clip)`. Each is the finished layer's alpha, after its own clip and mask, moved, blurred by a Gaussian of deviation `sigma` and filled with the colour; the first is on top, all are beneath the content, and the layer's opacity and blend mode then apply to the whole. Shadows leave the layer's own clip and not the clips around it. Such a layer is isolated, and in a knockout group a shadow is shape by its density (D-104). `offset` and `sigma` are in the layer's space; the blur keeps to the device's axes. `sigma` is CSS `drop-shadow()`'s length; `text-shadow` and `box-shadow` give twice it. A deviation of 2 pixels or more is three box blurs, as in Chrome, and a smaller one a direct sum. What is off the surface is drawn when its shadow is on it; content that would take over 64 MiB, or nine times the surface, is `RenderError::LayerTooLarge`, before a pixel is drawn. The SVG writer writes a `<filter>` | Text, groups and images cast shadows by one path, and a producer needs no picture of its own content. Casting by the finished alpha is what `filter: drop-shadow()` does, clip and mask first; a list on one layer rather than a layer each is what `text-shadow` needs, whose shadows do not cast shadows of each other, and nesting gives CSS's chained filters. Three boxes match Chrome within 3 codes and cost the same at any blur. Below 2 the direct sum is nearer the Gaussian than Chrome, whose own approximation is up to 7 codes off it. The size is refused, not clipped: a clipped shadow is wrong output, and by the surface rather than the window, so tiles fail where the whole does. D-99's box shadows stay: they are exact, and need no buffer |
| D-111 | draw's `Step::Group` has `isolated`, `knockout` and `shadows: Vec<DropShadow { offset_x, offset_y, blur, color }>`, each the scene layer's own (D-104, D-110). `blur` is twice the Gaussian's deviation | A drawing could not reach what the scene could do. One meaning of `blur` across the crate, the one CSS `box-shadow` and `text-shadow` and Canvas `shadowBlur` share, is worth more than matching `drop-shadow()`, the one CSS place that takes the deviation. Fields on the group rather than a new step: a group already is the layer they belong to |
| D-112 | draw's `TextBox` holds text in several styles: its own `text`, then `spans: Vec<TextSpan { text, font, fill, stroke, language }>`, each field the box's where `None`, all set by one `layout_spans` call. `TextBox::language` is the paragraph's, checked for the shape of a BCP 47 tag. `TextBox::text_shadows` are `DropShadow`s cast by the glyphs alone, through the scene's drop shadows (D-110). `Limits::spans` is 1,000 | A label with one bold word needed several boxes placed by hand, with no wrapping, kerning or bidi between them. Spans that carry their text cannot overlap or split a character, as byte ranges can. One stack per distinct font keeps shaping across changes of colour, and matching each for its own characters only bounds the work. Glyph shadows are apart from `Style::shadows`, which are the box's as CSS `box-shadow` is |
| D-113 | `otf-fonts-core`, `-shape` and `-layout` move to 0.11, and draw's `TextBox` says where its lines wrap: `white_space`, `word_break`, `overflow_wrap` and `word_spacing`, each also on a `TextSpan`, where `None` is the box's. A span with a `white_space` of its own is also an inline box of the layout. `Limits::text_work` bounds the steps one box may take, and past it is `Problem::TooMuchWork { limit }` | The layout's own settings under their CSS names, so Canvas and JSON callers map them one to one. Only an inline box tells the layout which element is around a place between two spans, and so whether a line may break there (CSS Text 3 §5.1). `InlineBox::direction` is left unset: it says on which side a box's margin, border and padding are, and a span has none. A typed limit lets a server tell a hostile label from a broken font. The default is the layout's own, so no box that was laid out is refused |
| D-114 | The SVG writer gives a `<pattern>` whose tile box does not start at the origin a `viewBox` that is the tile: `x y x_step y_step` | SVG measures a pattern's content from the tile's `x` and `y`, the scene from the origin of pattern space, so such tiles were drawn in the wrong place or not at all. The `viewBox` is the tile's own size, so it moves the content and does not scale it. The round trip missed it because its reader made the same mistake; the reader is right now, and Chrome draws the written SVG in a test |
| D-115 | Two more gates. `cargo deny check` (`tsr deny`, a CI job) holds advisories, licences, sources and one Fontations generation, by the rules `otf-fonts` has. Every fuzz target counts the inputs that get as far as what it tests, and fails under 20% (`otf_2d_engine_testing::reach`) | A lockfile can go bad with no change here: on its first run the gate found three `serde_json` advisories and a yanked `serde`, in development dependencies only. A fuzz target whose inputs are refused at the door says nothing of the code behind it: draw's drew 2% of its drawings, and now a third. What counts as reached is written at each target. Property tests over valid values, such as affine inverses, have no door and no count |
| D-116 | Stage 6 works in runs of up to 64 pixels of a row for every paint but a plain solid fill: the paint fills the run's levels, then the run is blended at once. A gradient works out the `t` of a run, searches its stops once per stretch of pixels between the same two, and stores an opaque run's bytes directly; one that runs straight down is one colour per row. The loops are plain Rust compiled twice, for the baseline and with AVX2 enabled, from one source. No pixel changes: each gets the same arithmetic in the same order | A full-page gradient took 90 to 150 ms, of which 6 to 50 was the gradient's geometry: the rest was the same branches, stop search, division, table lookups and blend repeated for each pixel, one value at a time. One source for both kernels makes I-5 hold by construction, with no second implementation to keep in step. No gathers: the microcode against CVE-2022-40982 made them slower than single lookups, 58 ms against 31 for a translucent linear-light gradient. The buffers are a run long and on the stack, so Doc 01 §4 stands: no paint is rendered into a picture first. The separate loop for whole-surface targets (D-98) is gone, since a window costs nothing per pixel now. The `f32` pipeline still goes pixel by pixel |
| D-117 | Box shadows, masked solid fills and layers on their way down go through D-116's runs too. A shadow's table is laid out slice by slice, so a run of pixels adds one slice at a time; a run the shadow does not reach is skipped. A run a clip leaves whole is stored, and one it closes is skipped. A layer's run is loaded, faded and blended in one pass, and copied where it is opaque. A clip mask of one path is written once, by whole spans, not filled, drawn beside and multiplied. `composite_layer` takes the `Simd` to use | Measured, not guessed: an inset shadow spent 56 of 58 ms in the per-pixel loop, a faded layer 26 of 29 in its composite, a rounded clip 25 of 31 painting under the mask and 5 building it. In each the arithmetic was a small part of the loop. No pixel changes: 60,000 random scenes gave the same bytes as 0.7.0 |
| D-118 | Conic gradients are a paint of their own: `Paint::ConicGradient { center, start_angle, turns, stops, extend }`, and `Fill::Conic` in `-draw`. The angle is in radians clockwise from straight up (y down), as CSS's `from`; `turns` says where offsets 0 and 1 lie, in turns from it. The sweep is always one turn from `start_angle`, and `extend` fills what the stops leave of it, so `repeating-conic-gradient` is `Extend::Repeat` and stops before 0° or past 360° need no special case. Both ends at one angle: a hard edge under pad, the last stop under repeat and reflect, as a linear gradient with no length. The angle is a polynomial in `f64`, exact on the axes and diagonals. The SVG writer refuses one (`Unsupported::ConicGradient`) | Two ends as for a linear gradient, and not stop angles, because stops are kept in `0..=1` everywhere and the start of the sweep and of the stops are different things: with only a start and an end, a repeating gradient whose first stop is not at 0° would have its seam in the wrong place. A polynomial because `atan2` is not in `core`, differs between platforms, and does not compile to vectors (I-5). SVG 1.1 has no conic gradient, and wedges of flat colour would only approximate one. Checked against Chrome: within one code everywhere but two pixels on a jump. The stored bytes of older scenes do not change; a paint kind an older reader does not know is an error there |
| D-119 | A box shadow's corners may be elliptical: `BoxShadow::radii` is a `CornerRadii`, a width and a height for each corner, new in `-geom`; `RectRadii` and a single number convert into it. Radii that overlap shrink together by one factor, a corner with either radius zero is square, and spread grows or shrinks each of the two radii by D-99's rule on its own. Elliptical corners are cut into 8 to 256 slices, by the geometric mean of their radii over σ; circular ones exactly as before. `ShadowDesc` is 136 bytes and the scene format version is 9. An older stored scene is refused with `UnsupportedVersion` and encoded again by whoever kept it: the bytes are a cache, never migrated | With one radius a corner, `border-radius: 50%` on a wide box cast the shadow of a pill. A new type rather than wider `RectRadii`, because rounded-rectangle paths and their fast path hold circles. 32 slices, the most a circular corner gets, left steps of up to 27 codes on a 130 × 55 corner at a 2-pixel blur; the mean, because a step's error is the corner it cuts off, across times down. Against Chrome, outer, inset and spread shadows are within 8 codes off the box's edge, as the circular ones are |
| D-120 | A box shadow with no blur is a path, not a blur: the box moved and spread, less the box; inset, the box less the hole. It is filled in its colour with the coverage any path gets, so an edge on whole pixels is hard and one between them is antialiased. The difference is one fill under a rule of `-raster`'s own, `Winding::Positive`: one outline wound up, the other down, inside where the sum is above zero. `BoxShadow::render_sigma` is zero for such a shadow, so its `extent` is its own; `shadow_mask` holds its coverage. The rule is compiled apart from the scene's two: as a third case in the same loops it made every curved fill 6 to 13% slower. `MIN_DEVICE_SIGMA` still bounds a blur that is there but too small to see | It was blurred by 0.29 of a pixel, which put a soft pixel on each side of an edge CSS draws hard. Every pixel of a square one is now Chrome's, on whole pixels, halves and quarters. Along curves both are antialiased by approximation, ours about 11 codes of 204 from the exact coverage on average, as Chrome is. One fill rather than a clip and a fill, because their coverages multiplied would leave a rim where the edges meet. The SVG writer already wrote these without a filter |
| D-121 | A glyph run records its letter spacing: `TextRun::letter_spacing`, an `Option<f32>` in the run's space, read back by `GlyphRunView::letter_spacing`. It is what the producer added after each cluster beyond advance and kerning, already in the positions, so no renderer reads it and pixels do not depend on it. `None` is "not said", apart from `Some(0.0)`, "none". The record grows from 64 to 72 bytes and the stored format is version 10; older bytes are refused with `UnsupportedVersion` and never migrated | A scene had where glyphs are and not why, so the PDF writer shaped every run again to tell spacing from kerning (its D66), and could not always. The two kinds of nothing are kept apart because a reader may skip that work only when told there is none, and producers fill the field in at their own pace. Stored bytes are a cache a producer can always make again. An old scene read as "not said" would be sound for this field, but not for D-119's radii in the same version, and one rule is simpler than two. `-draw` says zero: its text boxes have no letter spacing |
| D-122 | Arithmetic in the loops of D-116 and D-117 that runs once per pixel wraps by name (`wrapping_mul`, `wrapping_add`, …), with debug assertions that it never does | Overflow checks are the consumer's setting, and Web-Browser builds with `overflow-checks = true`. A check on each pixel kept the loops from vectorizing: gradients took 25 to 28 ms there against 9 to 13 without checks, and opacity 43 against 12. The results are the same bytes |
| D-123 | `otf-fonts-core`, `-shape` and `-layout` move to 0.12. The CPU text renderer tells a font by the address and length of its bytes (`std::ptr::eq`), where it compared `Arc`s | `Font::data` is a slice in 0.12, since a font may be compiled into the program. A face still keeps a clone of its font, so its bytes cannot be freed and their address used by another |
| D-124 | The AVX2 kernels, the processor check and the `Simd` type are gone, as the organisation's Code Policy requires. Stage 6 has one implementation of each loop, in safe Rust the compiler vectorizes, and every published crate has `#![forbid(unsafe_code)]`. The supported processors are x86-64-v3 and 64-bit ARM, stated in each README and crate's documentation; whoever builds the program sets `-C target-cpu`, not the library. `RenderParams::simd`, `RenderStats::simd`, `Capabilities::simd`, `FineStats::simd` and the `simd` argument of `-raster`'s functions go with it. I-5 now says that output does not depend on the processor a program is built for, and CI runs the tests built for the baseline and for x86-64-v3. `tsr bench` builds for x86-64-v3. Supersedes Q-02, the dispatch in T2.4 and D-116's second compilation | The policy: correctness and safety before speed, modern systems only. No pixel changes. Built for x86-64-v3, the loops are as fast as the kernels were, and fills with solid colour and text up to a fifth faster, since the gathers they used are slower than single lookups (D-116). Built for the x86-64 baseline, as Cargo does by default, gradients and soft shadows take up to 2.4 times as long as 0.8.0 took on a processor with AVX2. The test-only `-testing` crate, which is not published, still implements `GlobalAlloc` to count allocations |
| D-125 | The CPU renderer measures glyph runs and images, and gives a layer a buffer only as large as what can show in it. Stage 2 still says `Rect::EVERYTHING` for both (D-28): it has neither the fonts nor the images. When a layer needs a buffer, one pass over its draws finds how far each reaches: a glyph run from its outlines' control points where the glyphs are placed, with synthetic bold and slant, the stroke to the end of its miters, and a colour glyph's own paint; an image from its size. Nothing is guessed from the em, and what cannot be told stays `EVERYTHING`. Only the buffer shrinks. The layer's frame, in whose pixels its draws are rasterized, stays where it was, so the cut is a window onto the layer as a tile is one onto the surface (D-98) and changes no byte. A shape more than 65,536 pixels out is taken to reach any distance to its right, since the coverage summed along its scanlines may leave a trace there. No public type changes | A text shadow on a small label blurred and composited a buffer the size of the picture. Moving the frame too would have been simpler, but then `f32` rounds the coordinates differently and pixels change. Measuring in stage 2 would need fonts and images in `ResolveParams`, for every backend, to serve one stage of this one. The outlines' reach is kept per glyph, up to 16,384 of them, apart from the glyph cache, so measuring neither disturbs its statistics nor evicts from it |
| D-126 | A blurred box shadow under a rotation or a skew, drawn by the `u8` pipeline, is evaluated at a lattice of pixels and interpolated between them, where that surely gives the same level. A density is a set weighted by a Gaussian, so its sixth derivative is at most 13.5 / σ⁶ and interpolating through six knots `h` pixels apart each way is within a known bound. The density becomes one of 4,096 levels before it touches a colour: when both ends of the bound give the same level, that is the pixel's, and otherwise the pixel is evaluated as before. So no byte changes, and a tile still equals the whole. Knots are a sixth of σ apart, from 2 to 16 pixels, laid over what the target shows. Under a σ of 9 device pixels (a blur of 18) knots would be too close to gain, and a float target keeps every bit of the density: both are evaluated pixel by pixel as they were | Only an axis-aligned shadow's density splits into a row's and a column's factor (D-99), so a turned one cost an error function for every edge of every slice at every pixel. Making `erf` itself faster, eight values at a time under the same kind of proof, was tried first: it gained 13% on rounded boxes and lost 30% on square ones. The cost is the number of evaluations, not each one |

---

## Open questions

Human decisions. **Stop and ask** if a task requires one that is unresolved.

| # | Question | Blocks |
|---|---|---|
| Q-01 | Tile strip height and wide-tile width | T2.1 — start 4/256, must remain parameters |
| ~~Q-02~~ | ~~x86-64 SIMD baseline: SSE4.2 or AVX2~~ | **Closed:** AVX2, runtime-dispatched, with the T2.3 scalar path as the fallback. T2.4 asks for one target; I-5 makes every extra SIMD path an extra bit-identity obligation. SSE4.2 may be added in M8. **Superseded** by the organisation's Code Policy (D-124): x86-64-v3 is required, and nothing is dispatched |
| ~~Q-03~~ | ~~`skrifa` or own font parsing~~ | **Closed:** `skrifa`, through `otf-fonts-core` (D-59) |
| Q-04 | Vertical subpixel glyph buckets | T4.3 — 4× cache cost, measure first |
| ~~Q-05~~ | ~~Which consumer supplies scene traces~~ | **Closed:** `Web-App-Framework`. Confirm the recording harness lands during M4 |
| ~~Q-06~~ | ~~Licence~~ | **Closed:** MIT or Apache-2.0, matching org convention. Pick one at T0.1 |
| ~~Q-07~~ | ~~Public or internal~~ | **Closed:** public. Doc 02 §8 stability policy is a public commitment |
| ~~Q-08~~ | ~~Is wasm a target, and when~~ | **Closed:** not in v1; M8 as already planned. D-16's caller-supplied pool already covers single-threaded wasm, and SIMD128 is a compile-time feature rather than runtime dispatch, so nothing is retrofitted by deferring |
| ~~Q-09~~ | ~~SVG renderer's home~~ | **Closed:** its own project, `otf-svg`, for both reading and writing SVG (D-60, D-61) |
| ~~Q-10~~ | ~~Does TV.4's PDF backend write through otf-pdf?~~ | **Closed:** PDF output lives in `otf-pdf`; TV.4 is removed (D-61) |
| Q-11 | Simulating overprint when rasterizing: engine feature, or done in `otf-pdf-render`? Carrying it is settled by D-76, CMYK and spot by D-64 | MD — recommend simulating in `otf-pdf-render` until a print consumer needs it |
| ~~Q-12~~ | ~~How the raster path converts CMYK to RGB~~ | **Closed** (D-67): the naive formula into sRGB by default; an optional caller-supplied 4-D lookup table on `RenderParams` overrides it |
