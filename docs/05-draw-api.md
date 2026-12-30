# 2D-Engine — Drawing API (`otf-2d-engine-draw`)

**Status:** Draft for review · 2026-12-08 · DA.1 and DA.2 built
**Depends on:** Doc 01 §1.1 (front-end crates), Doc 02 (SceneBuilder), TF.1 in Doc 04

---

## 1. What it is

A small, **stateless** drawing API: a drawing is plain data — a size, an optional
background and a list of steps — and one call turns it into a `Scene`.

```
 Drawing (data) ──build()──▶ Scene ──▶ CPU renderer / vector writers
                    │
              otf-fonts (text boxes)
```

It covers drawing people write themselves: social cards, certificates, badges,
watermarks, labels, annotations, QR codes and placeholders. Running existing
Canvas libraries is `otf-2d-engine-canvas`'s job (TF.2), not this crate's.

### Consumers

| Consumer | Uses it for |
|---|---|
| Pixels (`draw` feature) | Drawing over images, tile by tile; `Image::create` for blank images |
| ES-Runtime (`runtime:images`) | `Image.open(…).draw([...])`, `Image.create(…)` |
| PDF (`otf-pdf-write`) | Any drawing as a vector PDF page, through `PdfWriter::add_scene` on a scene in points or millimetres |
| `otf-2d-engine-canvas` (TF.2) | Shared helpers: CSS colours, CSS font shorthand, path data, text measuring |

---

## 2. Principles

**D1 — Steps are data.** A `Drawing` is `Clone + PartialEq + Send + Sync`, holds
no handles to live objects except `ImageRef`/font collection references resolved
at build time, and can be stored, compared, hashed and generated from templates.

**D2 — No state.** Every step carries all of its own style. There is no current
colour, transform or path. Groups are the only nesting, and they are explicit.

**D3 — Total validation.** `build()` checks every step before encoding. A drawing
that builds never fails later (I-8). Errors name the step and field.

**D4 — Hostile input is normal.** Drawings often come from JSON over the network.
Limits on steps, nesting depth, text length and path commands are enforced and
configurable.

**D5 — No I/O, no formats.** No files, no image decoding, no font files read by
this crate. Images arrive as `ImageRef`s from the caller's registry; fonts as an
`otf-fonts` collection the caller built.

**D6 — Public API only.** Built on `SceneBuilder` like any consumer. The core
does not know this crate exists (D-58).

**D7 — No new dependencies.** `otf-2d-engine-scene`, `-geom`, `-color` and
`otf-fonts`. No `serde`: consumers map their own input (JS objects, JSON) onto
the Rust types.

---

## 3. Data model

