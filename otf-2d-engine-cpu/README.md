<div align="center">

# otf-2d-engine-cpu

***The CPU backend for 2D-Engine: immutable scenes to pixels***

[crates.io](https://crates.io/crates/otf-2d-engine-cpu) | [Docs](https://docs.rs/otf-2d-engine-cpu) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> Renders an `otf-2d-engine-scene` into an 8-bit or float pixmap with
> analytic anti-aliasing, blending in linear light. The pixels are
> the same on every processor, it never spawns a thread of its own, and after
> the first frame it allocates nothing.

## Use it

```rust
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{FillRule, Paint, Scene, SceneBuilder, StrokeStyle};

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
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What is in it

- `CpuRenderer` (`Renderer<CpuBackend>`): fills, strokes with dashes,
  linear, radial and conic gradients, tiling patterns, rectangular, path and
  text clips, layers with group opacity, images, and glyph runs from `otf-fonts`
  in every PDF text render mode, `COLR` colour glyphs included
- `Pixmap`, or any caller-owned buffer through `TargetMut`, in premultiplied
  RGBA or BGRA 8-bit or RGBA `f32`
- Drawing onto the pixels a target already holds, such as a photo, with
  `RenderParams::backdrop`
- An `f32` pipeline for Display P3 and Rec.2020 colours, chosen per render
- Optional threads from a pool the caller supplies, and a glyph cache within
  a byte budget (`CacheBudgets`)

## Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3` (in `RUSTFLAGS`, or `build.rustflags` in Cargo's
configuration): the pixel loops are plain Rust that the compiler vectorizes for
the processor you name, and without it gradients and soft shadows take about
twice as long. The pixels are the same either way. In a virtual machine, use
the host's processor type, since others can hide AVX2.

## Status

0.x: no stability promise yet; the API may change between minor versions.
2D-Engine's stability policy binds from 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
