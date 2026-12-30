# 2D-Engine — Scene IR & Public API

**Status:** Draft for review
**Depends on:** Doc 01 (Architecture)

---

## 1. Crate layout

```
otf-2d-engine/
├── otf-2d-engine-geom/        Points, affines, rects, Béziers, path data
├── otf-2d-engine-color/       Colour spaces, conversion, blend math
├── otf-2d-engine-scene/       Scene IR, SceneBuilder, encoding, hashing
├── otf-2d-engine-raster/      Stages 3–6: flatten, bin, strips, fine raster
├── otf-2d-engine-cpu/         CPU backend (assembles the above)
├── otf-2d-engine-cache/       Damage tracking, tile cache, glyph cache (Doc 03)
├── otf-2d-engine-draw/        OPTIONAL front-end: drawing steps as data → Scene (Doc 01 §1.1)
├── otf-2d-engine-canvas/      OPTIONAL front-end, later: Canvas 2D calls → Scene
├── otf-2d-engine-svg/         OPTIONAL front-end: Scene → SVG 1.1 string (Doc 01 §1.1, D-96)
├── otf-2d-engine-gpu/         POST-V1: wgpu backend
└── otf-2d-engine/      Facade: re-exports the common path
```

### Dependency rules

- `otf-2d-engine-scene` depends on `otf-2d-engine-geom` + `otf-2d-engine-color`. Nothing else.
- `otf-2d-engine-raster` never depends on `otf-2d-engine-cache`. Caching wraps rasterization; it is not woven through it. This enforces Doc 01 P5.
- Front-end crates (`otf-2d-engine-draw`, `otf-2d-engine-canvas`, `otf-2d-engine-svg`) depend on `otf-2d-engine-scene` and, for text, on `otf-fonts`. **Nothing in the core depends on a front-end.** They are leaves. `otf-2d-engine-svg` reads the scene through the public read interface (§7) only, never the arena's records.
- Shaping, bidi and font fallback come from the sibling project `otf-fonts`, not from a crate here (D-59).
- No crate in the v1 set depends on `wgpu`, `winit`, or any windowing crate.
- No crate here writes PDF (D-61). The one vector writer here is the front-end `otf-2d-engine-svg` (D-96). Outside vector writers (`otf-pdf`) depend on `otf-2d-engine-scene` for the read interface and on `otf-2d-engine-cpu` for region rasterization (§7).

### External dependencies (v1)

Shipped crates take no third-party crate unless it comes from a top-tier provider and writing it ourselves would be a project of its own (D-83). Today they have none; the only planned entries are the organisation's own font crates.

| Crate | Purpose | Justification |
|---|---|---|
| `otf-fonts-core` | Font loading and outline extraction | Sibling OTF project over Fontations (`skrifa`, `read-fonts`); do not write a font parser. Closes Q-03 |
| `otf-fonts-shape`, `otf-fonts-layout` | Shaping and text boxes | **Front-end crates only**; never a core dependency |

Explicitly **not** taken as dependencies in v1: `kurbo`, `peniko`, `lyon`, `tiny-skia`. Geometry types are ours, because they are the public API surface and must be stable independent of upstream churn.

Every crate uses `std` (D-83). Each consumer in the organisation — `otf-pdf`, `otf-pixels`, `otf-fonts`, ES-Runtime — runs on an operating system, and `wasm32` has `std` too; a `no_std` build would only serve bare-metal targets no one asked for, at the cost of a float-maths dependency.

---

## 2. Memory layout

### Arena encoding

The `Scene` is not a tree of objects. It is a set of parallel buffers.

```rust
pub struct Scene {
    /// One tag per draw command, in submission order.
    tags:       Vec<DrawTag>,
    /// Path segment data, densely packed. Indexed by PathRef.
    path_data:  Vec<f32>,
    /// Path descriptors: offset + length into path_data.
    paths:      Vec<PathDesc>,
    /// Affine transforms, deduplicated.
    transforms: Vec<Affine>,
    /// Paints: solid, gradient, image.
    paints:     Vec<Paint>,
    /// Gradient stop runs, densely packed.
    stops:      Vec<ColorStop>,
    /// Glyph runs.
    glyph_runs: Vec<GlyphRunDesc>,
    /// The face behind each FontRef a run names: fingerprint of the font
    /// file and face index, sorted by handle (§6, D-97).
    fonts:      Vec<FontDesc>,
    /// Glyphs, densely packed. Indexed by GlyphRunDesc.
    glyphs:     Vec<Glyph>,
    /// Layer push/pop records.
    layers:     Vec<LayerDesc>,
    /// The runs each text clip is made of, with their transforms (§6, D-106).
    clip_runs:  Vec<ClipRunDesc>,
    /// Content hashes for structural sharing (Doc 03).
    node_hashes: Vec<NodeHash>,
    /// CMYK and spot colours as the producer gave them (§4, D-64).
    print_colors: Vec<PrintColorDesc>,
    /// UTF-8: glyph-run source text, spot names, tag roles and IDs.
    /// Carried for vector writers; never read by the raster path.
    text:       Vec<u8>,
    /// Glyph → source-text cluster offsets, one per glyph (§6, D-63).
    clusters:   Vec<u32>,
    /// Spot colour names, as runs of `text` (D-64).
    spots:      Vec<RunRec>,
    /// Content tags: role, ID, alt and lang as runs of `text` (§5, D-65).
    /// Opened and closed by `BeginTag`/`EndTag` entries in `tags` (D-80).
    content_tags: Vec<ContentTagDesc>,
    /// Box shadows: box, corner radii (across and down, D-119), offset, blur, spread, inset (D-99).
    shadows:    Vec<ShadowDesc>,
    /// Physical meaning of a coordinate value of 1.0.
    unit: SceneUnit,
    /// Where colours mix: linear light, or sRGB as CSS, Canvas 2D and PDF
    /// specify. Set once, before anything is drawn (D-100).
    blend_space: BlendSpace,
}

/// What one coordinate unit means. Set once per scene, never per draw.
pub enum SceneUnit {
    /// Unitless. Consumer owns all scaling. Raster targets only.
    Logical,
    /// 1.0 = one device pixel.
    Pixel,
    /// 1.0 = one point (1/72 inch).
    Point,
    /// 1.0 = one millimetre.
    Millimeter,
}
```

### Why the unit lives on the scene

Raster backends ignore it entirely — the consumer has already baked scale into the transform, and output is pixels regardless.

Vector backends **require** it. PDF's coordinate system is physical: 1pt = 1/72 inch, an A4 page is 595 × 842 points. A vector backend given a `Logical` scene cannot know whether `1.0` means a pixel, a point, or a millimetre, and guessing produces silently wrong output on paper.