```rust
pub struct Drawing {
    pub width: f32,
    pub height: f32,
    pub background: Option<Fill>,
    pub steps: Vec<Step>,
}

pub enum Step {
    Rect    { x: f32, y: f32, width: f32, height: f32, radius: Radius, style: Style },
    Ellipse { cx: f32, cy: f32, rx: f32, ry: f32, style: Style },
    Line    { points: Vec<Point>, style: Style },          // a polyline; stroke only
    Path    { data: PathData, style: Style },              // SVG path syntax or a geom Path
    Image   { image: ImageRef, x: f32, y: f32, width: f32, height: f32,
              fit: Fit, radius: Radius, opacity: f32, sampling: Sampling,
              tag: Option<Tag> },                      // alt text matters most here
    Text    (TextBox),
    Group   { steps: Vec<Step>, transform: Transform, opacity: f32,
              blend: BlendMode, isolated: bool, knockout: bool,
              shadows: Vec<DropShadow>, clip: Option<ClipShape>,
              tag: Option<Tag> },
}

pub struct Tag {                       // content tag (D-65): PDF/UA, SVG ids
    pub role: Option<String>,          // "Figure", "H1", "Artifact"; role or id required
    pub id: Option<String>,
    pub alt: Option<String>,
    pub lang: Option<String>,
}

pub struct Style {
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub opacity: f32,                  // 1.0 = opaque
    pub blend: BlendMode,              // default source-over
    pub transform: Transform,          // rotate / scale / translate about an origin
    pub shadows: Vec<Shadow>,          // CSS box-shadow; Rect and Text only (D-102)
    pub overprint: Option<OverprintMode>, // print only (D-76); rendering ignores it
}

pub struct Shadow {                    // one shadow of a box-shadow list, CSS's meanings
    pub offset_x: f32, pub offset_y: f32,
    pub blur: f32, pub spread: f32,
    pub color: Ink, pub inset: bool,
}

pub struct DropShadow {                // CSS drop-shadow(), of a group's own shape (D-111)
    pub offset_x: f32, pub offset_y: f32,
    pub blur: f32,                     // twice the deviation, as Shadow's and text-shadow's
    pub color: Ink,
}

pub enum Fill {
    Color(Ink),
    Linear { from: Point, to: Point, stops: Vec<Stop>, extend: Extend },
    Radial { center: Point, radius: f32, stops: Vec<Stop>, extend: Extend },
    Conic { center: Point, start_angle: f32, turns: (f32, f32),  // D-118
            stops: Vec<Stop>, extend: Extend },
    /// A tile of steps, repeated (D-105); `color` for an uncoloured one.
    Pattern { pattern: Arc<Pattern>, transform: Affine, color: Option<Ink> },
}

pub enum Ink {                         // also the colour of a gradient Stop
    Rgb(Color),
    Cmyk(Cmyk),                        // DeviceCMYK in a PDF
    Spot { name: String, tint: f32, alternate: ProcessColor },  // a Separation
}

pub struct Stroke { pub fill: Fill, pub width: f32, pub join: Join,
                    pub cap: Cap, pub dash: Option<Dash> }

pub enum Radius { None, All(f32), Each { tl: f32, tr: f32, br: f32, bl: f32 } }
pub enum Fit { Fill, Contain, Cover, None }            // as CSS object-fit

pub struct TextBox {
    pub text: String,                  // in the box's own style
    pub spans: Vec<TextSpan>,          // more text after it, each in its own (D-112)
    pub language: Option<String>,      // BCP 47, for spans that give none
    pub x: f32, pub y: f32,
    pub width: Option<f32>,            // None: one line per paragraph, no wrapping
    pub height: Option<f32>,           // with valign
    pub font: FontSpec,                // families (fallback list), size, weight, style, stretch
    pub align: Align,                  // otf-fonts-layout's: Start | End | Left | Right | Center | Justify
    pub valign: VAlign,                // Top | Middle | Bottom
    pub line_height: Option<f32>,      // a multiple of the size; None = normal
    pub max_lines: Option<u32>,
    pub ellipsis: bool,
    pub white_space: WhiteSpace,       // CSS white-space, word-break, overflow-wrap (D-113);
    pub word_break: WordBreak,         //   otf-fonts-layout's
    pub overflow_wrap: OverflowWrap,
    pub word_spacing: f32,
    pub direction: Direction,          // Auto | Ltr | Rtl
    pub background: Option<Fill>,      // label backgrounds (annotations)
    pub padding: f32,
    pub style: Style,                  // fill, stroke (outlined text), opacity, blend, transform
    pub text_shadows: Vec<DropShadow>, // CSS text-shadow; style.shadows are the box's
    pub mode: Option<TextRenderMode>,  // PDF's Tr 0-7 (D-106); None: what style has
    pub tag: Option<Tag>,
}

pub struct TextSpan {                  // None: the box's
    pub text: String,
    pub font: Option<FontSpec>,
    pub fill: Option<Fill>, pub stroke: Option<Stroke>,
    pub language: Option<String>,
    pub white_space: Option<WhiteSpace>, pub word_break: Option<WordBreak>,
    pub overflow_wrap: Option<OverflowWrap>, pub word_spacing: Option<f32>,
}

pub struct FontSpec {
    pub families: Vec<Family>,         // otf-fonts-core: Named(String) | Generic(Generic)
    pub size: f32,
    pub weight: f32,                   // 1..=1000
    pub style: FontStyle,              // Normal | Italic | Oblique { angle }
    pub stretch: f32,                  // percent of normal, 50..=200
}
```

Units are scene units — pixels by default. A drawing may declare points or
millimetres for print, as scenes already allow (Doc 02 §2).

### Shared helpers (also used by Canvas)

| Helper | Why here |
|---|---|
| `Color::parse_css` | `"#0f172a"`, `rgb()`, `hsl()`, `oklch()`, named colours. Canvas `fillStyle` needs the same |
| `parse_font` | `"bold 16px/1.5 Inter, sans-serif"` → `CssFont { font: FontSpec, line_height }`. Canvas `ctx.font` needs the same |
| `PathData::parse_svg` | `"M0 0 L10 10 Z"`. Canvas `Path2D` takes the same syntax |
| `measure_text` | Width, height and lines of a `TextBox` before drawing. Canvas `measureText` builds on it |

---

## 4. Building a scene

```rust
use otf_2d_engine_draw::{build, Drawing, Limits, Resources};

let resources = Resources::fonts(&collection).with_images(&image_sizes);
build(&drawing, &mut scene, &resources, &Limits::default())?;
// measure_text(&text_box, &resources, &limits) sizes a box before drawing it
```

