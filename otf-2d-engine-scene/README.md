<div align="center">

# otf-2d-engine-scene

***2D-Engine's immutable scene: build it, resolve it, read it back as vectors***

[crates.io](https://crates.io/crates/otf-2d-engine-scene) | [Docs](https://docs.rs/otf-2d-engine-scene) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> A scene is a set of flat arenas behind `u32` handles: immutable once built,
> `Send + Sync`, and cheap to serialize. Stage 2 resolves it into draws with
> absolute transforms and collapsed clips, for a rasterizer or for a vector
> writer.

## Use it

Build a scene, then read it back the way a PDF or SVG writer does:

```rust
use otf_2d_engine_color::Color;
use otf_2d_engine_geom::{Affine, PathBuilder, PathEl, Point, Rect};
use otf_2d_engine_scene::{
    DrawItem, FillRule, Paint, ResolveParams, Resolver, Scene, SceneBuilder, SceneUnit,
};

let mut scene = Scene::with_unit(SceneUnit::Point);
let mut sb = SceneBuilder::new(&mut scene);
sb.fill(
    FillRule::NonZero,
    Affine::IDENTITY,
    &Paint::Solid(Color::from_srgb8(206, 68, 44, 255).into()),
    &PathBuilder::new()
        .move_to(Point::new(10.0, 80.0))
        .curve_to(Point::new(40.0, 0.0), Point::new(80.0, 0.0), Point::new(110.0, 80.0))
        .close()
        .build(),
)?;
sb.finish()?;

let page = Rect::new(0.0, 0.0, 595.0, 842.0);
let mut resolver = Resolver::default();
let resolved = resolver.resolve(&scene, &ResolveParams::new(page).without_culling());
for item in resolved.items() {
    if let DrawItem::Fill { path, .. } = item {
        // Curves stay curves: nothing is flattened for a vector writer.
        assert!(path.elements().any(|el| matches!(el, PathEl::CurveTo(..))));
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What is in it

- `Scene` and `SceneBuilder`: fills, strokes with dashes, glyph runs with
  their source text and PDF's text render modes, images, nested layers and clips, gradients, CMYK and
  spot colours with overprint, and content tags for accessibility
- `Resolver` (stage 2): absolute transforms, collapsed clips, culling and
  damage
- The vector read interface, `ResolvedScene::items()`: draws, layers and tags
  in paint order through views that allocate nothing
- `Scene::to_bytes` and `Scene::from_bytes`, a versioned binary format

## Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3`; in a virtual machine, use the host's processor
type, since others can hide AVX2.

## Status

0.x: the API and the byte format may change between minor versions. Both
become stability commitments at 2D-Engine 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