```rust
impl VectorBackend {
    /// Errors with `UnitRequired` when scene.unit == SceneUnit::Logical.
}
```

Erroring is deliberate. A vector backend that assumes a unit will produce a plausible-looking PDF at the wrong physical size, which is worse than a failure.

Inches and metres are conversions, not variants:

```rust
impl SceneUnit {
    pub fn inches(v: f64) -> f64 { v * 72.0 }      // → points
    pub fn meters(v: f64) -> f64 { v * 1000.0 }    // → millimetres
    /// Pixels per scene unit at `dpi`. `None` for `Logical`, `Some(1.0)` for `Pixel`.
    /// Used by region rasterization (§7).
    pub fn pixels_per_unit(self, dpi: f64) -> Option<f64>;
}
```

**Why structure-of-arrays:**

1. SIMD requires contiguous homogeneous data. AoS makes vectorisation impossible in stages 3–5.
2. Cache locality — stage 3 touches only `path_data`, never paint or glyph bytes.
3. Cheap hashing — hashing a contiguous byte range is a single pass.
4. Trivially serialisable — the whole scene is POD.

**Handles, not pointers:**

```rust
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct PathRef(u32);
pub struct PaintRef(u32);
pub struct TransformRef(u32);
pub struct GlyphRunRef(u32);
```

Consequence: `Scene: Send + Sync`, no lifetimes in the public API, no borrow-checker friction for consumers, and the scene can cross a thread boundary or be written to disk unchanged.

### Allocation policy

```rust
impl Scene {
    /// Clears contents, retains capacity. Zero allocations in steady state.
    pub fn reset(&mut self);
    /// Reports current arena usage, for consumer budgeting.
    pub fn memory_usage(&self) -> SceneMemory;
}
```

The intended consumer pattern is one long-lived `Scene` per surface, `reset()` per frame. Frame N+1 reuses frame N's allocations.

---

## 3. Geometry types

`otf-2d-engine-geom` is deliberately small. It is public API, so every type here is a stability commitment.

```rust
pub struct Point { pub x: f64, pub y: f64 }
pub struct Vec2  { pub x: f64, pub y: f64 }
pub struct Size  { pub width: f64, pub height: f64 }
pub struct Rect  { pub x0: f64, pub y0: f64, pub x1: f64, pub y1: f64 }

/// Row-major 2x3 affine: [a b c d e f]
pub struct Affine([f64; 6]);

impl Affine {
    pub const IDENTITY: Affine;
    pub fn translate(v: Vec2) -> Affine;
    pub fn scale(s: f64) -> Affine;
    pub fn scale_non_uniform(sx: f64, sy: f64) -> Affine;
    pub fn rotate(radians: f64) -> Affine;
    pub fn then(self, other: Affine) -> Affine;
    pub fn inverse(self) -> Option<Affine>;
    /// Largest singular value — drives flattening tolerance.
    pub fn max_scale(self) -> f64;
}
```

**`f64` in the public API, `f32` internally.** Consumers work in world coordinates where `f32` precision fails at scale (a browser page can be 100k logical pixels tall). Conversion to `f32` happens after transform resolution in stage 2, when coordinates are device-local and bounded.

### Path representation

```rust
pub enum PathEl {
    MoveTo(Point),
    LineTo(Point),
    QuadTo(Point, Point),
    CurveTo(Point, Point, Point),
    ClosePath,
}

pub struct PathBuilder { /* ... */ }

impl PathBuilder {
    pub fn move_to(&mut self, p: impl Into<Point>) -> &mut Self;
    pub fn line_to(&mut self, p: impl Into<Point>) -> &mut Self;
    pub fn quad_to(&mut self, c: impl Into<Point>, p: impl Into<Point>) -> &mut Self;
    pub fn curve_to(&mut self, c1: impl Into<Point>, c2: impl Into<Point>,
                    p: impl Into<Point>) -> &mut Self;
    pub fn close(&mut self) -> &mut Self;

    /// Convenience constructors — these are the UI hot path.
    pub fn rect(&mut self, r: Rect) -> &mut Self;
    pub fn rounded_rect(&mut self, r: Rect, radii: RectRadii) -> &mut Self;
    pub fn ellipse(&mut self, center: Point, radii: Vec2) -> &mut Self;
}
```

**No arcs, no conics in the IR.** Arcs are converted to cubics at build time. This keeps stages 3–5 handling exactly three primitive types. Conic sections are added later only if a consumer demonstrates need.

**`rounded_rect` is a first-class primitive**, not sugar. It is the single most common shape in application UI and gets a dedicated fast path in binning that skips general curve handling. Same for axis-aligned `rect`.

---

## 4. Paint

```rust
pub enum Paint {
    Solid(PaintColor),
    LinearGradient { start: Point, end: Point, stops: StopsRef, extend: Extend },
    RadialGradient { center: Point, radius: f32, focal: Option<Point>,
                     stops: StopsRef, extend: Extend },
    /// CSS's conic-gradient (D-118): radians clockwise from straight up, and
    /// where offsets 0 and 1 lie in turns from there.
    ConicGradient { center: Point, start_angle: f64, turns: (f64, f64),
                    stops: StopsRef, extend: Extend },
    Image { image: ImageRef, sampling: Sampling, transform: TransformRef },
    /// Repeats a pattern this scene defines (D-105). `color` for an
    /// uncoloured one.
    Pattern { pattern: PatternRef, transform: TransformRef, color: Option<PaintColor> },
}

pub enum Extend { Pad, Repeat, Reflect }

pub enum Sampling { Nearest, Bilinear }
```

Gradient stops carry a `PaintColor` too, so a gradient between two CMYK colours reaches a PDF writer as one. `Paint::Solid` takes a `PaintColor`; `From<Color>` keeps the RGB case a one-word change.

Deferred to P5: mesh gradients, `Sampling::Bicubic`, mipmapped image sampling.

### Tiling patterns (D-105)

```rust
pub struct Tiling {
    pub rect: Rect,          // the tile box, in pattern space; content is cut to it
    pub x_step: f64,         // from one tile to the next
    pub y_step: f64,
    pub uncolored: bool,     // a stencil: each paint gives the colour
}
```

`push_pattern(&Tiling)` begins a pattern, `pop_pattern()` ends it and returns its `PatternRef`. What is drawn between them is its content: ordinary draw tags between `BeginPattern` and `EndPattern` markers in the same arena, so the IR still holds no pointers (I-2). Stage 2 skips them where they stand; `Resolver::resolve_pattern(scene, pattern, params)` reads them as a scene of their own, which is how a renderer or a vector writer gets them.