How steps map onto `SceneBuilder`:

| Step | Scene calls |
|---|---|
| `Rect`, `Ellipse`, `Path` | `fill` and/or `stroke` with a `geom` path |
| `Line` | `stroke` |
| `shadows` on a `Rect` or `Text` | `box_shadow` per shadow, last first: outer ones before the fill or background, inset ones after it and before the stroke or text |
| `opacity < 1` or a blend mode | `push_layer` / `pop_layer` around the step; none at full opacity and source-over (D-86) |
| `Image` | `draw_image`; with `radius` or `fit: Cover`, a clipped layer |
| `Text` | One `otf-fonts-layout` `layout_spans` call with a span per piece of text → one `draw_glyphs` per laid-out run, with `SourceText::with_clusters` — cluster offsets per glyph, not text for the whole run — so a PDF writes `ToUnicode` per glyph and copied text, right-to-left included, comes back exact. A background is a fill under the text; a stroke strokes the glyph outlines; `text_shadows` put the runs in a layer that casts them |
| `tag` on a step | `push_tag` / `pop_tag` around the step, outside its layer |
| `Ink::Cmyk`, `Ink::Spot`, `overprint` | `PaintColor::Process(Cmyk)`, `PaintColor::Spot` with the name interned, `fill_with` / `stroke_with` and `DrawOptions::overprint` |
| `Group` | `push_layer_with_shadows` with its transform, clip, flags and shadows; no layer when it is only a transform |

**Compositing** is Canvas 2D's and CSS's: `build` declares
`BlendSpace::Srgb` on the scene (D-100), so translucent paint, layer
opacity and antialiased edges blend in gamma-encoded sRGB, as a browser
draws them. A scene that already holds content blending in linear light is
refused before anything is added (`EncodeError::BlendSpaceTooLate`); a
fresh scene, or one another drawing built, takes it as it is.

**Errors** carry the path to the bad field, so a JS caller sees
`steps[3].font.size: must be greater than 0`.

**Limits** (all configurable): steps (10,000), nesting depth (32), text per box
(10,000 characters, in at most 1,000 spans, laid out in at most 2²⁴ steps),
path commands per path (100,000), stops per gradient (256),
shadows per box, group or text (64).
Nesting depth is capped at `Limits::MAX_DEPTH` (255) however high it is set:
each group opens at most one layer and one tag, and the step inside may open
one more of each, so a drawing within the cap always fits the scene's
`MAX_LAYER_DEPTH` and `MAX_TAG_DEPTH` (256). The one step that opens two
layers, a faded text box whose text has shadows, is refused inside the
deepest group.

---

## 5. How the consumers use it

### Pixels (`draw` feature)
- The scene is built once. For each tile Pixels pulls, it renders the scene into
  a transparent tile-sized buffer shifted to the tile's position, then blends it
  onto the image tile. Tiles the drawing does not touch pass straight through.
- `Image::create(w, h, background)` is a drawing with only a background.
- Pixels registers decoded images and passes their `ImageRef`s.

### ES-Runtime (`runtime:images`)
- JS objects map one-to-one onto the Rust types (camelCase names).
- The whole step list crosses into Rust in one call.

```js
await Image.open("photo.jpg")
  .draw([
    { rect: { x: 40, y: 40, width: 400, height: 120, radius: 16, fill: "#0f172acc" } },
    { text: "வணக்கம் — Hello", x: 60, y: 60, width: 360, maxLines: 2, ellipsis: true,
      font: "bold 32px Noto Sans Tamil, Inter", fill: "#fff" },
  ])
  .toFile("out.jpg");
```

### PDF (`otf-pdf-write`)
- A drawing built into a scene in points or millimetres becomes a vector PDF
  page through `PdfWriter::add_scene`; nothing here changes for it.
- So every step must stay expressible as scene items — paths, paints, layers,
  glyph runs with `SourceText` — never as pixels.
- Print colours, overprint and tags reach the PDF as given: `DeviceCMYK`,
  `Separation`, overprint, and structure elements for tagged PDF (PDF/UA).

### Releases
The draw crate is published at 0.x (D-78, amended), with no stability
promise before 1.0. PDF must depend on the same `otf-2d-engine-scene` version
as draw, or the scene types will not match. When draw is released, any
breaking scene release (0.2) is announced with it, so PDF moves in the same
round.

---

## 6. Phases

Each phase is part of TF.1 and lands with its golden cases.

