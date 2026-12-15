<div align="center">

# otf-2d-engine-raster

***2D-Engine's raster stages and the backend trait every renderer shares***

[crates.io](https://crates.io/crates/otf-2d-engine-raster) | [Docs](https://docs.rs/otf-2d-engine-raster) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> Stages 3–6 of the pipeline: flatten curves to line segments, bin them into
> tiles, build sparse strips and fill pixels, with scalar and SIMD kernels
> that agree bit for bit. `Renderer<B>` runs stage 2 and hands each resolved
> frame to a `RasterBackend`; `otf-2d-engine-cpu` is the backend most
> callers want.

## Use it

A backend sees each frame after stage 2 has resolved it:

```rust
use otf_2d_engine_color::Color;
use otf_2d_engine_geom::{Affine, PathBuilder, Rect, Vec2};
use otf_2d_engine_raster::{Capabilities, RasterBackend, RenderParams, RenderStats, Renderer};
use otf_2d_engine_scene::{FillRule, Paint, ResolvedScene, Scene, SceneBuilder};

/// Counts the draws it is given instead of drawing them.
#[derive(Default)]
struct Counter;

impl RasterBackend for Counter {
    type Target<'t> = usize;
    type Error = std::convert::Infallible;

    fn rasterize(
        &mut self,
        resolved: &ResolvedScene<'_>,
        target: &mut usize,
        _params: &RenderParams<'_>,
    ) -> Result<RenderStats, Self::Error> {
        *target += resolved.draws().len();
        Ok(RenderStats::default())
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::NONE
    }

    fn memory_usage(&self) -> usize {
        0
    }
}

let mut scene = Scene::new();
let mut sb = SceneBuilder::new(&mut scene);
let square = PathBuilder::new().rect(Rect::new(0.0, 0.0, 10.0, 10.0)).build();
let paint = Paint::Solid(Color::BLACK.into());
sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square)?;
// Outside a 64×64 surface: stage 2 culls it before the backend sees it.
sb.fill(FillRule::NonZero, Affine::translate(Vec2::new(500.0, 0.0)), &paint, &square)?;
sb.finish()?;

let mut drawn = 0;
Renderer::<Counter>::new().render(&scene, &mut drawn, &RenderParams::new(64, 64))?;
assert_eq!(drawn, 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What is in it

- `RasterBackend`, `Renderer<B>`, `RenderParams`, `RenderStats` and
  `Capabilities`: the seam between stage 2 and a backend
- `Flattener`: Euler-spiral flattening of fills and strokes, dashes included
- `Binner`, strips and the fine-raster kernels, scalar and SIMD (I-5)
- Pixel formats, caller-owned targets (`TargetMut`), image sources and the
  `ThreadPool` trait through which a caller lends threads
- Glyph outlines from `otf-fonts`

## Status

0.x: no stability promise yet; the API may change between minor versions.
2D-Engine's stability policy binds from 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