- `transform` maps pattern space into the space of the path being painted, before the draw's own transform, as for image paints (D-85).
- A tile larger than its step overlaps its neighbours, up to `MAX_PATTERN_OVERLAP` times (8), tiles further right and down on top; a smaller one leaves gaps.
- A pattern may be painted with patterns that are not, `MAX_PATTERN_DEPTH` (2) deep. An uncoloured one holds solid colours only, of which only the alpha counts. No pattern holds content tags.
- One step at device size must fit `MAX_PATTERN_CELL_BYTES` (64 MiB); a render that needs more is `RenderError::PatternTooLarge`, before anything is drawn.

### Colour

```rust
pub struct Color {
    /// Linear-light, premultiplied.
    pub r: f32, pub g: f32, pub b: f32, pub a: f32,
    pub space: ColorSpace,
}

pub enum ColorSpace { Srgb, DisplayP3, Rec2020, /* extensible */ }

impl Color {
    /// Convenience for the common case. Converts to linear internally.
    pub fn from_srgb8(r: u8, g: u8, b: u8, a: u8) -> Color;
    pub fn from_rgba_f32(r: f32, g: f32, b: f32, a: f32) -> Color;
}
```

Colour space travels with the colour, per Doc 01 §7. There is no global colour context.

### Print colours

CMYK and spot colours are scene data the engine does not composite in (D-64). The raster path converts them when it evaluates the paint; the vector interface (§7) returns them unchanged.

```rust
// otf-2d-engine-color
/// Device CMYK, components in 0..=1, straight (not premultiplied) alpha.
pub struct Cmyk { pub c: f32, pub m: f32, pub y: f32, pub k: f32, pub a: f32 }

pub enum ProcessColor { Rgb(Color), Cmyk(Cmyk) }

// otf-2d-engine-scene
pub enum PaintColor {
    Process(ProcessColor),
    /// A named separation at a tint. `alternate` is the colour at this tint,
    /// already evaluated by the producer (a PDF tint transform is a function
    /// the engine does not run). It is what the raster path draws.
    Spot { spot: SpotRef, tint: f32, alternate: ProcessColor },
}

impl SceneBuilder<'_> {
    /// Interns a separation name. Same name, same `SpotRef`.
    pub fn spot(&mut self, name: &str) -> Result<SpotRef, EncodeError>;
}
```

- **CMYK → RGB** (D-67) is the naive formula into sRGB unless the caller supplies a table:

```rust
pub struct RenderParams {
    // ...
    /// CMYK → linear RGB. `None` = the naive formula into sRGB.
    pub cmyk: Option<&CmykConversion>,
}

/// A 4-D grid over C, M, Y, K, sampled at `grid` points per axis, each
/// entry a linear-light RGB triple in `space`. Built by the caller (e.g.
/// `otf-pdf` from an output-intent ICC profile); the engine only interpolates.
pub struct CmykConversion<'t> { pub grid: u8, pub space: ColorSpace, pub table: &'t [[f32; 3]] }
```
- **DeviceN** (several named colorants at once) is not in this set; add it only when a writer needs it.
- **Images** stay in the caller's registry, so a writer embeds the caller's original pixels; nothing here converts them.
- **Overprint** is per-draw (D-76), not a colour property — see `DrawOptions` in §5. It is carried to vector writers and ignored by the raster path; simulating it is Q-11.

---

## 5. SceneBuilder

The encoding API. Note what it is *not*: there is no `save()`, no `restore()`, no current point, no current paint. Every call is self-contained.