| Phase | Work | Needs | Ready |
|---|---|---|---|
| **DA.1** | Data model, validation, limits, errors; `Rect`, `Ellipse`, `Line`, `Path`, `Group`; colour and gradient fills, strokes, opacity, transforms; CSS colour and SVG path parsers | M3 (strokes, gradients, clips, layers — done) | Done |
| **DA.2** | `Image` with `fit` and `radius` | T3.5, T3.6 (done) | Done |
| **DA.3** | Blend modes beyond source-over: all sixteen, on `Style.blend` and `Group.blend` | T6.3, TD.2 (D-103) | Done |
| **DA.4** | `Text` boxes, `measure_text`, CSS font shorthand | M4 + `otf-fonts` F3 | Done |
| **DA.5** | Box shadows on `Rect` and `Text` (D-102) | The scene's shadow item (D-99) | Done |
| **DA.7** | Pattern fills: `Fill::Pattern`, coloured and uncoloured, on every fill and stroke | TD.4 (D-105) | Done |
| **DA.8** | Text render modes: `TextBox.mode`, stroked, invisible and clipping text | TD.6 (D-106) | Done |
| **DA.9** | `Group.isolated`, `Group.knockout` and `Group.shadows` (D-111) | TD.3 (D-104), D-110 | Done |
| **DA.10** | `TextBox.spans`, `TextBox.language`, `TextBox.text_shadows` (D-112) | `otf-fonts` 0.9 (D-108), D-110 | Done |
| **DA.11** | `white_space`, `word_break`, `overflow_wrap`, `word_spacing` on `TextBox` and `TextSpan`; `Limits::text_work` (D-113) | `otf-fonts` 0.11 | Done |
| **DA.6** | Pixels `draw` glue, then ES-Runtime `runtime:images` | A 2D-Engine release with this crate (0.1.0 is on crates.io) | After DA.2 |

DA.1–DA.2 give Pixels and ES-Runtime shapes and images before text is ready.

---

### Settled while building DA.11 (2026-12-29)

- **The text is set as it is given.** `white_space` says whether lines wrap
  and what becomes of the spaces at their end. Nothing collapses spaces or
  turns line feeds into them, as the layout does not: a caller with HTML text
  does that first.
- **The defaults are what boxes did before**: wrap between words, and inside
  a word that is wider than the box (`OverflowWrap::Anywhere`, where CSS
  starts from `normal`). No golden moved.
- **A span's `white_space` is an element's.** Inside the span its own holds.
  Between two spans that may not wrap a line still may, if the box wraps, as
  between two such elements in CSS. No ligature crosses the end of such a
  span.
- **`ellipsis` also cuts a line that may not wrap** and is wider than the box,
  as CSS `text-overflow`, with no `max_lines`. Text that wraps is cut by
  `max_lines` alone, as before.
- **`Limits::text_work`** counts the layout's steps, not time, so a box is
  refused on every machine or on none. `Limits::text` is raised together
  with it.
- **No direction for a span.** `InlineBox::direction` places edges, and spans
  have none. What CSS `<span dir="rtl">` does besides, isolating its text,
  takes the Unicode isolates U+2067 and U+2069 in the text.
- Checked against Chrome on a paragraph with a span that does not wrap, one
  that breaks inside words and one spaced out, and on `pre-wrap` text.

### Settled while building DA.10 (2026-12-23)

- **A span carries its own text**, and follows the box's. The alternative, byte
  ranges over one string, can overlap, leave the text or split a character,
  and a JS caller counts in UTF-16. `TextBox::new("Total ", ..)` with one
  bold span reads as it sets.
- **What a span leaves `None` is the box's**: font, fill, stroke and
  language. The box's font is also the paragraph's: it sets the least height
  of a line, and the ellipsis is drawn in it.
- **Pieces that ask for the same font share one stack** whatever their
  sizes, so kerning and ligatures cross a change of colour, as in a browser.
- **`language`** is checked for the shape of a BCP 47 tag
  (`Problem::NotALanguage`), not for whether it exists. It chooses glyph
  forms and line breaking; the language a reader is told is `Tag::lang`.
- **`mode` is the whole box's.** Without one, each piece paints with the
  fill and stroke it has. A mode needs its paint in every piece, its own or
  the box's.
- **`text_shadows`** are cast by the glyphs of the whole box, as CSS
  `text-shadow` on the block: over the background, under all of the text.
  A text that clips is not widened by its shadows.
- **Ranges** in `TextMetrics` count through the box's text and its spans'.
- An empty span sets nothing, and its fields are still checked.
- Checked against Chrome on a paragraph of mixed sizes, weights and colours
  and one with two shadows. Chrome rounds a font's ascent and descent, so its
  baselines can sit up to a pixel or so higher.

