<div align="center">

# otf-2d-engine-svg

***A 2D-Engine scene, written as an SVG 1.1 document***

[crates.io](https://crates.io/crates/otf-2d-engine-svg) | [Docs](https://docs.rs/otf-2d-engine-svg) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> The scene you render to pixels with `otf-2d-engine-cpu` goes to SVG
> unchanged: paths stay paths, gradients stay gradients, and text becomes
> outlines, so the file needs no font. Anything SVG 1.1 cannot say is an
> error, never dropped, and the same scene always gives the same bytes.

## Use it

```rust
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Size};
use otf_2d_engine_scene::{
    FillRule, Paint, Scene, SceneBuilder, SceneUnit, StrokeStyle,
};
use otf_2d_engine_svg::{SvgOptions, render_svg};

// A vector writer needs to know what a unit is: here, CSS pixels.
let mut scene = Scene::with_unit(SceneUnit::Pixel);
let mut sb = SceneBuilder::new(&mut scene);
let card = PathBuilder::new()
    .rounded_rect(Rect::new(8.0, 8.0, 152.0, 72.0), 12.0)
    .build();
sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0xf8fafcff), &card)?;
sb.stroke(&StrokeStyle::new(2.0), Affine::IDENTITY, &Paint::hex(0x0f172aff), &card)?;
let dot = PathBuilder::new().circle(Point::new(40.0, 40.0), 16.0).build();
sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x2b7fffff), &dot)?;
sb.finish()?;

let svg = render_svg(&scene, Size::new(160.0, 80.0), &SvgOptions::new())?;
assert!(svg.starts_with("<?xml"));
assert!(svg.contains("width=\"160\" height=\"80\""));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Glyph runs need the fonts the scene names, lent with
`SvgOptions::with_fonts`; images need their PNG or JPEG files, lent with
`SvgOptions::with_images`. A scene in points or millimetres is written in
`pt` or `mm`.

## What is in it

- Paths with their fill rule; strokes with dashes, caps, joins and miter
  limits
- Solid colours; CMYK and spot inks as their sRGB values
- Compositing: SVG composites in sRGB, so a scene that declares `BlendSpace::Srgb` (D-100) is drawn by a viewer as the engine draws it. A linear-light scene, the engine's default, differs in a viewer wherever it is translucent: a layer's opacity, a translucent colour, an antialiased edge
- Linear and radial gradients, with pad, repeat and reflect
- Tiling patterns, as `<pattern>`
- Clips, layers with opacity, and transforms
- Images as `data:` URIs, their PNG or JPEG bytes passed through
- Glyph runs as outline paths read from `otf-fonts-core`, synthetic bold
  and skew included; filled, stroked, as a clip, or left out when invisible
- Layers as groups with their clip, opacity, `mix-blend-mode` and
  `isolation`
- Soft masks, as `<mask>`, by alpha or luminosity
- Drop shadows of layers, as a `<filter>`
- Box shadows: the shape blurred by `feGaussianBlur` at CSS's σ, under a
  clip to outside the box, or inside it for an inset shadow
- Content tags as groups with an ID, a language and a `<title>`

Refused with an error: a blend mode reaching through a group that SVG
isolates (one with an opacity, clip, mask or blend mode), a knockout group with
a translucent element, overprint, image paints, conic gradients, a clip to synthetic bold text, different start and end caps, a radial focal point outside its
circle, colour glyphs, and a tag's structure role (unless told to leave roles out).

The output is safe to embed: every value is escaped, and the document has
no script, no event attribute and no external reference.

## Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3`; in a virtual machine, use the host's processor
type, since others can hide AVX2.

## Status

0.x: no stability promise yet; the API may change between minor versions.
2D-Engine's stability policy binds from 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