```rust
pub struct SceneBuilder<'a> { scene: &'a mut Scene, /* ... */ }

impl<'a> SceneBuilder<'a> {
    pub fn new(scene: &'a mut Scene) -> Self;

    // ---- Shape drawing ----

    pub fn fill(
        &mut self,
        rule:      FillRule,
        transform: Affine,
        paint:     &Paint,
        path:      &Path,
    ) -> Result<(), EncodeError>;

    pub fn stroke(
        &mut self,
        style:     &StrokeStyle,
        transform: Affine,
        paint:     &Paint,
        path:      &Path,
    ) -> Result<(), EncodeError>;

    /// The same with per-draw options (D-76). `fill` passes the default.
    pub fn fill_with(&mut self, rule: FillRule, transform: Affine, paint: &Paint,
                     path: &Path, options: &DrawOptions) -> Result<(), EncodeError>;

    pub fn stroke_with(&mut self, style: &StrokeStyle, transform: Affine,
                       paint: &Paint, path: &Path,
                       options: &DrawOptions) -> Result<(), EncodeError>;

    // ---- Text ----

    /// Records the face `font` stands for (D-97), once per handle, before a
    /// run names it: `FontIdentity::new(font.fingerprint(), font.index())`.
    /// The same face again is a no-op; another face is `FontConflict`.
    pub fn add_font(&mut self, font: FontRef, identity: FontIdentity)
        -> Result<(), EncodeError>;

    /// Glyph runs only. 2D-Engine does not accept strings — see §6.
    /// A font no `add_font` identified is `UnknownFont`.
    pub fn draw_glyphs(
        &mut self,
        font:      FontRef,
        size:      f32,
        transform: Affine,
        paint:     &Paint,
        glyphs:    &[Glyph],
        options:   GlyphOptions,
        /// What the run was shaped from, for vector writers — §6.
        text:      Option<SourceText<'_>>,
    ) -> Result<(), EncodeError>;

    pub fn draw_glyphs_with(&mut self, /* the same arguments */
                            draw: &DrawOptions) -> Result<(), EncodeError>;

    /// The same with every option: a text render mode, and the stroke style
    /// and paint of a mode that strokes (§6, D-106). A stroke without such
    /// a mode, or the reverse, is `InvalidTextStroke`.
    pub fn draw_text_run(&mut self, run: &TextRun<'_>) -> Result<(), EncodeError>;

    /// Opens a layer clipped to the text drawn in the current layer by the
    /// clipping modes, since the layer opened or its last text clip; closed
    /// by `pop_layer`. With no such text it is `NoTextClip`.
    pub fn push_text_clip(&mut self) -> Result<(), EncodeError>;

    // ---- Images ----

    /// Draws the image's rectangle `[0, w] × [0, h]`, placed by `transform`
    /// from image space (texel `(i, j)` covers `[i, i+1) × [j, j+1)`),
    /// with an antialiased edge (D-85).
    pub fn draw_image(
        &mut self,
        image:     ImageRef,
        transform: Affine,
        sampling:  Sampling,
        alpha:     f32,
    ) -> Result<(), EncodeError>;

    /// The transform a `Paint::Image` names: image space to the space of
    /// the path it paints, before the draw's own transform. Outside the
    /// image the paint is transparent (D-85).
    pub fn intern_transform(&mut self, transform: Affine)
        -> Result<TransformRef, EncodeError>;

    // ---- Blend space ----

    /// Where the scene's colours mix (D-100): `BlendSpace::LinearLight`,
    /// the default, or `BlendSpace::Srgb` for content whose specification
    /// composites in gamma-encoded sRGB (CSS, Canvas 2D, PDF). Once per
    /// scene, before anything is drawn: `EncodeError::BlendSpaceTooLate`
    /// after. Header byte 21 of the byte format.
    pub fn set_blend_space(&mut self, space: BlendSpace) -> Result<(), EncodeError>;

    // ---- Box shadows ----

    /// One shadow of a CSS `box-shadow` list, in a solid colour (D-99):
    /// the box blurred with σ = blur / 2, seen only outside the box (or,
    /// inset, only inside it). A list draws each shadow as its own item,
    /// the last first. A non-finite value, an inverted box, or a negative
    /// radius or blur is `EncodeError::InvalidShadow`; a zero-size box is
    /// allowed.
    pub fn box_shadow(
        &mut self,
        shadow:    &BoxShadow,
        transform: Affine,
        color:     PaintColor,
    ) -> Result<(), EncodeError>;

    // ---- Layers ----

    /// Until the matching `pop_layer`, draws form one group, composited
    /// with `blend` (the sixteen CSS and PDF modes, D-103) at `alpha`. A
    /// blend sees everything painted beneath it, through the layers around
    /// it.
    pub fn push_layer(
        &mut self,
        blend:     BlendMode,
        alpha:     f32,
        transform: Affine,
        clip:      Option<&Path>,
    ) -> Result<(), EncodeError>;

    /// The same with every option: an isolated or a knockout group (D-104).
    pub fn push_layer_with(
        &mut self,
        options:   &LayerOptions,
        transform: Affine,
        clip:      Option<&Path>,
    ) -> Result<(), EncodeError>;

    pub fn pop_layer(&mut self) -> Result<(), EncodeError>;

    /// Opens a soft mask for the layer directly around it, as the last thing
    /// in that layer; closed by `pop_layer` (§6, D-109).
    pub fn push_mask(&mut self, kind: MaskKind) -> Result<(), EncodeError>;
    /// A layer that casts drop shadows: its finished alpha, moved, blurred and
    /// coloured, beneath it (§6, D-110).
    pub fn push_layer_with_shadows(
        &mut self,
        options: &LayerOptions,
        shadows: &[DropShadow],
        transform: Affine,
        clip: Option<&Path>,
    ) -> Result<(), EncodeError>;

    // ---- Tiling patterns (D-105) ----

    /// Until the matching `pop_pattern`, draws are the pattern's content,
    /// drawn only where a `Paint::Pattern` uses it. Nests with layers.
    pub fn push_pattern(&mut self, tiling: &Tiling) -> Result<(), EncodeError>;

    pub fn pop_pattern(&mut self) -> Result<PatternRef, EncodeError>;

    // ---- Content tags (D-65) ----

    /// Mark the draws until the matching `pop_tag` with a role and/or ID.
    /// Tags nest strictly with layers and with each other. Never drawn.
    pub fn push_tag(&mut self, tag: &ContentTag<'_>) -> Result<(), EncodeError>;

    pub fn pop_tag(&mut self) -> Result<(), EncodeError>;

    // ---- Structural sharing (Doc 03) ----

    /// Begin a reusable subtree with a caller-supplied stable identity.
    pub fn push_node(&mut self, id: NodeId) -> NodeScope;

    /// Reuse a previously encoded subtree without re-encoding it.
    pub fn reuse_node(&mut self, id: NodeId, transform: Affine) -> bool;
}
```

### Errors

```rust
pub enum EncodeError {
    NonFiniteCoordinate,
    UnbalancedLayer,
    LayerDepthExceeded { max: u32 },
    PathTooLarge { limit: usize },
    InvalidGlyphRun,
    /// Cluster count is neither 0 nor the glyph count, or an offset is past
    /// the text or not on a `char` boundary.
    InvalidSourceText,
    /// `pop_tag` with no open tag, or a tag and a layer crossing.
    UnbalancedTag,
    /// A tag with neither a non-empty role nor a non-empty ID.
    /// (`alt` and `lang` qualify a tag; alone they are not one.)
    EmptyTag,
    /// Tag nesting exceeded `MAX_TAG_DEPTH` (256), the bound that lets the
    /// builder track open tags without allocating (I-9, D-80).
    TagDepthExceeded { max: u32 },
    /// Tint outside 0..=1, or a CMYK component outside 0..=1.
    InvalidColor,
    /// A text stroke without a mode that strokes, or the reverse (D-106).
    InvalidTextStroke,
    /// `push_text_clip` with no clipping text to clip to (D-106).
    NoTextClip,
    /// `push_mask` without a layer directly around it (D-109).
    NoMaskedLayer,
    /// Something drawn or opened in a layer after its mask.
    AfterMask,
    /// A content tag in a mask.
    InMask,
}
```

Validation happens at encode time. A `Scene` that encoded without error is guaranteed rasterizable — no mid-render failure, no partial output, no panic. This matters because consumers encode on a worker thread where a panic is expensive.

### Draw options

```rust
/// Per-draw attributes beyond geometry and paint. Arguments, not builder
/// state (I-3). `#[non_exhaustive]`, built with `DrawOptions::default()`.
pub struct DrawOptions {
    /// Carried to vector writers, ignored when rasterizing (D-76, Q-11).
    pub overprint: Option<OverprintMode>,
}