### Settled while building DA.9 (2026-12-23)

- **`isolated` and `knockout`** are the scene layer's own flags (D-104). A
  plain group at full opacity is still only a transform and opens no layer.
- **`Group::shadows`** is a list of `DropShadow`, cast by everything the
  group shows after its clip, in the group's space, the first on top. They
  fade and blend with the group and isolate it (D-110). To have one shadow
  cast another, as chained CSS filters do, nest groups.
- **`blur` is twice the deviation** everywhere in this crate: in `Shadow`,
  in `DropShadow`, in CSS `box-shadow` and `text-shadow` and in Canvas's
  `shadowBlur`. Only CSS `drop-shadow()` takes the deviation itself; a
  binding that parses it doubles the length.
- **It is a type of its own**, not `Shadow`: spread and inset have no
  meaning for a free shape, so neither can be asked for.

### Settled while building DA.8 (2026-12-22)

- **`TextBox::mode`** is an `Option`. `None` paints with what the style has:
  its fill, its stroke, or both. A mode that needs a paint the style lacks
  is a build error at `style.fill` or `style.stroke`
  (`Problem::ModeNeeds`); a paint the mode leaves out is ignored.
- **A clipping mode clips the steps after it**, to the end of the list it is
  in: a group's, a pattern's or the drawing's. To end a clip sooner, put
  the text and what it clips in a `Group`. Empty text clips nothing.
- **It counts as nesting.** Each clip is a layer around the rest of its
  list, so it counts one level of `Limits::depth`.
- **Opacity and blend** are the text's, not the clip's: faded text still
  clips fully. Invisible text keeps its source text at any opacity.
- **Outlined text strokes the glyph run** instead of outline paths, so it
  carries its source text, and its glyphs sit where filled ones do. Golden
  `text_style` was regenerated for this: only its outlined word changed, by
  less than half a pixel.

### Settled while building DA.7 (2026-12-22)

- **`Pattern`** is `{ x, y, width, height, x_step, y_step, uncolored, steps }`.
  `Pattern::new(width, height, steps)` tiles edge to edge, and a `Pattern`
  converts into a `Fill`.
- It is held in an `Arc`: fills that share one share it in the scene, so an
  uncoloured pattern in ten colours is encoded once.
- `color` is required for an uncoloured pattern and refused for a coloured
  one. An uncoloured pattern holds no gradient, pattern or image, and no
  pattern holds a tag; each is a build error naming the step.
- Its steps count towards `Limits::steps` once per fill that uses it, and it
  nests like a group, at most two patterns deep.
- How large a tile is in pixels depends on the render, so a tile over the
  memory limit is the renderer's error, not `build`'s.

### Settled while building DA.1 (2026-12-08)

The first build took the simplest reading where §3 is silent; each can be
revisited before the crate is published.

- **Transform** is `geom::Affine`. A step's transform applies to the shape and
  its paint; a group's applies to every step inside and to its clip, composed
  from the inside out.
- **`ClipShape`** is `Rect { x, y, width, height, radius }`, `Ellipse { cx, cy,
  rx, ry }` or `Path(PathData)`, in the group's own space.
- **`Path`** fills with the non-zero rule.
- **`Line` with a fill** is an error (`a line has no fill; use a stroke`).
- **Gradient stops** need at least one, with offsets in `0..=1` that never
  decrease along the list.
- **Opacity** is checked to be in `0..=1`. A step or group at opacity 0, or a
  shape with neither fill nor stroke, encodes nothing. A step's fill and stroke
  fade together in one layer; a group at full opacity, source-over and with no
  clip adds no layer (D-86).
- **`build(&drawing, &mut scene, &resources, &limits)`**. `Resources` holds
  `images: Option<&dyn ImageSizes>` — only each image's pixel size, which is
  all fitting needs, so the crate stays off the raster crate (D7); a list of
  sizes indexed by `ImageRef` or a closure implements it. Fonts and the report
  join with DA.4. `check` runs the same validation without building.
- **`Image`** (DA.2) is placed by its box and the transforms of the groups
  around it; it has no transform of its own. `Fit` follows CSS `object-fit`,
  centred, and defaults to `Fill`. It is clipped to its box — a layer at full
  opacity with the box as clip — only when the fit overflows the box or it
  has a radius; `opacity` goes to `draw_image` itself, so no fading layer. An
  image the resources do not have, or one with no pixels, is a build error
  (`steps[2].image: no such image, or it has no pixels`); at render time a
  missing one would be a `RenderError` (D-85). A `tag` wraps the clip layer.
