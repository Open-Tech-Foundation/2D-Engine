# 2D-Engine — Architecture & Rendering Pipeline

**Status:** Draft for review
**Project:** 2D-Engine (Open Tech Foundation)

---

## 1. Scope

2D-Engine is a **generic, headless, 2D vector rendering engine** written in Rust.

It converts a declarative scene description into pixels. It does not decide *what* to draw. Consumers — a UI toolkit, a browser-like view layer, a charting library — build scenes and hand them to 2D-Engine.

### In scope

- Path filling and stroking with antialiasing
- Affine transforms, clipping, layer compositing
- Gradients, images, glyph run rasterization
- CPU rasterization (v1), GPU backend (post-v1)
- Rendering into a caller-provided buffer or surface
- **Vector output interface** — a public, stable way for outside projects to read a scene with curves kept as curves, layers, clips, paints, source text, tags and print colours; plus rasterizing part of a scene for what a format cannot express — see §6
- **Unit-aware scenes** — logical, pixel, point, or millimetre — see Doc 02 §2
- **Optional front-end crates** that turn a drawing description into a scene, and one that writes a scene out as SVG — see §1.1

### Explicitly out of scope

| Not our problem | Belongs to |
|---|---|
| HTML/CSS parsing | Consumer |
| Layout (flexbox, grid, line breaking) | Consumer |
| Text shaping, bidi, font fallback | `otf-fonts` (sibling project) |
| Widgets, event handling, hit testing | Consumer |
| Windowing, event loop, input | Consumer |
| Animation and timing | Consumer |
| Accessibility semantics | Consumer — the scene only carries content tags through (Doc 02 §5) |
| Font enumeration and matching | `otf-fonts` |
| Reading document formats (PDF, SVG) into scenes | The format's own project — §1.1 |
| Decoding and encoding image files | Consumer (`otf-pixels` in this ecosystem) |
| Writing PDF | `otf-pdf` — §6, D-61. SVG output is the front-end `otf-2d-engine-svg` (§1.1, D-96) |

2D-Engine never owns a window, never opens a file, never blocks, and never spawns a thread the caller didn't authorise.

### 1.1 Front-end crates

2D-Engine is the ecosystem's generic home for drawing. Higher-level drawing APIs
are **optional crates in this repository** that turn a drawing description into
a `Scene` through the public `SceneBuilder` API, or a `Scene` into a vector
document through the public read interface (Doc 02 §7). The core never depends
on them.

| Crate | Turns … | Plan |
|---|---|---|
| `otf-2d-engine-draw` | A list of drawing steps as plain data into a scene: rect (with radius), ellipse, line, path, text box (wrapping, max lines, ellipsis), image, with fill, stroke, gradient, opacity, rotation and blend per step | TF.1 |
| `otf-2d-engine-canvas` | Canvas 2D calls, stateful as the web API defines them, into a scene | TF.2 |
| `otf-2d-engine-svg` | A scene into an SVG 1.1 string: paths, strokes, gradients, clips, layers, transforms, images as `data:` URIs, glyph runs as outlines. The vector counterpart of `otf-pdf-write` (D-96) | TF.3 |

Rules:

- A front-end depends on `otf-2d-engine-scene` and, when it draws text, on
  `otf-fonts`. Nothing in the core depends on a front-end.
- A writing front-end reads the scene through the public read interface only,
  as an outside writer would, and refuses what its format cannot express
  rather than dropping it.
- Front-ends keep §1's boundary: no files, no image decoding or encoding, no
  threads. Images arrive as `ImageRef`s from the caller's registry.
- **I-3 binds the core, not the Canvas adapter.** Canvas 2D is stateful by
  definition. `otf-2d-engine-canvas` holds that state itself and emits fully
  specified draws, so the scene stays immutable (P1).
- The draw crate's text box is plain width-based wrapping from
  `otf-fonts-layout`. Consumers with a box model — a browser, a UI toolkit — still
  lay out text themselves and hand over glyph runs (Doc 02 §6).
- **Document formats are not front-ends here.** A renderer for a file format
  needs that format's parser, so it lives in the format's project and builds
  scenes through the public API: PDF in `otf-pdf-render` (PDF repository), SVG
  in `otf-svg`. 2D-Engine never depends on them. Writing SVG needs no parser,
  so it is a front-end here (D-96). What they need from the engine is
  planned in milestone MD.

