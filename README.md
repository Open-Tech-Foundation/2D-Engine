<div align="center">

# 2D-Engine

***A 2D vector graphics engine for Rust: immutable scenes, linear-light rendering, a stable vector seam***

[crates.io](https://crates.io/crates/otf-2d-engine-scene) | [Docs](https://docs.rs/otf-2d-engine-scene) | [Architecture](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/01-architecture.md)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> A scene is built once and never mutated. The same scene renders to pixels
> on the CPU, or is read back as curves, strokes, clips, layers, text and
> print colours by a PDF or SVG writer — one description of a page, two kinds
> of output.

<div align="center">

<img src="docs/images/showcase.png" alt="A dusk landscape over water: an indigo-to-coral sky, stars, a low sun behind layered hills, its broken reflection on the water, and pines in silhouette — drawn entirely with 2D-Engine" width="100%">

*Rendered from one immutable scene by `otf-2d-engine-cpu`: linear and radial
gradients, dashed strokes, a rectangular clip, and translucent colours
composited in linear light. Recreate it with
`cargo run --release -p otf-2d-engine-cpu --example showcase`; the source is
[`examples/showcase.rs`](otf-2d-engine-cpu/examples/showcase.rs).*

</div>

```rust
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{FillRule, Paint, Scene, SceneBuilder, StrokeStyle};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(Color::from_srgb8(206, 68, 44, 255).into()),
        &PathBuilder::new().rounded_rect(Rect::new(16.0, 16.0, 240.0, 144.0), 12.0).build(),
    )?;
    sb.stroke(
        &StrokeStyle::new(4.0),
        Affine::IDENTITY,
        &Paint::Solid(Color::from_srgb8(24, 42, 96, 255).into()),
        &PathBuilder::new()
            .move_to(Point::new(32.0, 128.0))
            .curve_to(Point::new(96.0, 16.0), Point::new(160.0, 176.0), Point::new(224.0, 48.0))
            .build(),
    )?;
    sb.finish()?;

    let mut pixmap = Pixmap::new(256, 160, PixelFormat::Rgba8Premul);
    let mut renderer = CpuRenderer::new(); // keep it: frames after the first allocate nothing
    let stats = renderer.render(&scene, &mut pixmap.as_target(), &RenderParams::new(256, 160))?;
    assert_eq!(stats.draws_resolved, 2);
    Ok(())
}
```

> [!NOTE]
> **Pre-1.0.** `otf-2d-engine-geom`, `-color`, `-scene`, `-raster`, `-cache`,
> `-cpu` and `-draw` are published at 0.x; the `otf-2d-engine` facade is not
> yet (use it from git). The API and the scene byte format can change between
> minor versions; see the
> [changelog](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/CHANGELOG.md).

## Why 2D-Engine

| Need | How 2D-Engine meets it |
| --- | --- |
| 🧊 **Immutable scenes** | Flat arenas behind `u32` handles: `Send + Sync`, no interior mutability, serializable to a versioned byte format. Build on one thread, render on another. |
| 📄 **Vector output without a second model** | `ResolvedScene::items()` hands PDF and SVG writers curves as curves, strokes as styles with their dashes, clips, layers, glyph runs with their source text, and content tags. |
| 🖨️ **Print colours** | CMYK and spot colours with per-draw overprint, carried as given for vector writers and converted only when rasterizing — naively or through a table from an output-intent profile. |
| 🌗 **Correct blending** | Colours blend in linear light, premultiplied, then encode to sRGB: no dark fringes on antialiased edges or translucent overlaps. |
| 🧩 **Embeddable** | The engine spawns no threads (the caller lends a pool), reads no files, and decodes no images. No required third-party crates (D-83). |
| 🔁 **Steady-state frames allocate nothing** | Every stage keeps its workspace across frames; tests count allocations to hold it. |
| 🦀 **Safe Rust** | `unsafe` is forbidden in every published crate. |

## Compared with other libraries

| | **2D-Engine** | tiny-skia | vello_cpu |
| --- | --- | --- | --- |
| **Blending** | Linear light | sRGB | sRGB |
| **Vector read-back (PDF/SVG)** | Yes, stable interface | No | No |
| **CMYK, spot, overprint** | Carried and converted | No | No |
| **Dashes** | Yes | Yes | No |
| **Threading** | Caller's pool | None | Built-in |
| **Maturity** | New (0.x) | Mature | New (0.x) |

### Speed today

Median ms per frame at 1920×1080, one thread, i7-8700K:

| Scene | **2D-Engine** | tiny-skia 0.11 | vello_cpu 0.4 |
| --- | --- | --- | --- |
| One full-surface rect | 2.3 | 0.53 | 0.53 |
| 960 rounded rects | 42.4 | 8.6 | 3.1 |
| 256 circles | 64.5 | 13.2 | 3.7 |
| 192 stroked rings | 42.5 | 12.3 | 3.6 |

2D-Engine is not fast yet. Part of the gap is the linear-light blend, a
deliberate quality choice; the rest is work ahead — batching threads per
frame rather than per draw, and per-stage profiling — tracked in the
[plan](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/04-implementation-plan.md).
Each commit is gated against [its own baseline](benchmarks/baseline.json) so it
only gets faster.

## Built for

| Project | Uses |
| --- | --- |
| [`otf-pdf`](https://github.com/Open-Tech-Foundation/PDF) | Writes PDF pages from scenes through the vector interface (planned: rendering pages to images through the CPU backend) |
| `otf-svg` | Reading and writing SVG the same way (planned) |

2D-Engine itself knows no file format: readers and writers live in the
project that owns the format.

## Install

```sh
cargo add otf-2d-engine-scene otf-2d-engine-geom otf-2d-engine-color otf-2d-engine-cpu
```

Add `otf-2d-engine-draw` to describe drawings as data instead. Requires
Rust 1.98.1+.

### Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3` (in `RUSTFLAGS`, or `build.rustflags` in Cargo's
configuration): the pixel loops are plain Rust that the compiler vectorizes for
the processor you name, and without it gradients and soft shadows take about
twice as long. The pixels are the same either way. In a virtual machine, use
the host's processor type, since others can hide AVX2.


## What it draws

| Feature | Status |
| --- | --- |
| Fills (non-zero, even-odd), lines, quadratic and cubic Béziers | ✅ |
| Strokes: joins, caps, miter limits, dashes | ✅ |
| Linear, radial and conic gradients, pad/repeat/reflect | ✅ |
| Rectangular and arbitrary path clips, nested | ✅ |
| CMYK and spot colours | ✅ |
| Images, nearest and bilinear, from caller-decoded pixels | ✅ |
| Layers with group opacity (`src-over`) | ✅ |
| Drawing steps as plain data (`otf-2d-engine-draw`): shapes, groups, gradients, images, text boxes, SVG path strings, CSS colours and fonts | ✅ DA.1, DA.2, DA.4 |
| SVG 1.1 output (`otf-2d-engine-svg`): paths, strokes, gradients, clips, layers, images, text as outlines | ✅ TF.3 |
| Checked against resvg's SVG test suite (761 files, both pipelines) | ✅ M3 gate |
| f32 pipeline for wide gamut and heavy compositing | ✅ |
| Text: glyph runs from `otf-fonts`, glyph cache | ✅ T4.1–T4.6: outlines, A8 glyph cache with budget, `COLR` v0/v1 colour glyphs in an RGBA atlas, synthetic bold and slant, 54 text goldens |
| Tile cache and incremental redraw | Planned (M5) |
| Blend modes, blur | Planned (M6) |
| GPU backend | Planned (v2) |

## Crates

| Crate | Role | On crates.io |
| --- | --- | --- |
| [`otf-2d-engine-geom`](https://crates.io/crates/otf-2d-engine-geom) | Points, rects, affine transforms, paths that keep their curves | 0.1 |
| [`otf-2d-engine-color`](https://crates.io/crates/otf-2d-engine-color) | Colour spaces, transfer functions, CMYK, blending | 0.1 |
| [`otf-2d-engine-scene`](https://crates.io/crates/otf-2d-engine-scene) | **Start here.** Scene, builder, stage 2 resolve, vector read interface, byte format | 0.1 |
| [`otf-2d-engine-raster`](https://crates.io/crates/otf-2d-engine-raster) | Stages 3–6: flatten, bin, strips, fine raster; the `RasterBackend` trait | 0.1 |
| [`otf-2d-engine-cache`](https://crates.io/crates/otf-2d-engine-cache) | Glyph cache within a byte budget; tile and node caches later | 0.1 |
| [`otf-2d-engine-cpu`](https://crates.io/crates/otf-2d-engine-cpu) | The CPU backend and `Pixmap` | 0.1 |
| [`otf-2d-engine-draw`](https://crates.io/crates/otf-2d-engine-draw) | Drawing steps as plain data, built into one scene; text boxes; CSS colours, fonts and SVG path strings | 0.1 |
| [`otf-2d-engine-svg`](https://crates.io/crates/otf-2d-engine-svg) | Writes a scene as an SVG 1.1 document; glyphs as outlines, images as `data:` URIs | 0.3 |
| `otf-2d-engine` | The facade: one dependency for scene, raster, CPU backend and caches | At 1.0 |

## Design

| Pillar | In one line |
| --- | --- |
| **Seven stages** | Encode → resolve → flatten → bin → strips → fine raster → compose; vector writers attach after resolve, raster backends continue. |
| **Resolution-independent until stage 3** | Resolve keeps curves and applies no tolerance, so one resolved scene serves every output. |
| **Sparse strips** | Coverage is computed only along edges; shape interiors are filled as spans. |
| **Vectorized by the compiler** | The pixel loops are plain safe Rust, written to vectorize; the bytes are the same for every processor and thread count. |
| **Caller owns resources** | Threads, images, fonts, time and memory budgets come from the embedder. |

## Documentation

| Doc | Purpose |
| --- | --- |
| [00-rules.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/00-rules.md) | The hard invariants and working rules every change keeps |
| [01-architecture.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/01-architecture.md) | Scope, pipeline stages, threading, backends, colour |
| [02-scene-ir-and-api.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/02-scene-ir-and-api.md) | The scene format and the public API |
| [03-incrementality.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/03-incrementality.md) | Damage tracking and caching |
| [04-implementation-plan.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/04-implementation-plan.md) | Milestones, tasks, decisions, open questions |
| [05-draw-api.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/05-draw-api.md) | The stateless drawing API |
| [CHANGELOG.md](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/CHANGELOG.md) | What changed, per release |

## Develop

```sh
tsr ci            # what a pull request must pass: fmt, clippy, invariants, tests, doctests, docs
tsr msrv          # Rust 1.98.1
tsr bench         # benchmarks, local only: fails any more than 5% slower than the baseline
tsr bench:bless   # re-record the baseline, with a reason in the commit
```

Tasks are defined in `tasks.toml` and run with [tsr](https://tsr.opentechf.org).
Golden images live under `otf-2d-engine-cpu/tests/golden/`. Benchmarks never
run in CI, where shared runners make the numbers noise; run them on a quiet
machine and update the numbers here when the baseline moves.

## License

Apache-2.0 — see [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