- **Units** are scene units. `Drawing` has no unit field yet.
- **`Stroke::new`** uses SVG's defaults, as the scene's `StrokeStyle::new`
  does: miter joins with limit 4, butt caps.
- **Requests from the PDF project (2026-12-08), all accepted:** PDF is a
  consumer; `Ink` adds CMYK and spot colours to fills and gradient stops, and
  `Style::overprint` maps to `DrawOptions`; `Group` takes a `Tag` (on `Image`
  with DA.2, on `Text` with DA.4); text keeps per-glyph clusters; scene and
  draw releases are announced together. A CMYK component, alpha or tint
  outside `0..=1`, a spot with an empty name, or a tag with neither role nor
  ID is a build error.
- **`PathData`** is a `geom::Path` or `Svg(String)`, SVG path data checked
  with the drawing: a syntax error names the field and the byte
  (`steps[0].data: expected a number at byte 7`), and the command limit counts
  the commands written. `parse_path` is public for Canvas `Path2D`.
- **CSS colours** parse with `parse_color` (or `str::parse::<Ink>`): hex,
  `rgb()`/`rgba()` and `hsl()`/`hsla()` in both syntaxes, `oklab()` and
  `oklch()` (space syntax only, as CSS Color 4 defines them; Tailwind v4's
  palette), angle units, `none`, the 148 named colours, `transparent`, and
  `device-cmyk()` to `Ink::Cmyk`. Out-of-range values clamp, as CSS clamps,
  except that an Oklab colour outside sRGB keeps its extended linear sRGB
  components (D-87) and clamps only when an 8-bit target is written;
  `currentcolor` and the other newer spaces (`lab()`, `lch()`, `color()`) are
  errors for now. A component that is a
  whole byte goes through the 8-bit path, so `rgb(100% 0% 0%)` and `#f00` are
  the same colour exactly. The model holds parsed `Ink`; a binding parses the
  strings it receives and reports their errors against its own field.

### Settled while building DA.4 (2026-12-16)

- **One layout path.** A text box is one `otf-fonts-layout` 0.9
  `layout_spans` call, with one span per piece of text (DA.10); the box's own
  style is the base. Typeset sets text through the same call.
- **Fonts** arrive as an `otf-fonts-core` `Collection` in
  `Resources::fonts`, like images. A box's families, weight, stretch and
  style make a CSS Fonts 4 `Query`; `Collection::stack` gives the faces, the
  named ones first, then one for each character they lack. A glyph run
  names its face by its place in the collection: `FontRef::new(i)` is
  `FaceId(i)`.
- **The renderer takes the same collection.** `Collection` implements the
  renderer's `FontRegistry` and the SVG writer's `FontSource` by that same
  rule, so the collection lent to `Resources::fonts` is the one passed to
  `RenderParams::fonts` or `SvgOptions::with_fonts`. No list of fonts is
  built in between. The registry traits return `Cow<Font>`: a list lends
  its fonts, a collection hands out clones that share the bytes. A
  collection without a face the scene names fails the render with
  `MissingFont`.
- **The scene records each face, and renderers check it (D-97).** `build`
  adds the face behind each handle its text uses, as the font file's
  fingerprint and the face's index (`SceneBuilder::add_font`). The CPU
  renderer and the SVG writer compare every font they are lent with that
  record, from a collection or a list alike, and refuse a mismatch with
  `FontMismatch` before drawing. So fonts lent in another order, a list
  built by hand or another collection with as many faces fail instead of
  drawing the wrong glyphs. A scene that already records another face
  under one of the drawing's handles refuses the whole drawing, before
  anything is encoded. The fingerprint is computed once per font file, so
  the check is a comparison per run; it catches mistakes and is not a
  security measure.
- **No font** for any family the box lists, or no collection, is a build
  error at `font.families`. Characters no face covers are not an error:
  they draw as the font's missing-glyph box, and `measure_text` reports
  their byte ranges.
- **Synthesis.** A weight of 600 or more on a face of 500 or less without
  a `wght` axis is emboldened; italic or oblique on an upright face without
  `slnt` or `ital` is slanted. The amounts are D-94's, used through
  `GlyphOptions::SYNTHETIC_BOLD` (0.02 em) and `GlyphOptions::SYNTHETIC_SKEW`
  (0.2); draw defines none of its own. A variable face takes its weight
  from its axis instead.
- **The box.** `width` and `height` are its outer size, padding included
  (CSS `border-box`); without them it fits its text. A width that leaves
  no room inside the padding is an error. `valign` places the text in a
  fixed height; text that overflows still shows. The style's transform
  moves the whole box, background included.