### 1.2 Sibling projects

| Project | Relation to 2D-Engine |
|---|---|
| `otf-fonts` | Fonts, shaping, layout. `otf-fonts-core` is a core dependency; the rest serve front-ends only (D-59) |
| `otf-pixels` | Image codecs and processing. A consumer: draws `otf-2d-engine-draw` scenes over images |
| `otf-pdf` | Reads and writes PDF. Renders PDF into scenes (`otf-pdf-render`) and writes scenes out as PDF through the vector interface (D-61) |
| `otf-svg` | Planned. Renders SVG into scenes. Writing SVG is `otf-2d-engine-svg`, here (D-96) |
| `otf-compress` | Compression. Not a 2D-Engine dependency |

No arrow points from 2D-Engine to any of them except `otf-fonts-core`.

In the ecosystem: `otf-pixels` draws `otf-2d-engine-draw` scenes over images, tile by
tile (its `draw` feature); ES-Runtime exposes them through `runtime:images`, and
later Canvas through `otf-2d-engine-canvas`.

---

## 2. Design principles

These are load-bearing. Violating any one of them breaks something downstream.

**P1 — The scene is immutable data, not a command stream.**
Once encoded, a scene is a plain buffer with no interior mutability. This is what makes off-thread encoding, structural diffing, caching, and serialisation possible. Every stateful-context renderer (Cairo, Canvas2D, Skia's `SkCanvas`) gave this up and can never get it back.

**P2 — Free-threaded from commit one.**
All public types are `Send`. Scene encoding happens on any thread. Rasterization is parallel over tiles. Retrofitting threading into a renderer is a rewrite; every renderer that tried has learned this.

**P3 — SIMD is a design constraint, not an optimisation.**
Data layout in stages 4–6 assumes vectorised lanes. Structure-of-arrays everywhere in the hot path. A scalar rasterizer cannot be vectorised later without being rebuilt.

**P4 — Backend-agnostic front half.**
Stages 1–4 produce a representation with no CPU-specific or GPU-specific concepts. Anything that leaks device knowledge into stages 1–4 is a bug.

Stage 2's output is additionally **resolution-independent**: curves are not flattened and no device tolerance is applied. This is what lets vector backends attach after stage 2 while raster backends continue through stages 3–4. See §6.

**P5 — Correctness has a reference path.**
Every optimisation (caching, damage tracking, fast paths) must be disableable by a flag, and output with it disabled must match output with it enabled. This is enforced in CI. Without this invariant the caching work in Doc 03 is unshippable.

**P6 — Linear premultiplied f32 is the model; u8 sRGB is a fast path.**
Not the other way round. See §7.

---

## 3. Pipeline overview

```
  ┌─────────┐   ┌─────────┐   ┌─────────┐   ┌─────────┐
  │ 1 ENCODE│──▶│2 RESOLVE│──▶│3 FLATTEN│──▶│ 4 BIN   │
  └─────────┘   └─────────┘   └─────────┘   └─────────┘
   Scene IR      Transforms     Curves →      Segments →
   built by      + clips        segments      sparse tiles
   consumer      resolved
  ─────────────── backend-agnostic ────────────────────┤
                                                       │
  ┌─────────┐   ┌─────────┐   ┌───────────┐            │
  │7 COMPOSE│◀──│6 FINE   │◀──│ 5 STRIPS  │◀───────────┘
  └─────────┘   └─────────┘   └───────────┘
   Layers,       Strips →       Coverage →
   blending      pixels         sparse strips
```

Stages 1–2 are shared by **all** backends, vector and raster. Stages 3–4 are raster-only. Stages 5–6 are raster-backend-specific. Stage 7 is shared in structure, backend-specific in execution. See §6 for the two seams.

---

## 4. Stage detail

### Stage 1 — Encode

**Input:** consumer API calls.
**Output:** `Scene` — flat arena buffers.

The consumer builds a scene through `SceneBuilder`. Internally this appends to parallel arrays: a tag stream, a path-data stream, a transform stream, a paint stream, a glyph-run stream.

Key properties:

- **Index handles, never pointers.** Every reference within the scene is a `u32` index. No `Rc`, no `Box`, no lifetimes threaded through the IR. This makes `Scene: Send + Sync`, serialisable, and cheap to hash.
- **Arena reuse.** `Scene::reset()` truncates without deallocating. Steady-state frames perform zero allocations.
- **No validation deferred.** Malformed input (non-finite coordinates, unbalanced layer push/pop) is rejected at encode time with a `Result`, not discovered mid-raster.

Encoding is pure CPU work with no device dependency, so it can happen on a worker thread while the previous frame rasterizes.

### Stage 2 — Resolve

**Input:** `Scene`.
**Output:** `ResolvedScene` — flattened draw list.

- Collapse the transform stack: every draw carries its final absolute affine.
- Collapse the clip stack: each draw carries a clip reference. Rectangular clips (the overwhelming majority in UI) become a simple bounding rect. Non-rectangular clips become a coverage mask over their bounding rect, rasterized once per clip into a reused buffer and multiplied into each draw's coverage in stage 6 (D-73, D-74).
- Cull draws whose bounds fall outside the target or outside the current damage region.
- Resolve layer boundaries into an explicit begin/end structure with known bounds.

After this stage there is no tree. There is a flat, ordered list. Nothing downstream walks a hierarchy.

### Stage 3 — Flatten

**Input:** curve segments.
**Output:** line segments within a specified error tolerance.

Use **Euler spiral / parallel-curve flattening** (Levien's method), not recursive midpoint subdivision. It produces measurably fewer segments for the same error bound, and segment count drives every subsequent stage's cost.

Stroke expansion happens here too: strokes become filled outlines via offset-curve fitting, with proper joins (miter/round/bevel) and caps. **Not** by emitting thick polylines — that approach produces visible artifacts at joins and cannot handle self-intersection correctly.

Dashing is a *path-to-path transform* applied before expansion, not a rasterizer feature.

**Tolerance is in device space**, computed from the resolved transform. A path scaled to 10× needs more segments; a path scaled to 0.1× needs fewer.

### Stage 4 — Bin

**Input:** line segments.
**Output:** per-tile segment lists.

Space is divided into tiles. Segments are assigned to every tile they touch.

- **Sparse:** only tiles actually touched allocate storage. A 4K target is ~2M pixels; a typical UI frame touches a small fraction.
- **Sorted:** segments within a tile are ordered for deterministic accumulation.
- **Tile geometry is tunable.** Start with strip height 4 and wide-tile width 256, then benchmark. Height 4 aligns with 128-bit SIMD lanes; treat these as parameters, not constants baked into algorithms.

Binning is embarrassingly parallel over the segment list, with a merge step.

### Stage 5 — Strip generation

**Input:** per-tile segments.
**Output:** sparse strips (alpha runs + winding deltas).

This is the sparse-strips technique. For each tile column, accumulate signed area analytically to produce exact coverage, then emit:

- **Alpha strips** — spans with partial coverage, carrying per-pixel alpha
- **Solid runs** — spans fully inside the shape, carrying only a winding delta

The second is the win. A large filled rectangle produces a handful of alpha strips at the edges and one solid run across the interior, rather than millions of coverage values.

**Analytic antialiasing** — signed-area accumulation, not supersampling. Supersampling costs N× the work for worse quality on near-horizontal edges.

### Stage 6 — Fine rasterization

**Input:** strips.
**Output:** pixels in the target buffer.

The hot loop. Design constraints:

- **SIMD across x.** The loops are plain Rust over runs of pixels, written so the compiler vectorizes them for the processor the program is built for: AVX2 with `x86-64-v3`, NEON on aarch64. No intrinsics and no runtime dispatch (D-124).
- **Threads across tiles.** Each wide tile is independent — no locking, no false sharing. Tiles are the parallelism unit.
- **Two precision pipelines.** A `u8` pipeline for speed (the default for opaque sRGB UI content) and an `f32` pipeline for accuracy (wide gamut, HDR, heavy compositing). Selected at runtime per render, not at compile time.
- **Paint evaluated inline.** Gradients and image sampling are computed per-span within the fine loop, not materialised into temporary buffers.

### Stage 7 — Compose

**Input:** rasterized layers.
**Output:** final target.

An explicit layer stack. `push_layer(clip, blend_mode, alpha)` allocates an offscreen region sized to the layer's resolved bounds — *not* full-screen. `pop_layer` composites it down.

A layer composites with group opacity and one of the sixteen CSS and PDF blend modes (D-103), and may be an isolated or a knockout group as PDF defines them (D-104); the other Porter-Duff operators and filters are later work. A layer at full opacity under `src-over` needs no buffer and is drawn straight through; only group opacity allocates one (D-86).

---

## 5. Threading model

Three thread classes:

| Class | Owns | Count |
|---|---|---|
| **Encode** | Building `Scene` | Any caller thread |
| **Coordinator** | Stages 2–4, dispatch | One per render call |
| **Worker** | Stages 5–6 per tile | Caller-provided pool |

2D-Engine **does not spawn threads**. The caller supplies a pool (or `None` for single-threaded). This keeps us composable inside consumers that already manage their own scheduling, and makes the engine usable in wasm where threading may be unavailable.

Known ceiling: parallel efficiency degrades past roughly 4–8 workers when a scene makes heavy use of layers and clips, because layers introduce ordering dependencies. Measure before promising scaling.

---

## 6. Backend abstraction

There are **two seams**, because vector and raster outputs diverge at different points.

```
Stage 1 encode → Stage 2 resolve
                      │
                      ├──▶ VECTOR SEAM: public read interface over ResolvedScene
                      │      ├──▶ otf-pdf   (PDF repository)   geometry preserved
                      │      └──▶ otf-svg   (own project)      geometry preserved
                      │             │
                      │             └── region rasterization ◀── what the format can't express
                      │
                      └──▶ Stage 3 flatten → Stage 4 bin
                                 │
                                 └──▶ RASTER SEAM: ResolvedScene + TileBins
                                        ├──▶ CpuBackend      stages 5–6 CPU, SIMD + threads
                                        ├──▶ HybridBackend   stage 5 CPU, stage 6 GPU
                                        └──▶ GpuBackend      stages 5–6 compute shaders
```

Vector outputs attach **before** stage 3. Flattening converts Béziers to line segments, which is precisely the information a vector target needs to keep. Binning is inherently raster — it assigns segments to pixel tiles — so neither stage may run on the vector path.

**Consequence for stage 2:** resolve must not bake device-resolution-dependent values into its output. Curves stay curves. Tolerances are computed in stage 3, not before it.

**The core writes no vector format (D-61, amended by D-96).** The vector seam is a **public, stable read interface** (Doc 02 §7): outside projects walk the resolved scene and get paths as curves, strokes as styles rather than outlines, transforms, clips, layers, paints, glyph runs with their source text, content tags, and colours as the producer gave them. PDF output lives in `otf-pdf` — one PDF writer in the ecosystem, which already handles objects, compression (`otf-compress`) and font subsetting (`otf-fonts`), and is not a dependency of this repository. SVG output is the front-end leaf `otf-2d-engine-svg` (§1.1): SVG needs no compression or subsetting — glyphs go out as outlines — so it fits Doc 01 §1 here, and it uses the same read interface as any outside writer.

Two trait tiers, sketched in Doc 02 §7:

- `VectorBackend` — implemented by outside projects; consumes `ResolvedScene` through the read interface
- `RasterBackend` — consumes `ResolvedScene` (plus `TileBins` once binning is frame-wide; until then it attaches after stage 2, D-81), emits pixels

Neither trait abstracts over device or file creation — a GPU backend needs a `wgpu::Device`, a PDF writer needs a document. Construction is backend-specific; rendering is generic.

**Vector fidelity is partial by nature, and the writer decides (D-62).** Blur, image filters, and blend modes with no target equivalent differ per format — SVG has filters that PDF lacks — so only the writer knows what to fall back on. The engine supplies the mechanism: **region rasterization** renders one layer, or a range of draws, over a given rectangle at a given resolution, and the writer embeds the image. Analytic AA is meaningless on the vector path — the consuming renderer supplies its own. Skia and Cairo handle fallback the same way.

**Data the raster path carries but never draws.** Source text on glyph runs (D-63) and content tags (D-65) exist for vector writers. They never change a pixel, and a change to them alone costs no raster work (D-66). Print colours (D-64) do change pixels — the raster path converts them — but reach the vector interface unchanged.

**Parity policy:** backends guarantee *visual* equivalence within a stated tolerance, **not** bit-identical output. Pixel-exact CPU/GPU parity is unsolved industry-wide and pursuing it forfeits most of the GPU's advantage. The conformance suite asserts perceptual difference below threshold, not equality.

---

## 7. Colour pipeline

- **Internal model:** linear-light, premultiplied alpha, `f32` per channel.
- **Colour space is data**, carried on the scene and on paints. Not a global.
- **Blend space is scene data too (D-100).** A scene composites in linear light unless it declares `BlendSpace::Srgb`, as content from CSS, Canvas 2D or PDF is specified to: then fills, coverage, layer opacity, images and shadows blend in gamma-encoded values. Linear light stays the model; the declaration records where the content's own specification says otherwise.
- **u8 sRGB fast path** is an optimisation applied when the whole render is provably sRGB, opaque-dominant, and within gamut. It must produce results within tolerance of the f32 path — asserted in CI.
- **Print colours are carried, not modelled.** CMYK and spot (named separation) colours are scene data (D-64). The raster path converts them to the internal model when it evaluates a paint — CMYK by the naive formula or a caller-supplied table (D-67), a spot through the alternate colour its producer supplies — and the vector interface hands the originals to `otf-pdf` and `otf-svg` unchanged. Overprint is open (Q-11).
- **Display P3 and HDR** fall out of this design rather than requiring a rewrite. This is the single highest-leverage "get it right by construction" decision in the spec.

---

## 8. Removed legacy

Each of these exists in older renderers for reasons that no longer hold. Excluding them is a deliberate, documented choice — not an oversight.

| Removed | Why it existed | Why it's gone |
|---|---|---|
| Stateful context (`save`/`restore`, current point) | PostScript-era interpreter model | Prevents immutability, off-thread encoding, and diffing (P1) |
| Fixed-point coordinates (24.8) | 1990s CPUs had slow FP | `f32` vectorises; SIMD makes it free |
| TrueType bytecode hinting | 96 DPI screens needed stem snapping | HiDPI is universal. Thousands of lines of interpreter for no visible benefit |
| Subpixel RGB AA (ClearType/LCD) | Same 96 DPI problem | Breaks under rotation, transparency, and non-RGB-stripe panels (OLED). Removes per-glyph gamma tables and RGB filter kernels — large simplification |
| sRGB-only 8-bit compositing | Memory was expensive | Blocks wide gamut and HDR permanently |
| Bitmap font strikes, legacy colour font formats | Predate scalable colour fonts | Variable fonts + COLRv1 natively; legacy formats via fallback only |
| Strings in the renderer API | Convenience | Shaping must live above layout — see Doc 02 §6. Text the renderer only carries through to vector writers, never reads, is not this (D-63) |
| Polyline stroke approximation | Cheap | Artifacts at joins, wrong under self-intersection |
| Dashing as a rasterizer feature | Historical | It's a path transform |
| Global state, error codes, `errno` patterns | C ABI constraints | `Result` + no statics; required for P2 |
| Implicit device pixels / DPI | Single-density displays | Scale is just a transform; API is logical coordinates throughout |
| Supersampled AA | Simple to implement | Analytic AA is faster and better |

---

## 9. Principal risks

**R1 — SIMD/threading retrofit.** *Severity: project-ending.* Stage 5's strip format and stage 6's memory layout must assume vectorised lanes and tile independence from the first commit. Mitigation: loops over runs of pixels with fixed-width arrays, measured built for `x86-64-v3` (D-124).

**R2 — Conflation artifacts.** Adjacent shapes sharing an edge can show seams under analytic AA with independent compositing. This is an open problem that current renderers still list as unresolved. Mitigation: accept in v1, document it, track upstream research.

**R3 — Cache correctness.** The incrementality work (Doc 03) is where subtle, intermittent, hard-to-reproduce bugs live. Mitigation: P5 invariant — every cache disableable, CI asserts identical output.

**R4 — Scope creep via consumers.** Consumers will ask for layout, hit testing, and text convenience APIs. Every one of them breaks §1. Mitigation: this document is the boundary; changes to §1 require explicit sign-off. Convenience APIs that are worth having go into front-end crates (§1.1), which use the public API like any consumer; the core boundary does not move.

**R5 — Rasterizer performance shortfall.** A first-attempt rasterizer may land slower than mature alternatives. Mitigation: benchmark against a known harness from P1 onward, not at the end. Set a target (within 2× of the reference at P3, within 1.2× at P7) and track it per-commit.