pub enum OverprintMode {
    /// PDF `OPM 0`: every colorant of the paint knocks out what is beneath.
    Standard,
    /// PDF `OPM 1`: a zero CMYK component leaves what is beneath it.
    Nonzero,
}
```

### Content tags

```rust
pub struct ContentTag<'t> {
    /// Structure role, e.g. "P", "H1", "Figure", "Artifact". Tagged PDF uses
    /// it as the structure type; SVG may map it to `role`. Not interpreted here.
    pub role: Option<&'t str>,
    /// Stable identifier, e.g. an SVG element `id`.
    pub id:   Option<&'t str>,
    /// Alternate text, e.g. PDF `/Alt` on a figure, SVG `<title>` (D-68).
    pub alt:  Option<&'t str>,
    /// BCP 47 language tag, e.g. "ta-IN", where it differs from the document's.
    pub lang: Option<&'t str>,
}
```

`push_tag` records every field as given: a present-but-empty `alt` is carried (tagged PDF uses it to mark a figure decorative), and `finish()` reports a tag left open as `UnbalancedTag` (or `UnbalancedLayer` if a layer was open too).

Stage 2 lists tag openings and closings apart from the draws — `ResolvedScene::tags()`, each with the draw index it comes before — so a rasterizer never iterates one (D-66, D-80). A culled draw drops; the tags around it stay. A hand-built scene whose tags cross layers or never close is repaired there, as unclosed layers are.

Tags and layers nest strictly: a tag pushed inside a layer is popped before the layer. That maps onto PDF marked content (which cannot cross a transparency group) and onto SVG `<g>` alike. Dropping a builder closes open tags as it closes layers (D-25). Tags are never drawn and never cost raster work (D-66).

### Stroke style

```rust
pub struct StrokeStyle {
    pub width:       f32,
    pub join:        Join,      // Miter { limit } | Round | Bevel
    pub start_cap:   Cap,       // Butt | Round | Square
    pub end_cap:     Cap,
    pub dash:        Option<Dash>,
}

pub struct Dash { pub pattern: SmallVec<[f32; 4]>, pub offset: f32 }
```

Dashing is applied during stage 3 as a path transform before offset expansion, per Doc 01 §4.

---

## 6. Text interface

**2D-Engine accepts positioned glyphs. It does not accept strings.**

```rust
### Type ownership

| Type | Crate | Why |
|---|---|---|
| `Font` / `FontRef` | **core** | Outlines are needed to rasterize |
| `Glyph` | **core** | The draw primitive |
| `GlyphRun` | **core** | Batch sharing font, size, transform, paint |
| `GlyphOptions` | **core** | Affects outline extraction, not shaping |
| `SourceText` | **core** | Carried to vector writers; never read by the raster path (D-63) |
| `TextStyle` | `otf-fonts` | Shaping policy: family, features, language |
| `TextLayout` | **consumer** | Line breaking interleaves with box layout |

A scene records which face each `FontRef` stands for (D-97): the font file's `otf_fonts_core::Font::fingerprint` and the face's index in the file, added once per handle with `SceneBuilder::add_font`. The CPU renderer and the SVG writer compare every font they are lent with that record, whether it comes from a list or a `Collection`, and refuse a mismatch with `FontMismatch`. So fonts lent in another order, or another collection, fail instead of drawing the wrong glyphs. The fingerprint is computed once per font file and kept with its bytes, so the check costs a comparison per run. It catches mistakes; it is not a security or integrity measure, since the fingerprint (64-bit FNV-1a) is not cryptographic.

`Font` is the arguable one, since both core and the shaper need it. The split: core owns a minimal handle plus outline access, backed by `otf-fonts-core`; `otf-fonts` adds shaping tables and metrics on the same font. Both reference the same underlying font data — core does not duplicate parsing.

```rust
// core: the scene names a font by handle; the caller lends the fonts per render (D-91)
pub struct FontRef { /* handle into a caller-registered font */ }

// core: which face a handle stands for, recorded with the scene (D-97)
pub struct FontIdentity { pub fingerprint: u64, pub index: u32 }
impl Scene { pub fn font_identity(&self, font: FontRef) -> Option<FontIdentity>; }

pub trait FontRegistry {                     // otf-2d-engine-raster
    // Borrowed from a list of fonts; a clone (shared bytes) from a
    // `Collection`, where `FontRef::new(i)` is `FaceId(i)` (Doc 05 §6).
    fn font(&self, font: FontRef) -> Option<Cow<'_, otf_fonts_core::Font>>;
}

impl GlyphOutlines {                         // one font at one variation location
    pub fn new(font: &Font, variations: &[f32]) -> Result<Self, GlyphError>;
    pub fn units_per_em(&self) -> u16;
    pub fn outline(&self, glyph: u32, transform: Affine,
                   path: &mut PathBuilder) -> Result<bool, GlyphError>;
}
```

`TextLayout` is not ours because line breaking needs box constraints — available width, floats, exclusion zones, hyphenation policy. Those belong to a layout engine. Shipping `TextLayout` would require knowing the consumer's box model.

```rust
pub struct Glyph {
    pub id: u32,     // Glyph index within the font — NOT a codepoint
    pub x:  f32,     // Position in run-local space
    pub y:  f32,
}

pub struct GlyphOptions {
    pub hinting:        Hinting,        // v1: Hinting::None only
    pub synthetic_bold: f32,
    pub synthetic_skew: f32,            // Fake italic
    // What a front-end asks for (D-94): GlyphOptions::SYNTHETIC_BOLD = 0.02 em,
    // GlyphOptions::SYNTHETIC_SKEW = 0.2
    pub variations:     VariationsRef,  // Variable font axes (below)
}
```

`variations` (D-90): one `f32` per axis, in the order the font's `fvar` table lists its axes, in user-space units (`wght` 700, `wdth` 87.5), not normalised and not tagged. Axes past the end take their defaults, so `VariationsRef::NONE` is the default instance. The scene knows no fonts and cannot check the count; a consumer that resolves the font (the PDF writer, the CPU text renderer, text boxes in `otf-2d-engine-draw`) refuses a run with more values than the font has axes. This is what `otf-fonts` takes as `Variations`.

### Text render modes (D-106)

A run is drawn in one of PDF's eight modes, `Tr` 0 to 7:

| `TextRenderMode` | `Tr` | Fills | Strokes | Clips |
|---|---|---|---|---|
| `Fill` (default) | 0 | yes | | |
| `Stroke` | 1 | | yes | |
| `FillStroke` | 2 | yes | yes, over the fill | |
| `Invisible` | 3 | | | |
| `FillClip` | 4 | yes | | yes |
| `StrokeClip` | 5 | | yes | yes |
| `FillStrokeClip` | 6 | yes | yes, over the fill | yes |
| `Clip` | 7 | | | yes |

- A stroke follows the glyph's own outline: synthetic bold widens the fill and not the stroke.
- An invisible run draws nothing, adds nothing to a layer's bounds, and needs no font lent to the CPU renderer. It stays in `items()`, with its source text, for a searchable layer over a scan.
- Clipping runs collect until `push_text_clip`, which clips to the union of their filled shapes, whichever clipping mode they use. That is what `ET` does in PDF, except that the clip ends at `pop_layer` rather than at `Q`.

### Soft masks

A layer may end with a mask (D-109): a group that is not shown, but says how much of the layer shows at each pixel. It is PDF's `SMask` and SVG's `<mask>`.