- **`fill`** is the style's fill, not a field of its own: one `Style`
  shape for every step. A box with neither fill nor stroke draws only its
  background.
- **Ellipsis** applies to the last line `max_lines` keeps. A one-line label
  that ends in `…` is a width with `max_lines: Some(1)`. The ellipsis's
  face is matched along with the text's, so it falls back like any
  character.
- **Checking lays out.** `check` lays each box out, so a font that cannot
  be used or text that cannot be laid out is refused before anything is
  encoded; `build` encodes the layouts it checked with.
- **No build report.** `build` still returns `()`. `measure_text` gives
  what a report would — the box's size, its lines, whether text was cut,
  the ranges no font covers — for the boxes a caller asks about.
- **`parse_font`** reads the CSS `font` shorthand, generics and quoted
  names included; lengths are CSS pixels, which are scene units. Relative
  sizes, `small-caps`, system fonts and CSS-wide keywords are errors.
- **Limits:** `Limits::text`, 10,000 characters per box, counts
  characters, not bytes.

### Settled after DA.4: sRGB compositing (2026-12-17)

- **A drawing composites in sRGB** (D-100): the API is a Canvas
  alternative, and Canvas 2D and CSS specify gamma-encoded compositing.
  60% white over black is 153, as in a browser, not linear light's 203;
  dark text on a light background has a browser's weight.
- **Appending keeps one space per scene.** The space is the scene's, set
  before anything is drawn, so `build` into a scene that already holds
  linear-light content is an error and adds nothing, as a font conflict
  is. Two drawings built into one scene share it.
- **Goldens regenerated** when this landed: `draw_ellipse_and_line`,
  `draw_group_clip_opacity`, `draw_image_radius_opacity`,
  `draw_opacity_and_rotation`, `draw_path_gradients`, `draw_rect_radius`,
  `draw_svg_paths_and_css_colours`, and every text golden
  (`text_alignment`, `text_fallback`, `text_max_lines_ellipsis`,
  `text_rtl`, `text_style`, `text_tamil`, `text_wrapping`). Each differs
  on antialiased edges and translucent paint only; `draw_background_gradient`
  and `draw_image_fits`, opaque with axis-aligned edges, are unchanged.

## 7. Tests

- Every step type and option has golden cases (TF.1).
- Every drawing renders byte-identical to the same scene built by hand with
  `SceneBuilder`.
- Invalid input — NaN, infinities, negative sizes, empty widths, unknown fonts,
  over-limit drawings — is a build error naming the field; never a panic.
- A fuzz target builds random drawings.
- Text boxes: wrapping, max lines with ellipsis, alignment, RTL, Tamil, mixed
  scripts with fallback inside one box.

---

## 8. Open questions

| # | Question | Recommendation |
|---|---|---|
| DQ-1 | Accept SVG path strings in `Path`? | **Settled 2026-12-08:** yes, `PathData::Svg`; Canvas `Path2D` needs the same parser |
| DQ-2 | Parse CSS colours and font shorthand in Rust, or in each JS binding? | **Settled 2026-12-08:** Rust, here; Canvas reuses them. Colours done, `device-cmyk()`, `oklab()` and `oklch()` included; the font shorthand is `parse_font` (DA.4) |
| DQ-3 | An optional `serde` feature for JSON drawings? | Not in v1 (D7); ES-Runtime maps JS objects itself |
| DQ-4 | Shadows in the first release? | No; DA.5 after blur (T6.4) |
| DQ-5 | Default colour space | sRGB, as CSS and Canvas assume |

---

## 9. Ergonomics notes from first use (2026-12-11)

Written after building the capability gallery (`examples/gallery.rs`), the
combination matrix (`tests/capabilities.rs`) and the limit/fuzz suite
(`tests/hostile.rs`). Each note cites what was actually written; this section
records friction, it does not change the contract above.

### What already works

- An error names the field and, for path data, the byte:
  `steps[0].steps[0].x: must be a finite number`. A refused build leaves the
  scene untouched, and `check` runs the same validation without building.
- `Style::fill`, `Style::stroke`, `Stop::new`, `Tag::role` and `Radius::Each`
  read well, and `Into<Fill>`/`Into<Ink>` mean `Style::fill(color)` and
  `Stop::new(0.5, color)` need no conversion at the call site.
- A `Drawing` is `Clone + PartialEq` plain data, so tests compare drawings and
  scenes directly and a binding can cache the last drawing it built.

### Friction, most costly first

1. **Every group repeats four defaults.** Six fields are required, and
   `opacity: 1.0, blend: BlendMode::SrcOver, clip: None, tag: None` appear on
   every ordinary group. The gallery and both test files all write them out.
   A `Step::group(steps)` (and a builder for the rest) would remove most of
   the noise without hiding anything.
