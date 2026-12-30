<div align="center">

# otf-2d-engine-geom

***Geometry for 2D-Engine: points, rects, affine transforms and paths***

[crates.io](https://crates.io/crates/otf-2d-engine-geom) | [Docs](https://docs.rs/otf-2d-engine-geom) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> The vocabulary every other 2D-Engine crate speaks: `f64` coordinates at the
> surface, paths that keep their curves, and shapes that remember what they
> are.

## Use it

```rust
use otf_2d_engine_geom::{Affine, PathBuilder, PathShape, Point, Rect};

let card = PathBuilder::new()
    .rounded_rect(Rect::new(0.0, 0.0, 120.0, 80.0), 8.0)
    .build();
assert!(matches!(card.shape(), PathShape::RoundedRect(..)));

let turned = card.transformed(Affine::rotate_about(0.25, Point::new(60.0, 40.0)));
assert!(turned.control_bounds().width() > 120.0);
```

## What is in it

- `Point`, `Vec2`, `Size`, `Rect`, `RectRadii`
- `Affine`, with inversion and the scale bounds stroking and flattening need
- `Path` and `PathBuilder`: lines, quadratic and cubic Béziers, arcs,
  ellipses, rounded rectangles. A path built from a primitive remembers it
  (`PathShape`), so a renderer can take a fast path and a vector writer can
  emit `re` or `<rect>` instead of curves.

## Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3`; in a virtual machine, use the host's processor
type, since others can hide AVX2.

## Status

0.x: the API may change between minor versions. It becomes a stability
commitment at 2D-Engine 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