```rust
sb.push_layer(blend, alpha, transform, clip)?;
// ... the content ...
sb.push_mask(MaskKind::Luminosity)?; // or MaskKind::Alpha
// ... the mask's content ...
sb.pop_layer()?; // the mask
sb.pop_layer()?; // the layer
```

- `Alpha` takes the mask's alpha. `Luminosity` takes its Rec. 709 luminance over black, in the scene's blend space. Where the mask draws nothing, nothing of the layer shows.
- The mask starts transparent and sees neither the layer nor the target. The layer it masks is not isolated by it: a blend mode inside still sees everything beneath, the target's own pixels included with `Backdrop::Target` (D-107).
- The mask multiplies the layer's content after the content is drawn and before the layer's own opacity and blend mode apply. In a knockout group it is opacity, not shape.
- A mask holds anything a layer may but content tags. To clip or fade it, or to mask it in turn, open a layer inside it.
- PDF's backdrop colour (`BC`) and transfer function (`TR`) are the producer's to draw: a rectangle beneath the mask's content is the first.

### Drop shadows

A layer may cast shadows (D-110): copies of its alpha, moved, blurred and filled with a colour, beneath it. It is CSS `filter: drop-shadow()`, and with a list, `text-shadow`.

```rust
let shadow = DropShadow {
    offset: Vec2::new(4.0, 4.0),
    sigma: 3.0, // the Gaussian's deviation: half a CSS text-shadow's blur
    ..DropShadow::new(Color::BLACK)
};
sb.push_layer_with_shadows(&LayerOptions::default(), &[shadow], transform, None)?;
// ... anything: paths, text, images, layers ...
sb.pop_layer()?;
```

- The shadow is cast by what the layer shows, after its own clip and mask. It leaves the layer's clip, and stops at the clips around it.
- The first of a list is on top. They do not cast shadows of each other; nested layers do, as chained CSS filters do.
- The layer's opacity and blend mode apply to content and shadows as one. The layer is isolated.
- Offset and deviation are in the layer's space. The blur keeps to the device's axes, so under a rotation with unequal scales it is an approximation.
- What lies off the surface still casts onto it. A layer whose content would then take more than 64 MiB, or nine times the surface, is `RenderError::LayerTooLarge`, and nothing is drawn.
- A box's shadow is `draw_shadow` (D-99): it is exact and needs no buffer.

### Source text

A glyph run may carry the text it was shaped from, so a PDF made from the scene has searchable, copyable text (D-63).

```rust
pub struct SourceText<'t> {
    pub text: &'t str,
    /// Byte offset into `text` of each glyph's cluster, one per glyph, as
    /// the shaper emits it (`otf-fonts` does). Empty = the whole run maps to
    /// the whole text (PDF `ActualText`).
    pub clusters: &'t [u32],
}
```

This does not loosen §6's boundary. The engine never shapes, measures or reads the text; it stores it and hands it back through the vector interface. A run with and without source text rasterizes byte-identically.

### Letter spacing

A run also records the letter spacing in its positions (D-121): `TextRun::letter_spacing`, read back with `GlyphRunView::letter_spacing`.

- It is what was added after each cluster beyond its advance and kerning, in the run's space, as CSS `letter-spacing`. Less than zero tightens.
- The positions already hold it. It moves nothing, and a run rasterizes the same whatever it says.
- `Some(0.0)` says there is none. `None`, the default, says the producer did not tell, and a reader that needs to know has to work it out.
- Space added by justification or word spacing is not letter spacing, and is not in it.

### Why this boundary

Three reasons, in order of importance:

1. **A browser-like consumer must shape before it can lay out.** Line breaking requires measuring runs. If shaping lives inside the renderer, the consumer either shapes twice or the renderer must expose measurement APIs that leak shaping internals anyway — at which point the boundary was fictional.

2. **Shaping is policy, not mechanism.** Font matching rules, `font-feature-settings`, `letter-spacing`, language-specific behaviour — these are consumer decisions. Baking them into a renderer means every consumer inherits ours.

3. **Dependency weight.** A consumer drawing charts should not compile a Unicode shaping stack, a bidi implementation, and system font enumeration.

### Shaping: `otf-fonts`

Consumers that don't want to build a text stack use `otf-fonts`, a sibling
project (D-59). It used to be planned here as `otf-2d-engine-text`; it moved out
because PDF creation, PDF text extraction and `otf-pixels` need fonts without needing a
renderer.

Responsibilities: script/bidi itemization, font fallback chains, shaping
(HarfRust), cluster mapping for cursor positioning, measurement before committing
to line boxes. Its shaped runs map one-to-one onto `SceneBuilder::draw_glyphs`
(glyph id, x, y).

`otf-fonts` also offers plain paragraph layout (width-based wrapping, alignment,
ellipsis). That does not contradict reason 1 above: it is for consumers with no
box model of their own, such as `otf-2d-engine-draw`'s text box. A browser or UI
toolkit still breaks lines itself.

---

## 7. Rendering

```rust
pub struct Renderer<B: RasterBackend> { /* ... */ }

impl<B: RasterBackend> Renderer<B> {
    pub fn render(
        &mut self,
        scene:  &Scene,
        target: &mut B::Target,
        params: &RenderParams,
    ) -> Result<RenderStats, RenderError>;
}

pub struct RenderParams {
    /// The surface. The target is all of it, or a window onto it: a
    /// target with an origin (`TargetMut::with_origin`) shows the device
    /// pixels from there, byte for byte as a whole render would (D-98).
    pub width:      u32,
    pub height:     u32,
    /// What the target is cleared to. Unused with `Backdrop::Target`.
    pub base_color: Color,
    /// `BaseColor` (default) clears the target first. `Target` draws onto
    /// the pixels it holds, as a Canvas does: blend modes and knockout
    /// groups see them, isolated groups do not. They are read in the
    /// target's own convention, so a render can be drawn onto (D-107).
    pub backdrop:   Backdrop,
    /// None = whole surface. Some = incremental redraw (Doc 03).
    pub damage:     Option<&[Rect]>,
    /// Caller-supplied. None = single-threaded.
    pub threads:    Option<&ThreadPool>,
    pub pipeline:   Pipeline,   // Auto | U8 | F32 — Auto picks F32 for a float target or wide-gamut colours (D-87)
    /// Doc 01 P5: disables all caching for reference output.
    pub bypass_caches: bool,
    /// The pixels behind the scene's `ImageRef`s (D-84, D-85). Every image
    /// the scene uses is checked before anything is drawn; a missing or
    /// malformed one is `RenderError::MissingImage` / `InvalidImage`.
    pub images:     Option<&dyn ImageSource>,
}

/// Lent by the caller for one render. A slice, array or `Vec` of views is
/// a registry indexed by `ImageRef`.
pub trait ImageSource {
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>>;
}

/// Decoded pixels in the target's convention (`PixelFormat`): 8-bit,
/// premultiplied, gamma-encoded sRGB, alpha last. A rendered pixmap can be
/// drawn back unchanged (`Pixmap::as_image`).
pub struct ImageView<'a> {
    pub pixels: &'a [u8],
    pub width:  u32,
    pub height: u32,
    pub stride: usize,
    pub format: PixelFormat,
}

pub struct RenderStats {
    pub tiles_rasterized:  u32,
    pub tiles_from_cache:  u32,
    pub segments_flattened: u32,
    pub peak_memory:       usize,
    pub stage_timings:     [Duration; 7],
    /// Clip masks rasterized; rectangular clips never build one (T3.5).
    pub clip_masks:        u32,
    /// Draws composited through a clip mask.
    pub draws_masked:      u32,
    /// Layers drawn into a buffer and composited down — those with group
    /// opacity; a layer at full opacity needs none (D-86).
    pub layers_composited: u32,
}
```

