<div align="center">

# otf-2d-engine-color

***Colour for 2D-Engine: spaces, transfer functions, print colours and blending***

[crates.io](https://crates.io/crates/otf-2d-engine-color) | [Docs](https://docs.rs/otf-2d-engine-color) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> Linear-light, premultiplied `f32` inside; `u8` sRGB only at the edges. Each
> colour carries its own space, so there is no global colour context to get
> out of sync.

## Use it

```rust
use otf_2d_engine_color::{Cmyk, Color, ColorSpace, ProcessColor};

let brand = Color::from_srgb8(206, 68, 44, 255);
assert_eq!(brand.to_srgb8(), [206, 68, 44, 255]);
let wide = brand.convert_to(ColorSpace::DisplayP3);
assert_eq!(wide.space, ColorSpace::DisplayP3);

// Print colours are carried as given; converting them is the caller's call.
let ink = ProcessColor::from(Cmyk::new(0.0, 0.7, 0.9, 0.1));
let preview = ink.to_rgb(None); // `None`: the naive formula, into sRGB
assert!(preview.r > preview.b);
```

## What is in it

- `Color` in sRGB, linear sRGB, Display P3 and Rec. 2020, with exact transfer
  functions and gamut conversion
- `Cmyk`, `ProcessColor` and `CmykConversion`: CMYK as given, converted to RGB
  through the naive formula or a table built from an output-intent profile
- `BlendMode`: the sixteen CSS and PDF blend modes over Porter-Duff
  source-over, premultiplied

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