2. **`Point` is `f64`, the shapes are `f32`.** Every `Step::Line` and every
   gradient in the gallery carries `x as f64`; the helpers exist mostly to
   absorb the casts. A `From<(f32, f32)> for Point` would make the common case
   read like the data it is.
3. **`Step::Image` is the only step without a `Style`.** It has its own
   `opacity` but no `transform`, so rotating or skewing an image needs a
   one-child `Group`. That is why the gallery places every image upright.
   An explicit `transform` on the step (keeping `opacity` where it is) would
   make images behave like shapes.
4. **`ClipShape` restates shape geometry.** `ClipShape::Rect` and
   `ClipShape::Ellipse` repeat the fields of `Step::Rect`/`Step::Ellipse`
   without a shared value type, so code that clips to a shape it also draws
   writes the numbers twice and can drift.
5. **`build`'s last two arguments are the same most of the time.**
   `&Resources::NONE, &Limits::default()` recurs at every call site. A
   `Drawing::build(&mut scene)` for the common case, with the four-argument
   form kept for bindings, would read better.
6. **Gradients are struct variants with a mandatory `extend`.** The gallery
   and both test files grew private `linear`/`radial` helpers for exactly
   this. `Fill::linear(from, to, stops)` and `Fill::radial(center, radius,
   stops)` would be the natural front door.
7. **`Style::default()` has neither fill nor stroke, and that is valid.**
   Forgetting a fill produces an invisible — not invalid — step. The
   "what cannot show is not encoded" rule makes this harmless, but a first
   user can spend a while on it. No change recommended; worth a line in the
   crate docs.

These are conveniences, not contract gaps. None of them blocked a drawing
that the model can express.

### Bugs found and fixed

A tag whose role or ID was an empty string (`Tag { id: Some(""), .. }`)
passed validation but `SceneBuilder` counts it as unnamed, so `build`
returned an error after earlier steps had already been encoded — a refused
build that still changed the scene, against the promise in §4. Found by the
mostly-valid fuzz profile, fixed in `check_tag` to require a non-empty role
or ID exactly as `ContentTag::is_named` does, with regression cases in
`tests/draw.rs` and `tests/hostile.rs`.

The same promise broke for deep nesting, found reviewing that fix: with
`Limits::depth` raised above 256, nested faded groups passed validation and
then `SceneBuilder` refused the 257th layer (or tag) after the steps before
it were encoded. `check` now caps the depth at `Limits::MAX_DEPTH`, one below
the scene's bound to leave room for a step's own layer and tag;
`tests/hostile.rs` builds the worst case at exactly that depth and refuses it
one deeper, with the scene left empty.

### Renderer issue found (reported, not fixed)

A finite but enormous curve stalls the rasterizer. A 64×64 surface drawing an
ellipse of radius `1e30`, or a rounded rect whose corner radius is `1e30`,
had not finished after 15 s in a release build; validation accepts both,
correctly, because they are finite and non-negative. Axis-aligned rects at
`1e30`, and a `1e30` rect stroked at `1e20`, render immediately, so the cost
is in flattening the curve, not in the coordinate values. This is stage 3
behaviour, not a drawing-API defect; `tests/hostile.rs` records the build-only
extremes. Any fix — clamping the segment budget by the curve's size on the
surface, or capping radii at a multiple of the drawing size in validation —
changes raster output and needs a `tsr bench` first.

### Not yet expressible (known phases, not friction)

Scene units are absent by plan. The gallery predates text and still stands in for it with
rounded bars.

### Text, from first use (2026-12-16)

Written after the text goldens, `measure_text` and the text fuzz target
(`tests/text.rs`).

8. **`TextBox` has twenty-four fields.** `TextBox::new` sets the defaults, and
   every test and golden writes `TextBox { width: …, ..TextBox::new(…) }`.
   That reads well; a box with a width is common enough that
   `TextBox::wrapped(text, x, y, width, font, fill)` would be worth having.
9. **`Align` comes from `otf-fonts-layout`.** It has `Left` and `Right` as
   well as Doc 05's four, which a JSON binding mapping CSS `text-align`
   wants anyway. Re-exported, so callers need not depend on the layout
   crate.

### Renderer issue found and fixed

The text fuzz target placed a box at `x = 1e30`: finite, so it passed
validation, and the CPU renderer then overflowed `i64` placing its glyphs —
a panic, against I-8. The renderer now treats a glyph more than 2^53
pixels from the origin as off the surface, with a regression test in
`otf-2d-engine-cpu/tests/text.rs`.