`RenderStats` is not optional telemetry — it is how the caching work in Doc 03 is validated and how performance regressions are caught. It ships in release builds.

### Backend traits

Two tiers, attaching at the two seams in Doc 01 §6.

```rust
/// Attaches after stage 2 for now (D-81): the CPU backend bins per draw,
/// so there is no frame-wide `TileBins` to hand over. It moves to stage 4
/// when frame-level binning lands. Lives in `otf-2d-engine-raster`, with
/// `Renderer`, `RenderParams`, `RenderStats`, `RenderError` and `Pipeline`.
pub trait RasterBackend {
    type Target<'t>;
    type Error;

    fn rasterize(
        &mut self,
        resolved: &ResolvedScene<'_>,
        target:   &mut Self::Target<'_>,
        params:   &RenderParams<'_>,
    ) -> Result<RenderStats, Self::Error>;

    /// What this build draws: pipelines, path clips, strokes, gradients,
    /// layers, glyphs, images, threads, SIMD. `#[non_exhaustive]`.
    fn capabilities(&self) -> Capabilities;

    /// Bytes held across frames; `Renderer` adds stage 2's.
    fn memory_usage(&self) -> usize;
}

// `Renderer<B>` owns stage 2 (a boxed `Resolver`, D-80) and `B`;
// `render` resolves over `params`' surface, damage and transform, then
// calls `rasterize`. In `otf-2d-engine-cpu`:
pub type CpuRenderer = Renderer<CpuBackend>;

/// Attaches after stage 2. Implemented by outside projects (`otf-pdf`) and
/// the front-end leaf `otf-2d-engine-svg`, never the core (D-61, D-96).
/// Curves stay curves.
pub trait VectorBackend {
    type Sink;
    type Error: From<UnitRequired>;

    fn emit(
        &mut self,
        resolved: &ResolvedScene,
        sink:     &mut Self::Sink,
        params:   &VectorParams,
    ) -> Result<(), Self::Error>;
}

pub struct VectorParams {
    /// Page or canvas extent, in the scene's unit.
    pub extent: Size,
}

/// The scene's unit is `Logical`; a vector writer cannot know its physical size.
pub struct UnitRequired;
```

Neither trait abstracts over construction. A GPU backend needs a `wgpu::Device`; a PDF writer needs a document and its metadata. Forcing a common constructor produces an abstraction that leaks immediately.

### Vector read interface

The public, stable way for outside projects to read a scene (D-61). It lives in `otf-2d-engine-scene`, beside stage 2 (D-26), and returns **views**, never the arena's buffers — so the encoding format stays internal (§8).

```rust
impl<'a> ResolvedScene<'a> {
    pub fn unit(&self) -> SceneUnit;
    /// Linear light or sRGB (D-100): a writer whose format composites in
    /// sRGB maps an sRGB scene exactly.
    pub fn blend_space(&self) -> BlendSpace;
    /// Errors with `UnitRequired` for `Logical`.
    pub fn physical_unit(&self) -> Result<SceneUnit, UnitRequired>;
    /// Draw items in paint order: draws, layer boundaries, content tags.
    /// Allocates nothing.
    pub fn items(&self) -> Items<'a>;            // Iterator<Item = DrawItem<'a>>
    /// Stops as given, CMYK and spots included.
    pub fn stops(&self, stops: StopsRef) -> Stops<'a>;   // Iterator<Item = ColorStop>
    pub fn spot_name(&self, spot: SpotRef) -> Option<&'a str>;
    /// What an image paint's `TransformRef` names.
    pub fn transform(&self, transform: TransformRef) -> Affine;
    /// What a `GlyphOptions::variations` names.
    pub fn variations(&self, variations: VariationsRef) -> &'a [f32];
}

