<div align="center">

# otf-2d-engine-draw

***Drawing as plain data: a list of steps, built into one 2D-Engine scene***

[crates.io](https://crates.io/crates/otf-2d-engine-draw) | [Docs](https://docs.rs/otf-2d-engine-draw) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> A drawing is a size, an optional background and a list of steps — shapes,
> groups, gradients, images — each carrying its own style. There is no
> current colour or transform to keep track of. Every field is checked before
> anything is encoded, so a drawing that arrives as JSON fails with the name
> of the field at fault, never a panic.

## Use it

```rust
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Color, Drawing, Limits, PathData, Radius, Resources, Step, Stroke, Style, build, parse_color,
};
use otf_2d_engine_scene::Scene;

let mut drawing = Drawing::new(320.0, 120.0);
drawing.background = Some(Color::WHITE.into());
drawing.steps.push(Step::Rect {
    x: 20.0,
    y: 20.0,
    width: 280.0,
    height: 80.0,
    radius: Radius::All(16.0),
    style: Style {
        stroke: Some(Stroke::new(parse_color("#0f172a")?, 2.0)),
        // Tailwind v4's blue-500.
        ..Style::fill(parse_color("oklch(62.3% 0.214 259.815)")?)
    },
});
drawing.steps.push(Step::Path {
    data: PathData::Svg("M40 60 L80 60 L60 90 Z".into()),
    style: Style::fill(parse_color("white")?),
});

let mut scene = Scene::new();
build(&drawing, &mut scene, &Resources::NONE, &Limits::default())?;

let mut pixmap = Pixmap::new(320, 120, PixelFormat::Rgba8Premul);
CpuRenderer::new().render(&scene, &mut pixmap.as_target(), &RenderParams::new(320, 120))?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The scene renders on `otf-2d-engine-cpu`, as here, or goes to a vector
writer such as `otf-pdf` unchanged.

## What is in it

- Steps: `Rect` with per-corner radii, `Ellipse`, `Line`, `Path`, `Image`
  with `fit`, `Text`, and `Group` with transform, opacity, blend, clip and a
  content tag
- Text boxes: wrapping, max lines with an ellipsis, alignment, right to
  left, complex scripts such as Tamil, and font fallback inside one box,
  laid out by `otf-fonts-layout` with fonts from an `otf-fonts-core`
  `Collection`; `measure_text` sizes a box before it is drawn
- `parse_font`: the CSS `font` shorthand, as Canvas 2D's `ctx.font` takes it
- Text render modes: stroked, invisible, and text that clips what follows
- Text of several styles and languages in one box, laid out as one paragraph
- CSS `white-space`, `word-break`, `overflow-wrap` and `word-spacing`, for a
  box and for each span
- Drop shadows of groups and of text, as CSS `drop-shadow()` and
  `text-shadow`; isolated and knockout groups
- Box shadows on rects and text boxes, outer and inset, as CSS
  `box-shadow` lists them
- Fills: colours, CMYK and spot inks, linear, radial and conic gradients,
  and repeating patterns
- Compositing as Canvas 2D and CSS do it, in gamma-encoded sRGB
- `parse_color`: hex, `rgb()`, `hsl()`, `oklab()`, `oklch()`, named colours
  and `device-cmyk()`, as CSS and Canvas 2D write them
- `parse_path`: SVG path data, arcs included
- `Limits` on steps, nesting, path commands, gradient stops, shadows, text and
  the work of laying it out, for drawings from untrusted input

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