#[non_exhaustive]
pub enum DrawItem<'a> {
    Fill   { rule: FillRule, path: PathView<'a>, transform: Affine, paint: Paint, clip: ClipView<'a>, overprint: Option<OverprintMode> },
    /// The stroke as a style — dashes included — not its expanded outline.
    Stroke { style: StrokeView<'a>, path: PathView<'a>, transform: Affine, paint: Paint, clip: ClipView<'a>, overprint: Option<OverprintMode> },
    Glyphs { run: GlyphRunView<'a>, transform: Affine, paint: Paint, clip: ClipView<'a>, overprint: Option<OverprintMode> },
    Image  { image: ImageRef, transform: Affine, sampling: Sampling, alpha: f32, clip: ClipView<'a> },
    /// `BoxShadow::shadow_shape` and `box_shape` give the shapes CSS defines (D-99).
    Shadow { shadow: BoxShadow, transform: Affine, paint: Paint, clip: ClipView<'a> },
    BeginLayer { layer: LayerIndex, blend: BlendMode, alpha: f32, mixes: bool, isolated: bool, knockout: bool, masked: bool, mask: Option<MaskKind>, shadows: LayerShadows<'a>, clip: ClipView<'a>, bounds: Rect },
    EndLayer   { layer: LayerIndex },
    BeginTag   { role: Option<&'a str>, id: Option<&'a str>, alt: Option<&'a str>, lang: Option<&'a str> },
    EndTag,
}
```

- `PathView` yields `PathEl`s with cubics and quads intact (`elements()`), its recognised `shape()` and `bounds()`, and `to_path()`, which rebuilds the shape exactly.
- `ClipView` yields the clips in effect as `ClipElement`s, outermost first: `Rect(Rect)` for a rectangular clip under scale and translation (device space), `Text(TextClip)` for a clip to text, whose `runs()` gives each `GlyphRunView` and its transform (D-106), otherwise `Path { path, transform }`. `own()` is the clip the innermost layer adds itself — what a writer pairs with a `BeginLayer`.
- `BeginLayer::mixes` says a layer inside this one blends past its own edge, with no isolated layer between (D-103). A format whose groups are always isolated cannot express such a layer unless it is `isolated` itself.
- `StrokeView` gives width, join, caps, and the dash pattern and offset as given.
- `GlyphRunView` gives font, size, glyphs, options, `text() -> Option<SourceText>`, `mode()`, and `stroke()`, its style and paint when the mode strokes (D-106).
- Paints carry `PaintColor`, so CMYK and spot colours arrive as given (D-64).
- Adding a `DrawItem` variant is a minor change (`#[non_exhaustive]`); changing one is major.
- Items come from a resolved scene, so a culled draw is not among them: resolve with `ResolveParams::without_culling()` over the page.
- The module (`vector.rs`) denies missing docs and names no arena record type outside private fields — a CI gate holds both.

### Region rasterization

For what a format cannot express — blur, filters, blend modes the target lacks — the writer rasterizes that part of the scene and embeds the image (D-62). Which constructs fall back is the writer's decision; the engine only renders.

```rust
impl<B: RasterBackend> Renderer<B> {
    pub fn render_region(
        &mut self,
        scene:  &Scene,
        part:   ScenePart,
        params: &RegionParams,
        target: &mut B::Target,
    ) -> Result<RenderStats, RenderError>;
}

pub enum ScenePart {
    /// One layer and its content, with its blend and alpha, over transparent.
    Layer(LayerIndex),
    /// A range of `DrawItem`s, e.g. `0..end` to flatten a layer together with
    /// the backdrop its blend mode reads. The range must nest (no half layers).
    Items(core::ops::Range<u32>),
}

pub struct RegionParams<'p> {
    /// The rectangle to render, in scene units and page space.
    pub region: Rect,
    /// Target pixels per scene unit. `SceneUnit::pixels_per_unit(dpi)`
    /// derives it for physical units; `Logical` scenes give it directly.
    pub pixels_per_unit: f64,
    pub pipeline: Pipeline,
    pub threads:  Option<&'p ThreadPool>,
}
```

The image covers exactly `region`, so the writer places it with one transform. Output is premultiplied and transparent where nothing was drawn.

A box shadow needs no region: `otf_2d_engine_raster::shadow_mask(&shadow, scale, max_pixels)` renders the one shadow's density, before the box clips it, as an 8-bit mask over its extent at `scale` pixels per unit (D-99). A writer embeds it as an image's soft mask, in the shadow's colour, under its own clip (outside the box, or inside it for an inset shadow), so the box's edge stays a vector path: what Chrome does when it prints a shadow. The mask is the function the renderer evaluates, so the two agree.

### CPU target

```rust
pub struct Pixmap {
    data:   Vec<u8>,        // or Vec<f32> for the f32 pipeline
    width:  u32,
    height: u32,
    format: PixelFormat,    // Rgba8Premul | Bgra8Premul | Rgba32FPremul
}

impl Pixmap {
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Self;
    /// Borrow caller memory — no copy. Required for surface integration.
    pub fn from_borrowed(data: &mut [u8], width: u32, height: u32,
                         format: PixelFormat) -> Result<PixmapMut<'_>, Error>;
}
```

`from_borrowed` is how consumers render directly into a window surface, a shared memory buffer, or a texture staging area. 2D-Engine never allocates the final target unless asked.

---

## 8. Stability policy

| Crate | v1 commitment |
|---|---|
| `otf-2d-engine-geom`, `otf-2d-engine-color` | Stable at 1.0. Breaking changes are major-version events |
| `otf-2d-engine-scene` | Stable at 1.0 for the builder API **and the vector read interface** (§7), which is how `otf-pdf` and `otf-svg` read scenes; the encoding format is internal and may change freely |
| `otf-2d-engine-raster`, `otf-2d-engine-cpu` | Semver, but internals explicitly unstable |
| `otf-2d-engine-cache` | Unstable through v1 |
| `otf-2d-engine-draw`, `otf-2d-engine-canvas` | Independent versioning |

**The encoding format is not public API.** Consumers build scenes through `SceneBuilder` and never touch buffers directly. This preserves freedom to change layout for SIMD or caching without a major version.

**MSRV policy:** the org-wide `rust-version` (1.98.1, D-79), raised together with the other projects. MSRV bumps are minor, not major.

**Publishing:** `-geom`, `-color` and `-scene` are on crates.io at 0.x (D-78) so `otf-pdf` can depend on them, and `-raster`, `-cache`, `-cpu` and `-draw` join them at 0.x (D-78, amended) because Typeset and PDF need them; 0.x carries no stability promise, and the table above binds from 1.0. `otf-2d-engine-testing` and the `otf-2d-engine` facade stay unpublished.

---

## 9. Worked example

```rust
use otf_2d_engine::*;

// Long-lived, reused across frames.
let mut scene = Scene::new();
let mut renderer = Renderer::new(CpuBackend::new());
let mut pixmap = Pixmap::new(1920, 1080, PixelFormat::Rgba8Premul);

// ---- Per frame ----
scene.reset();
let mut sb = SceneBuilder::new(&mut scene);

// A card with a rounded rect and a label.
let card = PathBuilder::new()
    .rounded_rect(Rect::new(40.0, 40.0, 360.0, 200.0), RectRadii::uniform(12.0))
    .build();

sb.fill(
    FillRule::NonZero,
    Affine::IDENTITY,
    &Paint::Solid(Color::from_srgb8(0x1e, 0x1e, 0x24, 0xff)),
    &card,
)?;

// Glyphs come pre-shaped from the consumer's text stack.
sb.draw_glyphs(
    font_ref,
    16.0,
    Affine::translate(Vec2 { x: 64.0, y: 96.0 }),
    &Paint::Solid(Color::from_srgb8(0xf0, 0xf0, 0xf4, 0xff)),
    &shaped_glyphs,
    GlyphOptions::default(),
)?;

let stats = renderer.render(&scene, &mut pixmap, &RenderParams {
    width: 1920,
    height: 1080,
    base_color: Color::from_srgb8(0x10, 0x10, 0x14, 0xff),
    damage: Some(&dirty_rects),
    threads: Some(&pool),
    pipeline: Pipeline::Auto,
    bypass_caches: false,
})?;
```

Note the properties this example demonstrates: no mutable graphics state, every call fully specified, scene reusable and `Send`, target memory caller-owned, damage explicit, threading caller-controlled.
