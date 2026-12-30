# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- CI and `tsr ci` no longer run the `publish-order` check; the release tool
  orders the crates. `tsr publish-order` still runs it by hand.
- Tests build for x86-64-v3, the only x86-64 supported (D-124). The separate
  `test:v3` task and its CI job are gone.

### Fixed

- Clippy passes with Rust 1.101, whose `unnecessary_lazy_evaluations` lint
  failed CI. Nothing draws differently.
- The `-draw` fuzz test's generator fits a test thread's stack in a debug build.
  It overflowed there, which failed CI since 0.8.0; the library did not.

## [0.9.0] - 2026-12-30

### Added

- Benchmarks of ten small labels with a text shadow and of a turned box shadow,
  with recorded baselines, so `tsr bench` fails when either slows down.

### Changed

- **Breaking:** x86-64 programs need x86-64-v3, which includes AVX2, as the
  organisation's Code Policy sets out; any 64-bit ARM processor is supported
  (D-124). Nothing checks for it. Build x86-64 programs with
  `-C target-cpu=x86-64-v3`: the pixel loops are now plain Rust the compiler
  vectorizes. Built so, everything draws as fast as in 0.8.0, and solid fills
  and text up to a fifth faster. Without it, gradients and soft shadows take up
  to 2.4 times as long. No pixel changes.
- A layer holding text or images takes only the memory and time its content
  needs, not its clip's or the whole surface's (D-125). Ten small labels with a
  text shadow on a 1200 × 630 picture draw in 0.6 ms instead of about 50. No
  pixel changes.
- Rotated and skewed box shadows with a blur of 18 device pixels or more draw
  faster on 8-bit targets (D-126): at a blur of 60, twice as fast with square
  corners and five times with rounded ones. No pixel changes.

### Removed

- **Breaking:** the AVX2 kernels and the choice between them and the scalar
  ones (D-124): `Simd`, `RenderParams::simd`, `RenderStats::simd`,
  `Capabilities::simd`, `FineStats::simd`, and the `simd` argument of
  `-raster`'s render and composite functions. Every published crate now forbids
  unsafe code.

## [0.8.0] - 2026-12-30

### Added

- Conic gradients, as CSS's `conic-gradient` and `repeating-conic-gradient`
  (D-118): `Paint::ConicGradient` in `-scene`, `Fill::Conic` in `-draw`, drawn
  by both CPU pipelines. The SVG writer refuses them with
  `Unsupported::ConicGradient`, since SVG has none.
- Box shadows with elliptical corners (D-119), so `border-radius: 50%` on a
  wide box casts an elliptical shadow: outer, inset, blurred and spread, in
  the renderer, the SVG writer and `shadow_mask`. `CornerRadii` in `-geom` is
  a width and a height for each corner.
- A glyph run records its letter spacing (D-121), so a vector writer can tell
  it from kerning without shaping the text again: `TextRun::letter_spacing`,
  read with `GlyphRunView::letter_spacing`. `None` means the producer did not
  say. Glyph positions already hold it, and nothing draws differently.

### Changed

- **Breaking:** `otf-fonts-core`, `-shape` and `-layout` are 0.12 (D-123).
  Their types are in this API, so the callers move with it. A font compiled
  into the program can be lent as it is, with `Font::from_static`.
- A box shadow with no blur has hard edges on whole pixels, as Chrome draws
  it, and antialiased ones elsewhere (D-120). It used to be blurred by a third
  of a pixel. `BoxShadow::render_sigma` is zero for it, and `is_sharp` tells.
  Blurred shadows are unchanged.
- **Breaking:** `BoxShadow::radii` is a `CornerRadii`, and `box_shape` and
  `shadow_shape` return one (D-119). `BoxShadow::new` still takes a
  `RectRadii`, or a number, but is no longer `const`. A shadow with circular
  corners draws as before.
- **Breaking:** the stored scene format is version 10, since a box shadow's
  record holds eight radii (D-119) and a glyph run's its letter spacing
  (D-121). `Scene::from_bytes` refuses older bytes with `UnsupportedVersion`;
  encode the scene again.
- **Breaking:** `TextRun` and `GlyphRunDesc` have fields for letter spacing. A
  `TextRun` made with `..TextRun::new(…)` needs no change.
- **Breaking:** `Paint`, `PaintKind` and `Fill` have a conic variant, so a
  `match` on one of them needs another arm.
- Gradients draw several times faster in the 8-bit pipeline, with every pixel
  unchanged (D-116). They are worked out and blended in runs of pixels, with
  AVX2 where the CPU has it. Images, patterns and masked fills blend the same
  way.
- Inset and outer box shadows, layers with opacity and fills under a rounded
  clip draw several times faster in the 8-bit pipeline, with every pixel
  unchanged (D-117).
- Both are as fast in a program built with `overflow-checks = true` (D-122).
- **Breaking:** `-raster`: `composite_layer` takes the `Simd` to use.

### Fixed

- `Cargo.lock` takes the `otf-fonts` crates from crates.io, with checksums. It
  was committed with them linked to a local checkout, so `--locked` failed.

## [0.7.0] - 2026-12-29

### Added

- `-draw`: where text wraps (D-113). `TextBox` has `white_space`,
  `word_break`, `overflow_wrap` and `word_spacing`, as the CSS properties, and
  each `TextSpan` may have its own.
- `-draw`: `Limits::text_work` bounds the steps laying out one text box may
  take. A box that needs more is `Problem::TooMuchWork`.

### Changed

- **Breaking:** `otf-fonts-core`, `-shape` and `-layout` are 0.11 (D-113).
  Their types are in this API, so the callers move with it. No golden moved.
- **Breaking:** `-draw`: `TextBox`, `TextSpan` and `Limits` have more fields.
  Code that starts from `TextBox::new`, `TextSpan::new` or `Limits::default`
  is unaffected.
- `-draw`: `TextBox::ellipsis` also cuts a line that may not wrap and is wider
  than the box.

### Fixed

- `-svg`: a pattern whose tile does not start at the origin was drawn in the
  wrong place, or not at all. Its `<pattern>` has a `viewBox` now (D-114).

### Internal

- `cargo deny` is a gate (`tsr deny`) and a CI job (D-115). `serde_json` and
  `serde`, used by the test harness and benchmarks alone, are updated past
  three advisories and a yanked release.
- Every fuzz target reports how many inputs reach what it tests, and fails
  under 20% (D-115). The drawing, parser and scene decoder targets have new
  generators for it: 2% of random drawings were drawn before, 32% are now.

## [0.6.0] - 2026-12-23

### Added

- Drawing onto existing pixels (D-107). `RenderParams::backdrop` is
  `Backdrop::BaseColor`, which clears the target as before and is the
  default, or `Backdrop::Target`, which draws onto the pixels the target
  holds. Blend modes and knockout groups see them as they do a Canvas's,
  and isolated groups still start transparent. Works for 8-bit and float
  targets, in both blend spaces and pipelines, and with a render origin,
  where tiles equal the whole render byte for byte. A pixel nothing is
  drawn on keeps its exact bytes. Multiply and screen over a photo match
  Chrome's Canvas within 2 codes away from antialiased edges.
- Soft masks (D-109): `SceneBuilder::push_mask(MaskKind)` opens a group
  that masks the layer around it, by its alpha or its luminosity, as PDF's
  `SMask` and SVG's `<mask>` do. Rendered in both blend spaces and
  pipelines, tiles equal to the whole; content behind a mask still blends
  with what is beneath, the target's own pixels included. Matches Chrome
  and resvg within 2 codes. The SVG writer writes `<mask>`.
  `ResolvedLayer` and `DrawItem::BeginLayer` have `mask` and `masked`.
- Drop shadows of any shape (D-110):
  `SceneBuilder::push_layer_with_shadows(&LayerOptions, &[DropShadow], ..)`
  opens a layer that casts CSS `drop-shadow()`s: its finished alpha moved,
  blurred and coloured, beneath it. Text, images and groups all take this
  path. Rendered in both blend spaces and pipelines, tiles equal to the
  whole, what is off the surface casting onto it. Matches Chrome within 3
  codes from a deviation of 2 up. The SVG writer writes a `<filter>`.
  `DrawItem::BeginLayer` has `shadows`.
- `-draw`: `Step::Group` has `isolated`, `knockout` and `shadows` (D-111).
  A `DropShadow { offset_x, offset_y, blur, color }` is cast by everything
  the group shows; `blur` is a CSS blur radius, twice the deviation.
- `-draw`: text boxes of several styles (D-112). `TextBox::spans` is more
  text after the box's own, each `TextSpan` with its own font, fill, stroke
  and language, laid out as one paragraph: it wraps, kerns and orders
  right-to-left text across spans. `TextBox::language` is a BCP 47 tag.
  `TextBox::text_shadows` is CSS `text-shadow`. `Limits::spans` bounds them.
- `-raster`: `Backdrop`, `decode_f32_in` and `encode_f32_onto`.

### Changed

- **Breaking:** `RenderParams` has a `backdrop` field. Code that starts from
  `RenderParams::new` is unaffected.
- **Breaking:** the scene byte format is version 8; scenes saved by 0.5
  are refused. `EncodeError` has `NoMaskedLayer`, `AfterMask` and `InMask`,
  and `RenderError` has `LayerTooLarge`.
- **Breaking:** `otf-fonts-core`, `-shape` and `-layout` are 0.9 (D-108).
  Their types are in the public API, so consumers must move with them.
- **Breaking:** `-draw`: `Step::Group`, `TextBox` and `Limits` have more
  fields. Code that starts from `TextBox::new` or `Limits::default` is
  unaffected.

### Fixed

- `-draw`: a drawing nested to the deepest level allowed overflowed a 2 MiB
  thread stack in a debug build with recent compilers. Checking and building
  a group now take a small part of the stack they did.

## [0.5.0] - 2026-12-22

### Added

- `-draw`: box shadows (D-102). `Style::shadows` is a CSS `box-shadow`
  list of `Shadow { offset_x, offset_y, blur, spread, color, inset }`, on
  `Rect` steps and text boxes, painted in CSS's order. On any other step a
  shadow is a build error naming the step (`Problem::ShadowOnStep`).
- Blend modes (D-103): `BlendMode` has all sixteen of CSS
  `mix-blend-mode` and PDF, separable and not. They work on
  `SceneBuilder::push_layer` and on draw's `Style::blend` and
  `Group::blend`, in both blend spaces and both pipelines, and match
  Chrome within 2 codes. A blend sees everything beneath it, through the
  layers around it. The SVG writer writes `mix-blend-mode`.
- Isolated and knockout groups (D-104), as PDF defines them:
  `SceneBuilder::push_layer_with(&LayerOptions { blend, alpha, isolated,
  knockout }, ..)`. Rendered by the CPU backend and checked against
  Ghostscript. The SVG writer writes `isolation:isolate`, and refuses a
  knockout group that painting over would not reproduce
  (`Unsupported::Knockout`). `ResolvedLayer` and `DrawItem::BeginLayer`
  carry both flags.
- Tiling patterns (D-105): `SceneBuilder::push_pattern(&Tiling)` and
  `pop_pattern` record a tile, and `Paint::Pattern { pattern, transform,
  color }` repeats it over any fill, stroke or glyph run. Coloured, or
  uncoloured and taking each paint's colour; with gaps or overlaps; a
  pattern may be painted with another. Drawn by the CPU backend, checked
  against Ghostscript, and written by the SVG writer as `<pattern>`. A tile
  over 64 MiB at the size it is drawn is `RenderError::PatternTooLarge`.
  Vector front-ends read the content with `Resolver::resolve_pattern`.
- `-draw`: `Fill::Pattern`, on every fill and stroke, with a `Pattern` of
  steps.
- Text render modes (D-106): PDF's `Tr` 0 to 7 as `TextRenderMode`, on
  glyph runs through `SceneBuilder::draw_text_run(&TextRun)`: fill, stroke,
  both, invisible, and the four that clip. `SceneBuilder::push_text_clip`
  opens a layer clipped to the text drawn by those four. Invisible text
  draws nothing and stays in the scene, with its source text, for a
  searchable layer over a scan. Rendered by the CPU backend, checked against
  Ghostscript, and written by the SVG writer, which refuses a clip to
  synthetic bold text (`Unsupported::BoldTextClip`). Vector front-ends read
  `GlyphRunView::{mode, stroke}` and `ClipElement::Text`.
- `-draw`: `TextBox::mode`. A clipping mode clips the steps after the text,
  to the end of its group. A mode without the paint it needs is a build
  error (`Problem::ModeNeeds`).
- `-raster`: `PatternCell`, `PatternPaint`, `render_pattern`,
  `render_pattern_f32`, `MAX_PATTERN_CELL_BYTES`.
- `-color`: `BlendMode::{ALL, from_u32, css_name, mix, over_backdrop}` and
  `blend_premul`. `-raster`: `composite_group`, `GroupComposite`,
  `decode_premul`, `TargetMut::{row, pixel_at}`. `-scene`:
  `ResolvedLayer::mixes` and `DrawItem::BeginLayer::mixes`.

### Changed

- **Breaking:** `Paint` and draw's `Fill` have a `Pattern` variant, and
  `SceneMemory` a `patterns` field.
- **Breaking:** `ClipElement` has a `Text` variant, `GlyphRunDesc` has
  `mode`, `stroke` and `stroke_paint`, `LayerDesc`, `ClipMask` and
  `ResolvedLayer` have `text_clip` and `text_clip_len`, `SceneMemory` has
  `clip_runs`, and draw's `TextBox` has `mode`.
- `-draw`: a text box's stroke is part of its glyph run rather than separate
  paths, so its glyphs sit at the same snapped positions as filled ones.
  Outlined text moves by less than half a pixel.
- **Breaking:** the scene byte format is version 7. A layer with an unknown
  blend mode is refused rather than read as source-over. `LayerDesc` has a
  `flags` field.
- **Breaking:** `-svg`'s `Unsupported::BlendMode` is gone; blend modes are
  written. `Unsupported::BlendThroughGroup` refuses a blend that reaches
  through a group SVG would isolate.
- **Breaking:** `-draw`'s `Style` has a `shadows` field and `Limits` a
  `shadows` limit (64 per box); struct literals need them or
  `..Default::default()`.
- **Breaking:** `otf-fonts-core`, `-shape` and `-layout` move from 0.7 to
  0.8 (D-101). Their types are part of the public API here, so a consumer
  that lends fonts must use 0.8 too. Nothing this engine uses changed.

## [0.4.0] - 2026-12-17

### Added

- A render origin (D-98): `TargetMut::with_origin(x, y)` makes a target a
  window onto a larger surface, its top-left at device pixel `(x, y)`, so a
  caller renders any sub-rectangle without moving its coordinates.
  `RenderParams::width` and `height` stay the surface's. A tile equals the
  matching region of a whole render byte for byte, by construction: stages
  3 to 5 run in the surface's pixels as before, and only stage 6 knows the
  window. The origin may be negative and the window may reach past the
  surface, where it holds the base colour. A window skips the draws and
  layer pixels it cannot show. Targets without an origin render exactly as
  before. Every golden scene in `-cpu` and `-draw` is now also checked in
  tiles, and a new fuzz target (`tiles_fuzz`) checks random scenes, every
  pipeline and format, threads and tile geometries.
- Box shadows, for Tailwind's `shadow-*` and `inset-shadow-*` (D-99).
  `SceneBuilder::box_shadow` draws one shadow of a CSS `box-shadow` list in
  a solid colour: a `BoxShadow` is a box with per-corner radii, an offset, a
  blur radius with CSS's meaning (σ = blur / 2), a spread and an inset flag.
  An outer shadow is clipped to outside its box, an inset one to inside it;
  a list draws each shadow as its own item. Invalid values are
  `EncodeError::InvalidShadow`. Vector front-ends read it as
  `DrawItem::Shadow`.
  - The CPU backend evaluates the Gaussian analytically, so each pixel
    depends on its position alone and tiles equal the whole render. Under an
    axis-aligned transform the shadow is tabulated per draw: a 1080p page
    of 24 Tailwind cards and a panel renders in about 50 ms (new
    `shadow/cards_1080p` benchmark).
  - Against headless Chrome, Tailwind's `shadow-sm` to `shadow-2xl` and
    `inset-shadow-sm` agree within 3 alpha codes away from the box's edge
    and 6 on it. Chrome blurs with three box filters, narrower than CSS's
    σ, so denser shadows differ more; each case's bound is in
    `-cpu/tests/shadow.rs`, with the Chrome references and the script that
    makes them in `tests/chrome/`.
  - `otf_2d_engine_raster::shadow_mask` renders one shadow as an 8-bit mask
    at any resolution, for a vector writer to embed as a soft mask, as
    Chrome prints shadows. It is the function the renderer evaluates.
  - The SVG writer writes a shadow as `feGaussianBlur` under a clip; resvg's
    render of it matches the engine's within the parity tolerance.
  - Fuzz coverage in the scene builder, SVG writer and tiles targets.
- The blend space as scene data (D-100, amending D-31). Linear light stays
  the engine's model and the default; `SceneBuilder::set_blend_space(
  BlendSpace::Srgb)` declares, once for the whole scene, that its content
  composites in gamma-encoded sRGB, as CSS, Canvas 2D and PDF specify. 60%
  white over black is then 153, as in Chrome, where linear light gives 203.
  - Covers fills, antialiasing coverage, layer opacity, images and shadows,
    in both the `u8` and `f32` pipelines, extended values kept. Gradient
    interpolation is unchanged (D-71).
  - An 8-bit target of an sRGB scene holds the encoded value premultiplied,
    as Canvas and tiny-skia store it; a float target stays linear light.
  - Stored in the byte format (header byte 21) and readable by front-ends
    through `Scene::blend_space` and `ResolvedScene::blend_space`. Scenes
    that do not set it render, serialize and hash as before; no golden
    changed.
  - The SVG writer maps an sRGB scene exactly: an SVG viewer draws it as
    the engine does, checked across the golden corpus away from edges. A
    linear-light scene keeps its documented difference where it is
    translucent.
  - The resvg corpus now builds its scenes in sRGB, as SVG specifies: 42 of
    its 44 `blend` files pass on colour too, and the two left differ only
    by gradient interpolation (D-71). The tiny-skia reference test compares
    sRGB scenes on bytes: every pixel away from an edge matches exactly.
  - Colour glyphs: a `COLR` glyph's layers composite in the scene's blend
    space, as browsers composite them, and the colour glyph cache keys a
    glyph by it (`GlyphKey::blend_space`). Linear-light scenes draw colour
    glyphs as before. New goldens `color_glyph_translucent_linear` and
    `color_glyph_translucent_srgb` show translucent layers in each space.
  - Fuzz coverage in the scene builder and tiles targets.

### Changed

- `otf-2d-engine-draw` composites as Canvas 2D and CSS do: `build`
  declares `BlendSpace::Srgb` on the scene (D-100), so translucent paint,
  layer opacity and antialiased edges match a browser, and text has a
  browser's weight. Building into a scene that already holds linear-light
  content is refused with `EncodeError::BlendSpaceTooLate`, adding nothing.
  Regenerated goldens: `draw_ellipse_and_line`, `draw_group_clip_opacity`,
  `draw_image_radius_opacity`, `draw_opacity_and_rotation`,
  `draw_path_gradients`, `draw_rect_radius`,
  `draw_svg_paths_and_css_colours`, `text_alignment`, `text_fallback`,
  `text_max_lines_ellipsis`, `text_rtl`, `text_style`, `text_tamil` and
  `text_wrapping`; `draw_background_gradient` and `draw_image_fits` are
  unchanged.

- `otf-2d-engine-cache` no longer depends on `-geom`, `-color`, `-scene`
  or `-raster`, none of which it used: it now has no dependencies. The
  bench no longer depends on the `otf-2d-engine` facade, and the workspace
  no longer lists `otf-2d-engine-draw` or the facade as shared
  dependencies, since no crate named them. The build has no
  unused-dependency warnings.
- **Breaking:** `otf_2d_engine_cache::GlyphKey` has a new public field,
  `blend_space` (D-100); code that builds a key names it, zero for a
  coverage glyph.
- **Breaking:** the scene byte format is version 6, with a new arena buffer
  for box shadows (D-99) and the blend space in header byte 21 (D-100).
  Scenes saved by version 5 are refused with `UnsupportedVersion`; rebuild
  them.

### Fixed

- The first 0.4.0 publish stopped at draw: the release bump gave draw's
  dev-dependencies on cpu, svg and raster, and cpu's on svg, a version
  again, so cargo kept them in the published manifest and draw needed cpu
  0.4.0 on crates.io first. They are path-only again, which cargo drops on
  publish.
- The release workflow runs release tool v0.46.0, whose version bump leaves
  path-only dev-dependencies without a version, so the next release bump
  does not undo the fix above.

## [0.3.0] - 2026-12-16

### Added

- `otf-2d-engine-svg`, a new front-end crate: `render_svg` writes a scene
  as an SVG 1.1 string, the vector counterpart of `otf-pdf-write` (TF.3,
  D-96). It writes paths with their fill rule; strokes with dashes, caps,
  joins and miter limits; solid colours, with CMYK and spot inks as their
  sRGB values; linear and radial gradients; clips; layers with opacity;
  transforms; images as `data:` URIs with their PNG or JPEG bytes passed
  through; glyph runs as outline paths from `otf-fonts-core`; and content
  tags as groups with an ID, a language and a `<title>`. What SVG 1.1
  cannot express — blend modes, overprint, image paints, different start
  and end caps, a focal point outside its circle, colour glyphs, tag
  roles — is an error, never dropped. The same scene gives the same bytes,
  every value is escaped, and the document has no script, event attribute
  or external reference. Every golden corpus (geometry, layers, images,
  text, draw) is written to SVG and rendered back within the parity
  tolerance, and a proptest fuzz target writes random scenes. Ready to
  publish at 0.x.
- Two invariant gates: no core crate depends on a front-end (Doc 02 §1),
  and the SVG writer reads no arena record (D-96).
- `GlyphOptions::SYNTHETIC_BOLD` (0.02 em) and
  `GlyphOptions::SYNTHETIC_SKEW` (0.2) in the scene: the amounts a front-end
  asks for when it synthesises a bold or italic a face lacks, now fixed in
  D-94. The drawing API's text uses them instead of copies of its own.
- Text boxes in `otf-2d-engine-draw` (DA.4): `Step::Text(TextBox)` wraps
  to a width, cuts at `max_lines` with an optional ellipsis, aligns across
  and down its box, sets right-to-left and complex scripts such as Tamil,
  and falls back to other faces for characters its fonts lack. A box is
  one `otf-fonts-layout` 0.7 `layout_spans` call with one span, so Typeset
  and draw lay text out the same way. Fonts arrive as an `otf-fonts-core`
  `Collection` in `Resources::fonts`, like images. Glyph runs carry their
  source text with per-glyph clusters for vector writers; a stroke on text
  strokes its outlines. `measure_text` reports a box's size, lines, cuts
  and uncovered text; `parse_font` reads the CSS `font` shorthand. An
  invalid box (no width inside its padding, NaN, an unknown font, too much
  text for `Limits::text`) is a build error naming its field, never a
  panic. Goldens cover wrapping, max lines with an ellipsis, alignment,
  RTL, Tamil, fallback inside one box and text styles; a fuzz target
  builds random boxes.
- The test kit has two more fonts from the Fonts corpus: Noto Sans Hebrew
  (right to left) and Noto Sans Tamil.

### Changed

- **Breaking:** a scene records which face each font handle stands for
  (D-97), and renderers refuse any other. `SceneBuilder::add_font(font,
  FontIdentity::new(font.fingerprint(), font.index()))` must be called
  once per handle before a glyph run names it: a run naming a font not
  added is `EncodeError::UnknownFont`, and another face for a recorded
  handle is `EncodeError::FontConflict`. The CPU renderer and the SVG
  writer compare every font they are lent, from a list or a `Collection`,
  with the record, and refuse a mismatch with `RenderError::FontMismatch`
  or `SvgError::FontMismatch` before drawing: fonts in another order, or
  another collection with as many faces, no longer draw the wrong glyphs.
  The fingerprint is `otf-fonts-core`'s, computed once per font file, and
  catches mistakes; it is not a security measure. The scene byte format
  is version 5, with a font buffer; version 4 bytes are refused. The
  drawing API records the faces its text uses, and refuses a drawing whose
  scene already records another face under one of its handles.
- **Breaking:** `FontRegistry::font` (raster, cpu) and the SVG writer's
  `FontSource::font` return `Option<Cow<'_, Font>>` instead of
  `Option<&Font>`. A list of fonts still lends them; an `otf-fonts-core`
  `Collection` is now a registry and a source itself, with `FontRef::new(i)`
  as `FaceId(i)`, the rule the drawing API numbers faces by. A drawing's
  text is rendered or written with the same collection it was built with,
  so no list of fonts is built in between and none can be in another
  order; a face the collection lacks is a `MissingFont` error.
- The workspace uses `otf-fonts-core` 0.7 (was 0.5), with
  `otf-fonts-shape` and `otf-fonts-layout` 0.7 for the drawing API's text,
  so the engine and Typeset can share one Fonts release. 0.7 adds
  `Font::fingerprint`. No engine code changed for either move, and every
  test passes unchanged, including the text golden corpus and the colour
  glyph tests.

### Fixed

- cpu's and draw's dev-dependencies on sibling crates are path-only again.
  The release bump had given them a version, which keeps a dev-dependency
  in the published manifest, so draw's first 0.3.0 publish needed cpu 0.3.0
  on crates.io before cpu was released, and stopped there. The release
  tool's bump now leaves a path-only dev-dependency alone.

- The CPU renderer panicked (`i64` overflow) on a glyph whose origin was
  finite but far off the surface, such as a text box at `x = 1e30`. A glyph
  more than 2^53 pixels from the origin is now off the surface and draws
  nothing: none reaches the surface from there, since a glyph's matrix
  saturates at `i32`. Found by the draw crate's text fuzz target; speed is
  unchanged.
- An even-odd fill no longer paints solid across whole tiles that lie
  where the winding number is even. Spans between edges took their
  coverage by the non-zero rule whatever the draw's rule was, so a ring of
  two rectangles wound the same way (a page border, as Typeset draws one)
  was filled solid wherever a 256-pixel tile fell inside it. Non-zero
  fills are unchanged, and so is speed.
- The vector read interface documented `DrawItem::Image` as drawn into the
  unit square; it is drawn into its own rectangle `[0, w] × [0, h]` in
  image space, as Doc 02 and the renderer have it. Only the comment
  changed.
- A glyph could vanish from a cached render (I-6). When the glyph atlas
  compacted, it could drop a glyph this frame had already placed, and the
  renderer then skipped it; whether it happened depended on hash-map order,
  so `eviction_and_compaction_never_change_a_byte` failed about one run in
  fifteen. Compaction now packs in a total order, this frame's glyphs
  first, and undoes itself rather than drop one of them.

## [0.2.0] - 2026-12-15

### Added

- **`publish-order` check** (`scripts/check-publish-order.sh`, in `tsr ci`
  and the lint job): fails when a published crate has a versioned
  dev-dependency on a workspace crate that is not also a normal dependency.
  The `package` dry run cannot catch this, because over several crates at
  once cargo stands in local packages for siblings not yet on crates.io.
- **TP.2 (prepared, not published)** — `otf-2d-engine-raster`, `-cache`,
  `-cpu` and `-draw` are ready for crates.io at 0.x (D-78, amended): a README
  for each, whose example runs as a doctest, a description, keywords,
  categories, a LICENSE copy, and an `include` list anchored at the crate
  root, so each packages only its sources, README and licence — no tests,
  benches, examples or goldens. `cargo doc` is warning-free for each, crate
  docs link to the design documents on GitHub, and `release.toml` lists the
  four after scene in dependency order. The `package` task dry-runs all
  seven published crates in one invocation; raster also builds alone against
  the geom, color and scene 0.1.0 already on crates.io. The repository
  README's example now runs as a doctest of the unpublished `otf-2d-engine`
  facade instead of `-cpu`, so no package refers to a file outside itself.
  The maintainer runs the release.
- **`oklab()` and `oklch()` in `parse_color`.** CSS Color 4's Oklab
  notations, which Tailwind v4 writes its palette in: lightness as a number
  or percentage (clamped to `0..=1`), `a`, `b` and chroma as numbers or
  percentages of 0.4, hue in degrees or any angle unit, `none`, and `/ alpha`;
  the comma syntax is refused, as CSS refuses it. The colour converts through
  Ottosson's matrices to linear sRGB, and one outside sRGB keeps its extended
  components (D-87), clamped only when an 8-bit target is written. Tests
  check the conversion against references computed through the forward
  matrices, four Tailwind v4 entries against their published hex fallbacks,
  every spelling, the errors, and an out-of-gamut fill rendered into 8-bit
  and float targets.
- **Drawing API first-use notes.** Doc 05 §9 records what building the
  gallery and the test suites revealed: the group/list/point/gradient
  boilerplate that convenience constructors would remove, the image step's
  missing transform, and a stage-3 renderer stall on finite but enormous
  curves (reported, not changed). It also records the empty-tag validation
  bug the fuzz profile found and the fix. The section records what already
  reads well, too.
- **Drawing limits, reuse and hostile input.** `otf-2d-engine-draw/tests/hostile.rs`
  checks each limit at exactly the limit and one past it (steps, group depth,
  path commands, gradient stops), that a refused build leaves an existing
  scene untouched, that `build` appends rather than replaces, that 64
  reset-and-rebuild rounds stay byte-identical and never grow the scene
  arenas, that validation allocates nothing on success, that a rebuild
  allocates the same amount each time, and that huge finite coordinates build
  (and axis-aligned ones render) without a panic. The hostile-input generator
  gains a second, mostly-valid profile so cases actually reach the rasterizer
  instead of being refused by the first invalid opacity.
- **Drawing combination coverage.** A matrix of 864 drawings in
  `otf-2d-engine-draw/tests/capabilities.rs` crosses 0–2 nested groups, four
  transform sets, four clip shapes, group and step opacity, linear and radial
  gradients, three corner-radius forms, and requires every case to render
  byte-identically to the same scene built by hand with `SceneBuilder`. Other
  tests check that a full-opacity unclipped group adds no layer and matches
  the flattened picture, that a group fades its result rather than each step
  inside it, that CMYK and spot inks survive gradients, clips and fades as
  given, that a zero-opacity group encodes nothing while still being fully
  validated, and that an image inside a nested, clipped, faded group is placed
  and clipped in the group's space.
- **Drawing capability gallery.** `otf-2d-engine-draw/examples/gallery.rs`
  renders four data-only drawings — a social card, a badge, a certificate and
  an annotation label — at 1× and 2× into `target/draw-gallery/`. Between
  them they use every DA.1–DA.2 step, fill, gradient, stroke, clip, opacity,
  transform, image fit, CMYK and spot ink, tag and SVG path the crate accepts.
  The example's tests require every draw to resolve, none to be skipped and
  the output to be deterministic.
- **Colour glyphs (T4.4, D-95).** Glyph runs in a font with `COLR` v0 or v1
  data now draw in colour: layers, solid fills, linear, two-circle radial
  and sweep gradients with pad, repeat and reflect, transforms, glyph clips
  and clip boxes, all 28 composite modes, `PaintColrGlyph` and variable
  paints, from palette 0. Each glyph is painted in float into its own RGBA
  bitmap, cached in an RGBA atlas within `CacheBudgets::glyph_color_bytes`
  (previously unused), and drawn like an image. The foreground colour is a
  solid run's colour; under a gradient or image paint it is black. A damaged
  paint graph skips the glyph, counted in `glyphs_skipped`, with nothing of
  it drawn. Bitmap emoji (`sbix`, `CBDT`) are not drawn yet. Three goldens
  cover every glyph of otf-fonts' `COLR` test font, copied into
  `otf-2d-engine-testing/fonts/` with its damaged twin; tests check solid
  and gradient glyphs against the same shapes drawn as paths, the cache and
  its eviction, threads and SIMD, damage, and allocation.
- **Text golden corpus (T4.6).** Seventeen `draw_glyphs` cases, each
  recorded at 1×, 2× and 3× device scale (51 images): a size ramp, a
  paragraph, the three outline formats (TrueType, CFF, CFF2), quarter-pixel
  phases, TrueType and CFF2 variations, rotation, stretch and shear,
  synthetic styles, gradient ink, clips, translucent runs and group
  opacity, light text on dark, glyphs too large for the atlas, runs off
  every edge, repeated glyphs and fractional baselines. Each also renders
  with the caches bypassed and through the f32 pipeline, and must draw
  every glyph it names.
- **Synthetic slant and bold, and variable-font weights (T4.5, D-94).**
  `GlyphOptions::synthetic_skew` shears glyphs (x += skew·y, y up) and
  `synthetic_bold` widens every stem by that many em in total, half on each
  side (stroked with round joins, capped at 1 em); runs using them now draw
  instead of being skipped. Both are part of the glyph cache key, and
  bypassing the cache changes no byte. Tests check the slant against the
  sheared outline, the widening against the requested amount within 1/8 px,
  zero values against none, and a variable font at four weights against
  otf-fonts' outlines. Colour glyphs (T4.4) wait for otf-fonts to expose
  COLR and CPAL data.
- **The glyph cache in full (T4.3, D-93).** Glyph positions snap to a
  quarter pixel across and a whole pixel down, and glyph shapes to a quarter
  pixel per em, so text at fractional positions and sizes shares bitmaps.
  Coverage packs into shelf-packed A8 atlas pages that never exceed
  `CacheBudgets::glyph_coverage_bytes` (16 MiB by default, set with
  `CpuBackend::set_cache_budgets`); least recently used glyphs are evicted,
  never one the current frame draws, and the atlas is compacted when
  eviction alone leaves no room. Resolved fonts are bounded too.
  `CacheStats` adds bypassed glyphs, live bytes, evictions and compactions.
  A new text benchmark corpus — a 1080p page, warm and uncached — hits the
  cache 97.5% of the time in its first frame and 99.75% over ten; a
  million-draw soak never exceeds the budget; a forced-fragmentation run
  compacts and still renders byte-identical to the caches bypassed.
- **Text renders: glyph runs through a glyph cache (T4.2, D-92).** Each
  glyph is rasterized once, by the same stages as a filled path, into A8
  coverage kept in the new glyph cache; every later draw, in any colour,
  gradient or image paint, reuses it. A run's coverage is painted by the
  same stage 6 as every other draw, so clips, layers, both pipelines,
  threads and SIMD all apply to text unchanged. Fonts come in through
  `RenderParams::fonts`; a missing font, or one that cannot be drawn at the
  run's variation values, fails the render before a pixel is written
  (`RenderError::MissingFont`, `RenderError::InvalidFont`). Glyphs larger
  than 128 px skip the cache. `CpuBackend::cache_stats` reports hits,
  misses and bytes; `RenderStats` counts glyphs cached, rasterized and
  skipped; `Capabilities::glyphs` is now true. One glyph drawn in three
  colours rasterizes once; text matches its own outlines filled as paths
  within 2 codes (float rounding); bypassing the cache changes no byte; a
  steady-state text frame allocates nothing. Two golden images, at 1× and
  2×. Exact cache keys and no eviction yet: T4.3 adds the budget. Runs with
  synthetic bold or slant are skipped until T4.5.
- **Glyph outlines from `otf-fonts` (T4.1, D-91).** The raster crate takes
  fonts as `otf_fonts_core::Font`s, lent per render through a `FontRegistry`
  keyed by the scene's `FontRef`, as images are; it re-exports
  `otf_fonts_core`. `GlyphOutlines` resolves a font at a run's variation
  values (D-90) and draws unhinted outlines in design units into a
  `PathBuilder` through the caller's transform; `glyph_transform` gives the
  usual one (size per em, y flipped). Too many or non-finite variation values
  are errors; a glyph the font has no outline for draws nothing. Every glyph
  of a TrueType, a CFF and a CFF2 test font matches `otf-fonts` exactly, with
  and without variations; damaged fonts are fuzzed; steady-state extraction
  allocates nothing. Three small OFL test fonts are in
  `otf-2d-engine-testing/fonts/`. New dependency: `otf-fonts-core` 0.3, which
  brings Fontations (`read-fonts`, `skrifa`) and their small dependencies.
- **The M3 gate: resvg's SVG test suite (D-88).** 761 files from resvg
  v0.51.0 — shapes, painting, gradients, structure and clip paths, everything
  that uses only M3 features — in `otf-2d-engine-cpu/tests/svg/`, with
  resvg's MIT licence. `usvg` parses each once; resvg renders the reference
  and a test-only converter builds our `Scene` from the same tree, so only
  rasterization is compared, through both the `U8` and `F32` pipelines.
  `manifest.txt` records each file's outcome: 690 pass, 44 differ only in
  colour by design (linear-light compositing, D-31; premultiplied stops,
  D-71), 3 are rendered but not compared (coincident hairlines, where the
  references model coverage differently), 24 use features outside M3. Any
  change of outcome fails the test. `resvg` is a dev-dependency only.
- **The `f32` pipeline and `Pipeline::Auto` (T3.8, D-87).** Renders in
  linear light with `f32` from paint to pixel: into the new
  `PixelFormat::Rgba32FPremul` target (premultiplied, extended sRGB,
  unclamped, so Display P3 and Rec.2020 colours keep their gamut), or into an
  8-bit target through a float working buffer encoded once at the end.
  Layers, gradients and images all run in `f32`. `Pipeline::Auto` picks
  `F32` for a float target or any wide-gamut colour, and `U8` otherwise;
  `RenderStats::pipeline` says which ran, and `Capabilities::f32_pipeline` is
  now true. `U8` into a float target is the new
  `RenderError::PipelineTarget`; a float pixmap drawn as an image is
  `ImageError::FloatFormat`. `Pixmap::pixel_f32` reads a float pixel. Every
  golden render is checked against the `f32` pipeline: across the corpus they
  agree within 1 code per channel. Threads and kernel choice change no bit,
  and a steady-state frame allocates nothing.

- **`otf-2d-engine-draw`, the stateless drawing API — DA.1 core (Doc 05,
  TF.1).** A `Drawing` is plain data — size, background and steps (`Rect` with
  corner radii, `Ellipse`, `Line`, `Path`, `Group` with transform, opacity and
  clip) — styled with colour and gradient fills, strokes, opacity and
  transforms. `build` checks every field before encoding anything and names
  the one at fault (`steps[3].style.opacity: must be between 0 and 1`);
  `Limits` bound steps, nesting, path commands and stops. A drawing renders
  byte-identical to the scene built by hand with `SceneBuilder`; six golden
  cases; a property test feeds random drawings, `NaN`s and infinities
  included, and nothing panics. Unpublished (D-78). Not yet: images (DA.2),
  SVG path strings and CSS colours (waiting on DQ-1, DQ-2), text (DA.4).
- **Print colours, overprint and tags in drawings** (requests from the PDF
  project). Fills and gradient stops take an `Ink` — RGB, CMYK or a named
  spot colour — carried to vector writers as given; `Style::overprint` sets
  per-draw overprint; a `Group` takes a `Tag` (role, ID, alt text, language)
  for tagged PDF and SVG IDs. `Stroke::new` now uses SVG's miter joins, as
  the scene's `StrokeStyle::new` does; three goldens re-recorded for their
  square corners. Doc 05 lists PDF as a consumer, requires
  per-glyph clusters for text boxes, and ties scene and draw releases
  together.
- **Image steps in drawings (DA.2).** `Step::Image` places an image from the
  caller's registry in a box, fitted as CSS `object-fit` fits it — `Fill`,
  `Contain`, `Cover` or `None`, centred — with rounded corners, opacity,
  nearest or bilinear sampling, and a tag for alt text. `build` and `check`
  take `Resources`, which reports each image's size; a missing or empty image
  is a build error naming the step. Clipped only when the fit overflows or the
  corners are rounded. Two golden cases; every fit renders identically to the
  CSS rules written out by hand.
- **SVG path data and CSS colours in drawings (Doc 05 DQ-1, DQ-2).**
  `PathData::Svg` takes a path as SVG writes it — every command, relative
  and absolute, implicit repeats, compact numbers and arcs — checked with the
  drawing, a syntax error naming the field and the byte. `parse_color` reads
  CSS colours: hex, `rgb()`, `hsl()`, the named colours, `transparent` and
  `device-cmyk()` for print. Both are public for the Canvas adapter to reuse.
  Every spelling of a colour or path gives exactly the longhand value;
  property tests feed arbitrary strings to both, and nothing panics.
- **Layers with group opacity (T3.7, D-86).** A layer with alpha below 1
  is drawn into a buffer sized to its own bounds — never the surface — and
  composited down when it closes, so the group fades as one: overlapping
  draws inside it do not show through each other, and nested opacities
  multiply. A layer at full opacity needs no buffer and draws straight
  through, so clips cost what they did and no existing golden moved; a layer
  faded to nothing is skipped with everything inside. Buffers are kept per
  nesting depth across frames, so a steady-state frame still allocates
  nothing. `RenderStats::layers_composited` counts the buffered layers, and
  `capabilities().layers` is true. Six golden cases; tests for exact bytes,
  the allocation of a small layer on a 4K surface (2.9 KB in the whole first
  frame), the buffer's origin, damage, threads and kernels.
- **Images (T3.6, D-85).** The CPU backend draws `draw_image` and fills and
  strokes with `Paint::Image`, nearest or bilinear, sampled per pixel inside
  the fine loop with no intermediate buffer. The caller lends decoded pixels
  through `RenderParams::images`, an `ImageSource` that maps each `ImageRef`
  to an `ImageView` (a slice, array or `Vec` of views is a registry by
  index); views use the target's own convention, so `Pixmap::as_image` draws
  a render back unchanged. Bilinear filters the stored bytes, as gradients
  interpolate, and composites in linear light. An image draw covers exactly
  its rectangle with an antialiased edge; an image paint is transparent
  beyond the image. Every image the scene uses is checked before anything is
  drawn: a missing one is `RenderError::MissingImage`, a malformed one
  `RenderError::InvalidImage`, and the target is left untouched.
  `SceneBuilder::intern_transform` names an image paint's placement, and
  `capabilities().images` is now true. Fifteen golden cases, exact
  reproduction at identity and whole-pixel offsets in both byte orders, a
  `tiny-skia` reference check (edges within D-40's coverage tolerance,
  interiors within 2 codes; measured 1), thread and kernel identity, a
  zero-allocation steady state, property tests over extreme transforms, and
  an `image` benchmark group.
- **A showcase illustration, drawn by the engine.** `docs/images/showcase.png`
  is the README hero: a dusk landscape made from one immutable scene, using
  linear and radial gradients, dashed strokes, a rectangular clip and
  translucent colours composited in linear light. Regenerate it with
  `cargo run --release -p otf-2d-engine-cpu --example showcase`; the source is
  `otf-2d-engine-cpu/examples/showcase.rs`, and its test checks that the scene
  is deterministic, draws everything and builds no clip mask.
- **The scene byte format is pinned byte for byte.** `tests/byte_format.rs`
  serialises a scene that fills all 22 buffers and compares it with a
  recorded fixture, so an encoding change cannot pass just because reading
  and writing changed together. Re-record with `OTF_BLESS_FORMAT=1`, only
  alongside a `VERSION` bump.
- **Completion checks for T3.6 (images), and how images are sampled** (D-85).
  The plan now lists what finishes the task: golden cases for nearest and
  bilinear sampling, exact reproduction at identity, a `tiny-skia` reference
  check, no allocation in steady state, errors rather than panics on bad
  images, and a benchmark. D-85 settles the open points: callers lend
  premultiplied 8-bit sRGB pixels through `RenderParams::images`, bilinear
  filters the gamma-encoded bytes (as gradients do), the image covers exactly
  its own rectangle, and a missing or malformed image is a `RenderError`
  before anything is drawn.

### Removed

- **The empty `otf-2d-engine-text` crate (TF.0).** Shaping, bidi and font
  fallback come from `otf-fonts` (D-59); the placeholder crate held no code
  and was never published. The workspace and the invariant checks no longer
  name it.
- **Image decoding from the roadmap** (D-84). It belongs to `otf-pixels`,
  which already decodes every format the engine would meet; the engine draws
  pixels the caller has decoded.
- **`no_std` support and the `libm` dependency** (D-83). Every crate now uses
  `std`: each consumer in the organisation runs on an operating system, and
  `wasm32` has `std` too. The `std` and `libm` features are gone, geometry and
  colour call `f64`'s maths directly, the rasterizer's `math` module is a thin
  set of free functions over it, and the `no_std` CI job and task are removed,
  and the plan no longer lists `no_std` targets as future work.
  Pixels, statistics and the 407 tests are unchanged.
- **`rustc-hash`** (D-83). `Scene::content_hash` uses our own FxHash
  (`hash.rs`, rustc's original word mix), with tests for determinism, order,
  tail lengths and that every input bit reaches the output. The `cache` crate
  declared the dependency but never used it.
- **`smallvec`** (D-83). `Dash::pattern` is now our own `DashPattern`:
  inline up to four lengths, a `Vec` beyond, read as a slice — so a
  third-party type no longer sits in the public API, and the common two- and
  four-length patterns still allocate nothing (tested). The raster crate
  declared `smallvec` and never used it.
- **`bytemuck`** (D-83). Records are encoded field by field in their
  in-memory order by a small `codec` module, in safe code. The bytes are
  unchanged — the byte-format fixture matches, and `content_hash` gives the
  same values — and every shipped crate now has no third-party dependency at
  all, build-time included.

### Fixed

- **`otf-2d-engine-draw` publishes without `-cpu` on crates.io.** Its
  dev-dependency on `-cpu` inherited the workspace version, so it stayed in
  the published manifest and crates.io had to hold `-cpu` first; the release
  tool orders by normal dependencies and reached draw right after scene, so
  the first 0.2.0 run stopped there, before raster, cache, cpu and draw. The
  dev-dependency is now path-only, which cargo drops on publish.
- **A raised `Limits::depth` no longer lets `build` fail halfway.** With
  `depth` above 256, deeply nested faded, clipped or tagged groups passed
  validation, then the scene refused the 257th layer or tag after earlier
  steps had been encoded, leaving a partly built scene. `check` now caps
  nesting at the new `Limits::MAX_DEPTH` (255: the scene's `MAX_LAYER_DEPTH`
  and `MAX_TAG_DEPTH`, less one for a step's own layer and tag) and reports
  `TooDeep` with that limit. Tests build the worst case — every group faded,
  clipped and tagged around a faded, clipped, tagged image — at exactly 255
  and refuse it at 256 with the scene untouched.
- **An empty content tag was refused after part of the drawing was encoded.**
  A tag whose role or ID was `Some("")` passed drawing validation but
  `SceneBuilder` treats it as unnamed, so `build` could return an error with
  earlier steps already in the scene. Validation now requires a non-empty
  role or ID, matching `ContentTag::is_named`. Found by the mostly-valid
  drawing fuzz profile.
- **The CSS colour parser panicked** on a component starting with a
  multi-byte character, such as `(ኲ®)`: it sliced the string four bytes on
  to look for `none`, inside the character. It compares bytes now, and the
  string is an error. Found by the parser's property test.
- **Curves with a vanishing control leg** — a control point within a hair of
  its end point — flattened into an S-curve pixels wide instead of the
  straight line they are; flat pieces are now their chords (D-89, found by
  resvg's `line-as-curve` and `control-points-clamping` tests).
- **Cusps and thin loops**: a flat piece that runs past an end and back is
  halved until it runs one way, and a curve made only of flat pieces keeps
  them all instead of collapsing to one line (D-89).
- **A dash ending exactly at the start of a closed subpath** now runs on into
  the first dash, joined, instead of stopping capped there (resvg's
  `stroke-dasharray/n-0`).
- **Shapes cut by a clip rectangle on a slant lost area.** Clipping a
  segment to the surface, a rect clip or a path clip's mask rectangle
  clamped each end's `x` to the sides, so a segment crossing a side partway
  along became a different line, and the part inside drew on it: a diamond
  running off the surface came out 12% short. `clip_segment` now cuts the
  segment where it crosses each side and folds only the parts beyond, so the
  part inside keeps its true line. Three tests check exact areas against the
  geometry, and nested path clips against their intersection sampled 64 times
  per pixel. The `clip_nested_four_deep` golden is re-recorded: against that
  sampled intersection the old reference was off by 193 pixels of coverage
  in total, whole pixels at a time; the new one by 8, within the sampling.
- The crate READMEs linked `LICENSE` relatively, which breaks on crates.io;
  the links are absolute now. The repository URL in `Cargo.toml` and the
  crate docs uses the organisation's canonical spelling, `Open-Tech-Foundation`.

### Changed

- **The release workflow runs `release` 0.45.0** (`release upgrade`), which
  leaves a path-only dev-dependency without a version when publishing. 0.44.0
  gave draw's dev-dependency on `-cpu` a version again on the runner, so draw,
  ordered before cpu, still failed after the manifest fix.
- **D-78 amended: the renderer and the drawing API are published at 0.x.**
  `otf-2d-engine-raster`, `-cache`, `-cpu` and `-draw` join geom, color and
  scene on crates.io, because Typeset and PDF need them. 0.x carries no
  stability promise, and Doc 02 §8 still binds only at 1.0.
  `otf-2d-engine-testing`, `-bench` and the `otf-2d-engine` facade stay
  unpublished. New task TP.2 in Doc 04; Doc 02 §8, Doc 05 and the README
  say so.
- **otf-fonts-core 0.5.** Moves from 0.3; nothing here changes. 0.4 added
  the colour-glyph data (`COLR`/`CPAL`) that T4.4 paints; 0.5 changes only
  `otf-fonts-bundled`, which this workspace does not use.
- **`RenderError` is no longer `Copy`:** `InvalidFont` carries the font's
  error, which can include a message from `otf-fonts`.
- **Docs: what a glyph run's variation coordinates mean (D-90).** One value
  per axis in the font's `fvar` order, in user-space units (`wght` 700), not
  normalised; missing axes take their defaults, and a consumer that knows
  the font refuses more values than axes. Written into the
  `intern_variations` rustdoc and Doc 02, as the PDF project asked.
- **Flattened chords straddle the curve (D-89).** Chords used to lie inside
  every curve, so filled curves came out a little small all round — edge
  pixels about 26 codes light on average at the default tolerance. Interior
  vertices now move outward by two thirds of the chords' sagitta, read from
  the spiral's curvature without evaluating it again; the error is
  roughly halved, of either sign, at the same segment count, and the worst
  deviation still keeps to the tolerance. 38 goldens re-recorded: each is
  closer to a near-exact (0.005 px) render than before.
- **Docs: the stateless drawing API is planned (Doc 05).** `otf-2d-engine-draw`
  takes a drawing as plain data — size, background, a list of steps (rect,
  ellipse, line, path, image, text box, group) — and builds one `Scene`. It
  covers the data model, validation and limits, the mapping onto
  `SceneBuilder`, how Pixels and ES-Runtime use it, and phases DA.1–DA.6;
  shapes and images can start now. TF.1 points to it.
- **CI runs `tsr` tasks, like the sibling projects, and no benchmarks**
  (D-82). `tasks.toml` holds every command — `fmt`, `clippy`, `invariants`,
  `test`, `test:doc`, `doc`, `package`, `no_std`, `msrv`, `cross`,
  `test:exhaustive`, `bench`, `bench:bless` — and `tsr ci` is what a pull
  request must pass. The workflow has the siblings' jobs — test, lint (fmt,
  clippy, invariants), docs, MSRV — plus `no_std`, which Doc 02 §1 requires
  and nothing else checks. `cross`, `package`, `test:exhaustive` and `bench`
  are local tasks. The benchmark job is
  gone: it compared a shared runner against a baseline recorded on another
  machine. Benchmarks are a local gate before each commit that can change
  speed. `ci/check.sh` is replaced by the task file; `ci/invariants.sh` stays,
  run by `tsr invariants`.
- Helper scripts live in `scripts/`, as in the sibling projects:
  `ci/invariants.sh` is now `scripts/check-invariants.sh`, and
  `scripts/check-package-readmes.sh` (`tsr readmes`, in `tsr ci` and the lint
  job) checks that every published crate ships a README with no relative
  links, which break on crates.io.

- The root README is rewritten in the sibling projects' layout: what the
  engine is for, a runnable example (a doctest in `otf-2d-engine-cpu`), how it
  compares with tiny-skia and vello_cpu, honest speed numbers, what it draws
  today, the crates and which are on crates.io, the design and the docs.

## [0.1.0] - 2026-12-02

### Added

- **Plan:** overprint is carried per draw as `DrawOptions::overprint` and
  ignored by rasterizers (D-76, TV.7; Q-11 now covers only simulating it).
  TV.1, TV.2 and TV.6–TV.8 move ahead of T3.6, since they change the scene
  format (D-77). New TP.1 publishes `-geom`, `-color` and `-scene` at 0.1.0
  once TV.8 lands, released by the maintainer (D-78).

- **T0.1** — Cargo workspace skeleton with the crate layout from Doc 02 §1:
  `otf-2d-engine-geom`, `-color`, `-scene`, `-raster`, `-cpu`, `-cache`,
  `-text`, and the `otf-2d-engine` facade. Dependency edges enforce the rules
  in Doc 02 §1: `-scene` sees only `-geom` and `-color`, `-raster` never sees
  `-cache`, and `-text` is a leaf. `-geom`, `-color` and `-scene` are `no_std`.
  Licence pinned to Apache-2.0, closing Q-06.
- **T0.2** — `ci/check.sh`, the single gate that must exit 0 on every commit:
  `cargo fmt --check`, clippy with `-D warnings`, workspace build and test,
  rustdoc with `-D warnings`, a real `no_std` build of `-geom`/`-color`/`-scene`
  against `thumbv7em-none-eabi`, an aarch64 cross-check, an MSRV check against
  the `rust-version` in `Cargo.toml`, and `ci/invariants.sh`. The latter greps
  for violations of the hard invariants in `AGENTS.md` (I-1 through I-4, plus
  the supersampling, polyline and fixed-point gates); opt-outs require a
  `// ci-allow:` marker. A GitHub Actions matrix runs it on x86-64 and aarch64.
- **T0.3** — Golden-image harness in the test-only `otf-2d-engine-testing`
  crate. Each case renders twice, with `bypass_caches` false and true, and the
  two must be byte-equal before the reference is even consulted, so an I-6
  violation is never misreported as a rasterizer bug. Comparison against the
  stored reference PNG is exact; on failure the harness writes actual,
  expected and a magenta diff overlay to `target/golden-failures/`.
  `OTF_BLESS=1` rewrites references and prints a banner restating that
  `AGENTS.md` requires a written justification for doing so. Harness
  self-tests cover every failure mode, including a deliberately corrupted
  one-pixel fixture, so the proof that it fails loudly is permanent rather
  than a one-off manual check. The corpus is registered explicitly in
  `tests/golden.rs` and is currently empty and passing.
- **T0.4** — Criterion-based benchmark harness in `otf-2d-engine-bench`.
  `cargo bench` runs the corpus, folds Criterion's mean estimates plus the
  per-stage timings from `RenderStats` into `target/bench-results.json`, and
  compares it against the tracked `benchmarks/baseline.json`. A slowdown past
  `OTF_BENCH_THRESHOLD` (default 5%) exits non-zero, as does a benchmark that
  silently stopped being measured; a new benchmark is reported but does not
  fail. `OTF_BLESS_BENCH=1` re-records the baseline behind the same
  justify-it-in-the-commit banner the golden harness uses. The corpus is
  currently empty and the run emits the JSON, which is the T0.4 gate.
  `ci/check.sh` gained a `bench` step so this runs on every commit.
- **T1.1** — `otf-2d-engine-geom`: `Point`, `Vec2`, `Size`, `Rect`,
  `RectRadii`, `Affine`, `PathEl`, `PathSeg`, `PathVerb`, `Path` and
  `PathBuilder`. `f64` throughout the public surface per Doc 02 §3. `Affine`
  is the SVG/PostScript `[a b c d e f]` layout with `then` reading in the
  order points travel; `max_scale` is the largest singular value in closed
  form, which is what stage 3 will derive its tolerance from. Paths are
  structure-of-arrays verb and point buffers, and arcs, ellipses and circles
  become cubics in `PathBuilder`, so the IR carries exactly three curve types.
  `rect` and `rounded_rect` are recognised primitives that tag the path with a
  `PathShape` for the stage 4 fast path; radii are clamped CSS-style so a
  rounded rect's bounds are exactly the rect it was built from. Builds
  `no_std` with `libm`.
- **T1.2** — `otf-2d-engine-color`: `Color` as linear-light premultiplied
  `f32` carrying its own `ColorSpace`, per Doc 01 §7. sRGB transfer functions
  in analytic and 8-bit table form, the table being what makes
  `srgb8 -> linear -> srgb8` exact for all 256³ colours (exhaustive test,
  `#[ignore]`d and run nightly). Out-of-range components are mirrored rather
  than clamped, so wide-gamut conversions keep the information an HDR target
  can use. `ColorSpace` conversion goes through CIE XYZ D65 with `from_xyz`
  inverted from `to_xyz` rather than transcribed. `BlendMode` is
  `#[non_exhaustive]` with only the `SrcOver` v1 supports, so M6 can add the
  Porter-Duff set without a breaking change. Builds `no_std` with `libm`.
- **T1.3** — `otf-2d-engine-scene`: the scene arena from Doc 02 §2. Fifteen
  structure-of-arrays buffers joined by `u32` handles and no pointers (I-2),
  no interior mutability (I-1), and `Send + Sync` proved with
  `static_assertions` rather than by running it on a thread. `reset` clears
  every buffer while retaining its allocation and preserves the `SceneUnit`,
  which is a property of the surface and not of the frame; a 1000-draw scene
  re-encoded after `reset` performs zero allocations and zero reallocations,
  measured by a counting global allocator now living in
  `otf-2d-engine-testing`. `NodeId`, `NodeHash` and the `node_descs` buffer
  are written from here but unread until the node cache in M6 (Doc 03 §9) —
  they cannot be retrofitted without changing the layout. Public value types
  (`Paint`, `StrokeStyle`, `Dash`, `Glyph`, `GlyphOptions`, `FillRule`,
  `Extend`, `Sampling`, `Join`, `Cap`, `Hinting`) accompany the `#[repr(C)]`
  `Pod` records they encode into, whose sizes are pinned by test.
  `content_hash` folds every buffer and the unit through `FxHasher` in one
  pass. `to_bytes`/`from_bytes` serialise the arena as a header plus one
  `memcpy` per buffer; the round trip preserves `content_hash` exactly.
  Decoding is total: the header carries a format version, an endianness
  sentinel and a record-layout fingerprint, and every handle in the payload is
  bounds-checked, so a corrupted cache entry produces a `SceneDecodeError`
  rather than a scene that faults in stage 2. Property tests corrupt, truncate
  and forge bytes to hold that line. Decided D-21 (`Scene` stores coordinates
  as `f64`; stage 2 narrows) and D-22 (the arena carries `path_verbs`,
  `strokes`, `dash_data` and `variations` beyond the Doc 02 §2 sketch),
  resolving a contradiction between Doc 02 §2 and §3. Closed Q-02 (AVX2,
  runtime-dispatched, scalar fallback) and Q-08 (wasm is not a v1 target).
- **T1.4** — `SceneBuilder` and encode-time validation, Doc 02 §5. `fill`,
  `stroke`, `draw_glyphs`, `draw_image`, `push_layer`/`pop_layer`,
  `push_node`/`reuse_node`, plus `intern_stops` and `intern_variations` for the
  runs gradients and variable fonts name by handle. No `save`, no `restore`, no
  current point, no current paint: every call carries everything it needs
  (I-3). The builder holds a fixed-size layer stack rather than a `Vec`, so
  encoding a frame allocates nothing (I-9) — tested through the public API, not
  just the raw encoder. Every `EncodeError` variant is reachable and has a test
  asserting that specific error. Two structural guarantees back I-8 beyond the
  per-argument checks: dropping a builder closes any layers left open, and
  `NodeScope` derefs to the builder so an unbalanced node cannot be written.
  The fuzz target drives random sequences of builder calls, including handles
  that name nothing and coordinates that are `NaN` or infinite, and asserts
  that nothing panics and that the resulting scene passes full structural
  validation — across `reset` boundaries too. `reuse_node` returns false until
  the node cache lands in M6, so consumers can write the cache-aware shape now.
  Decided D-23 (`StopsRef`/`VariationsRef` index run tables so a handle carries
  its own length), D-24 (`NodeScope` derefs to the builder, resolving a
  borrow-check contradiction in Doc 03 §3's sketch) and D-25 (a dropped builder
  closes open layers).
- **T1.5** — Stage 2 resolve, Doc 01 §4. `Resolver` turns a `Scene` into a
  `ResolvedScene`: a flat, ordered draw list with absolute transforms,
  collapsed clips, layer extents and off-target draws removed. There is no tree
  in the output and the type system says so — every record is `Copy`, and a
  recursive field would need heap indirection, which is not. Layer nesting
  survives only as order, exactly as the tag stream expresses it. Rectangular
  clips collapse into a single rect, which is nearly all UI clipping; anything
  else becomes a mask in a flat list, and each clip owns a contiguous copy of
  its masks so siblings cannot pick up each other's. Output is
  resolution-independent: stage 2 never touches path geometry, only its
  bounding boxes, so curves reach the vector seam as curves — enforced by a new
  `ci/invariants.sh` gate that fails if `resolve.rs` ever mentions flattening or
  a tolerance. Culling is disableable per P5, and a property test asserts it
  removes exactly the draws that cannot touch the visible region. Stroke bounds
  account for join and cap outset, so a fat stroke whose path lies off-screen
  still survives. A steady-state resolve allocates nothing. Stage 2 is total: a
  hand-built scene with unbalanced layers still resolves to a balanced list.
  Decided D-26 (stage 2 lives in `-scene`, since vector backends must not
  depend on the rasterizer), D-27 (`Resolver` owns the buffers,
  `ResolvedScene<'a>` borrows) and D-28 (glyph runs and images are not culled
  until their extents are knowable).
- The arena layout is frozen at the M1 gate, pinned by a test asserting the
  serialised buffer order, alongside the existing record-size assertions.
- **T2.1** — Stage 4 binning in `otf-2d-engine-raster`. `Binner` assigns
  device-space `Segment`s to every tile they touch, sparsely: storage is
  proportional to covered area, and binning the same geometry into a 4096×
  larger surface allocates nothing extra. Assignment is per crossing, not per
  bounding-box cell — a 45° diagonal lands in the two tiles it passes through
  rather than the four its bbox covers — because bands are half-open, so an
  extent ending exactly on a boundary does not reach into the next tile.
  Segments within a tile are deterministically ordered: assignments are packed
  into `(tile, segment)` `u64` keys and sorted, which is a total order rather
  than an artefact of iteration, and 1000 repeat runs are asserted identical.
  Tile geometry is a runtime parameter (Q-01), defaulting to 256×4 and tested
  at four configurations. Segments become `f32` here — device space is bounded
  by the surface, so the range buys nothing and costs half the SIMD lanes. A
  steady-state bin allocates nothing, and `otf-2d-engine-raster` now builds
  `no_std` and is part of the CI no_std matrix.
- **T2.2** — Stage 5 strip generation. `Striper` turns binned segments into
  sparse strips: per-pixel alpha where coverage varies, constant per-row alpha
  where it does not. Antialiasing is analytic — exact signed area accumulated
  from the geometry, distributed with the closed-form method Levien's `font-rs`
  popularised — so the tests assert an exact area rather than a tolerance band:
  an axis-aligned rect, a 45° triangle and a 45° diamond all integrate to their
  analytic area, and a pixel-aligned rect to its area with no error at all. A
  full-surface opaque rect produces solid runs and no per-pixel coverage; an
  antialiased one costs exactly two alpha columns per band, so alpha storage
  tracks the perimeter and not the area across a 64× area range. Away from any
  edge the running sum is the winding number, which is what makes a solid
  interior free. Both fill rules are implemented and tested against each other
  on overlapping and reversed subpaths. Shapes extending past the surface edge
  still fill: segments left of the surface clamp into column 0 rather than
  being dropped, because they carry winding onto it. Tile geometry does not
  change the pixels, which is what makes it safe to benchmark. A steady-state
  pass allocates nothing. Decided D-29 (coverage is `u8`) and D-30 (a constant
  span needs eight identical columns to be worth emitting).
- **T2.3 + T2.4** — Stage 6 fine rasterization, scalar and AVX2, landing
  together as Doc 01 R1 requires. Strips and a solid paint in, pixels out, into
  a borrowed strided `TargetMut` in `Rgba8Premul` or `Bgra8Premul`. The blend
  is source-over in linear light: the u8 pipeline decodes each destination
  byte, composites, and re-encodes, because compositing sRGB bytes directly is
  nowhere near the `f32` model the spec makes authoritative — half-covered
  black over white is 128 that way and 188 this way. A test asserts the u8
  result stays within one code of an `f32` linear reference across five paints,
  six backgrounds and all 256 coverages.
  Bit-identity between the two kernels is structural rather than measured: the
  blend is entirely integer fixed point with every transfer function a table
  lookup, so there is no float rounding, no reciprocal estimate and no FMA
  contraction to diverge. The AVX2 kernel performs the same operations in the
  same order on eight pixels at once and reads the same tables. The sweep is
  exhaustive — 256 destination bytes × 256 coverages × seven paints × two
  formats — which catches a one-ULP change to the rounding constant that a
  sampled sweep walks straight past; whole-scene renders are compared too. A
  new invariant gate keeps FMA and `rcp`/`rsqrt` out of the crate.
  Dispatch is runtime and per render: `Simd::detect` picks the best the CPU
  supports, and asking for a path the machine cannot run resolves to scalar
  rather than faulting. Full coverage by an opaque paint stores the paint bytes
  without touching a transfer function at all, which is the case a large fill
  spends its time in. Decided D-31 (linear-light blending in the u8 path), D-32
  (a target byte is the encoding of the premultiplied linear value) and D-33
  (the blend is integer, so I-5 is structural).
- **T2.5** — Threaded dispatch. `ThreadPool` is a caller-supplied trait; the
  engine still spawns nothing (I-4, D-16). It hands the pool the target buffer
  and a chunk size rather than an index range, because that is the only shape
  that gives a worker exclusive access to part of the target without a
  per-frame allocation or unsafe aliasing — and it is exactly what a `rayon`
  `par_chunks_mut` adapter wants. Chunks are bands: runs of whole scanlines,
  each written by one worker, so bit equality across thread counts is
  structural rather than tested into existence. Verified anyway at 1, 2, 4 and
  8 threads on both kernels, at ten surface heights that cut the last band
  short, against a pool that runs chunks in reverse, and against one that
  asserts the chunks tile the buffer exactly. `threads: None` never reaches a
  pool at all. Decided D-34 and D-35.

### Fixed

- `PathBuilder::rounded_rect` promised control bounds exactly equal to its
  rect, but built its corners through sin and cos and missed an edge by an
  ulp (10.499999999999998 for 10.5), so a path rebuilt from its recognised
  shape came out different — the TV.2 round trip over the golden corpus
  found it. Each corner is now one cubic written against the rect's edges,
  with the same `(4/3)·tan(π/8)` handle. Every golden is unchanged. The
  bounds tests, which allowed a 1e-9 slack, are now exact, and a new
  property checks that each corner is still a quarter circle with tangent
  handles.

- The `min_scale` property test computed its reference as
  `√((trace − disc)/2)`, which cancels catastrophically for nearly singular
  matrices; a random case found it 9e-9 off where the engine was right to
  5e-14. The reference is now `|det| / σ_max`; the tolerance is unchanged
  and the case is saved as a proptest regression.

- Stage 6 collapses a constant-coverage span wider than 96 pixels into a
  byte-to-byte map, so the transfer functions leave the per-pixel loop
  entirely. Both kernels take this branch and build the same map, so it is a
  change of work and not of answer. On a Skylake-class core a full-HD
  translucent fill went from 3.24 to 2.98 ns/pixel scalar, and the AVX2 path —
  which had been 2.4× *slower* than scalar on that case, because it is
  gather-bound and `vpgatherdd` is no faster than scalar loads — now matches it
  exactly. The per-pixel-coverage path is still 9.19 vs 4.93 ns/pixel in AVX2's
  disfavour; it is O(perimeter) rather than O(area), so the net effect of
  selecting AVX2 is neutral to positive, and the measurements are recorded in
  D-36 and D-37 rather than left to be rediscovered.

### Added

- **T2.6** — Solid fills end to end. `otf-2d-engine-cpu` gains `Pixmap`,
  `RenderParams`, `RenderStats`, `RenderError` and `CpuRenderer`, which
  assembles stages 2 through 6 and holds every stage's workspace for reuse.
  `otf-2d-engine-raster` gains stage 3: a uniform-step subdivision flattener,
  explicitly the M2 stopgap that T3.1 measures Euler-spiral flattening against
  and then deletes (D-39). Rectangular clipping is done by clipping the
  segments rather than masking pixels — clamping `x` and truncating `y`
  preserves winding exactly, so a clip's own edges antialias for free and
  stage 6 needs no notion of clipping (D-38).
  **29 golden cases** cover aligned and fractional geometry, sub-pixel slivers,
  diagonals, cubics and quadratics, both fill rules on self-intersecting and
  reversed outlines, rotation, scale and shear, rectangular and nested clips,
  and shapes running off every edge. They were blessed on evidence: 19 analytic
  tests check the render against facts worked out on paper — a circle against
  πr², a triangle against the shoelace area, a half-pixel rect's edges against
  0.5 coverage, an annulus against its hole — and a convergence test shows the
  flattener closing on the true area as the tolerance tightens.
  A **reference comparison against `tiny-skia`** converts both renders back to
  coverage before comparing, because `tiny-skia` composites in sRGB byte space
  and 2D-Engine in linear light (D-40). Mean coverage difference is 0.00006 for
  a rect, 0.00043 for a triangle, 0.00078 for a circle and 0.00079/0.00106 for
  a star under each fill rule; covered areas agree within 0.35%. At a tight
  flattening tolerance our circle lands on πr² more closely than `tiny-skia`
  does, which is what integrating coverage rather than supersampling it buys.
  The **`fill` benchmark group** is registered and the baseline recorded:
  `solid_rect_1080p` 2.11 ms, `rounded_rects_1080p` 37.8 ms (960 shapes),
  `circles_1080p` 60.2 ms (256 circles).
- Stage 6 dispatches only the bands its strips reach, rather than every band of
  the surface for every draw. 960 small rounded rects at 1080p went from
  41.2 ms to 37.8 ms (D-41).

- **T3.1** — Stage 3 is now Euler-spiral flattening, replacing the M2
  uniform-step stopgap (D-39). `otf-2d-engine-raster::euler` carries the
  mathematics: the Euler integral `I(k0,k1) = ∫exp(i(k0u + k1u²/2))du` over
  `u ∈ [-½,½]` is a power series whose rational coefficients are computed
  exactly at compile time by a `const fn`, with the truncation order chosen per
  call from the segment's total turn (D-42). A spiral whose curvature does not
  change is a circular arc, and there the whole table collapses to
  `sin(k0/2)/(k0/2)` — one Horner pass down a single column, four times faster
  than walking the series, and it is the case most of a path is made of (D-51).
  The geometric-Hermite fit takes `k0 = θ0 + θ1` exactly and solves
  `dθ/2 - k1/8 + arg I = 0` for `k1` by **reverting that equation into its own
  series** rather than searching: `k1 = a₁(k0²)·T + a₃(k0²)·T³ + a₅(k0²)·T⁵`
  with `T = dθ/2`, every coefficient an exact rational from the same expansion
  (D-48). It lands within `1e-5` of the root, and its derivative — free, being
  the same series — gives the one Newton step that takes it the rest of the way.
  Chords are then placed by a closed-form **segment-density** integral rather
  than by subdivision: `D(u) = max(A√|k|, B|k|, C)` with `A = √(L/8·tol)`,
  `B = 1/MAX_TURN` and `C = ∛(L|k1|/125·tol)` — an error term, a turn cap so a
  tight arc never gets a chord that swings too far, and a curvature-variation
  term for a spiral whose curvature changes fast enough that the local error
  model would under-count (D-44). Both the integral and its inverse are closed
  form, so a path is one walk with one rounding.
  `flatten.rs` drives it. A cubic is first split at the roots of
  `cross(C', C'')`, so an inflection or cusp lands on a piece boundary instead
  of inside a spiral that cannot represent it (D-43). Each piece is fitted by
  halving with step-back-up, and how far a spiral strays from its cubic is read
  as a **graph over their shared chord**: both curves run one way along it, so
  the point to compare against is the one directly across, found by two Newton
  steps on a scalar (D-45). Where that assumption fails — a piece that doubles
  back over its own chord, which can loop out and return while every sample
  reads clean — the reading is refused outright and the piece halved (D-49).
  A fit that spends more than a tenth of the tolerance is **not** split on that
  ground alone: what a split is worth is a number this stage can read, since
  the density integral *is* the segment count, so it is priced instead
  (D-50). A quarter of a large circle is the case that makes it matter — no
  spiral matches that cubic to a tenth of a pixel, because the cubic is not
  a circular arc and the gap grows with the radius — and pricing the split
  rather than assuming it takes that scene's flattening from 5.2 ms to 1.0 ms.
  Finally, the placement is **measured rather than budgeted for**: the density
  is a sagitta model, short by up to a tenth on one spiral and without limit
  across several, so instead of holding a fixed share of the tolerance back on
  every curve, `chord_deviation` reads what the chords actually did and a run
  that misses is cut more finely (D-46). Inside a single spiral the curvature
  is monotone, so only the two end chords need reading.
  Flattening happens in local space against `tolerance / transform.max_scale()`
  and the points are transformed at emit, so a scaled path costs what its
  device-space size asks for and a rotation changes the segment count not at
  all. Both are asserted.
  **Measured against the recursive-subdivision reference** over 400 random
  cubics: **9235 segments against 10895**, 15.2% fewer, with recursive
  subdivision ahead on 89 of the 400 individual curves. The reference
  implementation is kept as test-only code rather than deleted, because it is
  what that comparison is against (D-47).
  Eleven integration tests cover deviation against the tolerance under dense
  sampling, transform scale and rotation, degenerate curves and degenerate
  transforms, quadratic/cubic equivalence, a circle's segment count against
  what its geometry asks for, and cursor advancement for every verb. Eleven
  unit tests check the series against Simpson quadrature, the adaptive order
  against the full one, the fit against the angles it was given, endpoint
  exactness, a symmetric spiral against a circular arc, arc length against
  `chord/ch`, the density inverse and the tolerance it delivers — and three
  measure the fit-error estimate itself against densely sampled truth, over
  random Béziers, over arcs of every turn and radius, and over the doubling-back
  piece that the graph reading has to refuse.
  The **eight curved golden references were re-blessed**, with evidence: the
  rendered coverage area was measured against analytic truth for each (πr² for
  the circle, πab for the ellipse, and the Green's-theorem area of the outline
  for the Bézier shapes). Area deficits, in square pixels, M2 → T3.1, against
  the `2/3·perimeter·tolerance` bound: `quadratic_leaf` 63.0 → 24.2 (bound
  36.8), a marked improvement; `circle` 24.9 → 34.0 (bound 37.7); `ellipse`
  17.1 → 22.9 (bound 33.2); `cubic_blob` 22.0 → 27.9 (bound 34.4). The shapes
  with no analytic closed form moved by 0.005–0.023% of their area. The
  direction is what the change predicts and the tolerance permits: uniform
  subdivision over-tessellated, landing nearer the truth than it was asked to
  while paying for it in segments, and Euler-spiral flattening spends the
  tolerance it was given and no more. Every deficit stays inside the bound, and
  the 19 analytic correctness tests and the five `tiny-skia` reference
  comparisons pass unchanged.
  A `varied_curvature_1080p` benchmark case was added — 48 ribbons of 12 cubics
  each, swaying and pinching — so the corpus holds content whose curvature
  actually varies along a curve rather than only circular arcs, which circles
  and rounded corners do not. It is also where this stage is most expensive:
  **7277 segments against uniform subdivision's 10427, a 30% reduction, for a
  frame of 19.1 ms against 11.8 ms**. Curvature that varies means asymmetric
  fits and eight spirals to a cubic, and the fits are the whole difference —
  the segments saved do not pay for them on this scene, though they do on every
  other. Left as it stands and recorded here: the segment count is what T3.1 is
  measured on and what stages 4 to 6 and everything after them pay for, and a
  cheaper fit is a change to the fit, not to what it decides.
- **T3.2** — Stroke expansion. A stroke is the ground a pen covers carried
  along a path, and its edge is the path's *parallel curve* on either side,
  turned at corners and closed at the ends — so `otf-2d-engine-raster::stroke`
  builds that edge as a filled outline and hands it to the same rasterizer a
  fill uses. Not thick polylines: a quadrilateral per chord notches every bend
  by an amount the tolerance does not control, and counts its winding twice
  wherever a path crosses itself (`ci/invariants.sh` greps for the word).
  The parallel curve of an Euler spiral is an easy curve to know things about,
  and stage 3 has already fitted Euler spirals to the centre line: the offset
  keeps the tangent direction, runs its arc length at `1 − r·κ` of the centre
  line's, and has curvature `κ/(1 − r·κ)`. Curvature is linear by construction,
  so where the offset turns over is the root of a linear function rather than a
  search. Each centre-line spiral is cut there, and each piece has its own
  spiral fitted to it by the argument T3.1 uses for a cubic — match the ends
  and their tangents, read the gap as a graph over the shared chord, halve if
  it is too wide — after which the same chord placement cuts it into segments
  (D-52). Three approximations stack, and each is given its share of the
  tolerance: a quarter to the centre-line fit, whatever it measures to the
  parallel-curve fit, and the rest to the chords.
  **Past the centre of curvature the parallel curve is not an edge at all**
  (D-53). The pen has already swept that ground from the other side of the
  bend, and following the curve there leaves a hole where two windings cancel —
  a ring stroked wider than twice its own radius came out with its middle
  punched out. What is an edge instead is the corner the neighbouring pieces
  make when they run into each other, which is what the code emits in its
  place: erode a rounded rectangle by more than its corner radius and the
  corner comes back square, and this is that, in general.
  Joins are emitted at every corner on **both** sides and left to the fill rule
  (D-54): outside a bend the join is the shape the stroke has, and inside it is
  a small loop the two parallel curves have already covered. Miter, round and
  bevel are all there, with the miter falling back to a bevel past its limit —
  `1/sin(θ/2)` half-widths, as CSS and SVG define it. Caps are butt, round and
  square, and a subpath with no length is the shape its two caps enclose: a
  disc under round caps, a square under square ones, nothing under butt.
  A closed subpath becomes two contours and an open one becomes a single
  contour closed by its caps (D-55), and both are filled non-zero, which is the
  only rule that describes them — the two sides of a bend overlap, and even-odd
  would punch the overlap back out.
  Strokes are expanded in **path coordinates** and transformed on the way out,
  exactly as fills are (D-56), so a path scaled twice over is stroked twice as
  thick and one scaled unevenly is stroked by an ellipse. That is what a stroke
  is, and what SVG and CSS mean by it.
  **Sixteen raster-level tests** check the outline against what the shape is
  worth on paper — a straight line against `length × width`, square and round
  caps against what they add, a closed square against the ring around it, a
  circle against `2πrw`, the two contours of a ring against each other's
  winding, and a miter against the exact area its spike encloses. **Seven
  analytic tests** check the same through the rasterizer, including the two
  cases the fill rule exists for: a stroke doubled back along itself covers its
  width once rather than twice, and a self-crossing stroke covers the union of
  its arms rather than their sum. **Twelve golden cases** cover caps, joins,
  the miter limit, a self-intersecting pentagram, a self-crossing lemniscate,
  a stroke doubled back, a ring stroked wider than twice its radius, a curve
  running into a corner, a closed ring, dots, an uneven transform, and a stroke
  over a fill. A **proptest fuzz target** runs 3000 random paths against random
  widths, joins, caps, transforms and tolerances — including zero, negative and
  non-finite widths, degenerate transforms and repeated coordinates — and
  asserts no panic and no coordinate that is not a real number.
  A **`stroke` benchmark group** is registered: `polylines_1080p` 13.9 ms (896
  joins, no curves), `rings_1080p` 40.8 ms (192 closed circles), and
  `ribbons_1080p` 23.7 ms (curves with round joins and caps). The `fill` group
  is unmoved by any of it, which took one correction to be true: the stroker's
  buffers went into `Flattener` in front of the fields a fill reads on every
  point it emits, and pushing them along cost 3% of a frame that never strokes
  anything. They live at the end now.
- **T3.3** — Dashing, as a path-to-path transform in stage 3 before offset
  expansion. The stroker cuts the centre line it has already fitted with
  Euler spirals by arc length — exact, because a piece of an Euler spiral is
  another one (`EulerSeg::subsegment`, checked against its parent to 1e-9) —
  and strokes each dash as an open subpath with its own caps and joins.
  Semantics follow SVG and Canvas 2D: an odd pattern repeats to even, the
  offset wraps either way, the pattern restarts at every subpath, a
  zero-length dash is a dot under round or square caps (the square turned to
  the path) and nothing under butt, and an unusable pattern strokes solid. On
  a closed subpath the dash through the start is one dash, joined rather than
  capped, and a ring the pattern never breaks is stroked as the ring. Output
  is bounded (D-69): a subpath whose dashes would exceed `MAX_DASH_VERTICES`
  is stroked solid — the fuzzer found a legal pattern asking for 8 GB under the
  first, element-count bound. `DashSpec` joins `StrokeSpec`; the scene's
  `Dash::is_degenerate` now agrees with stage 3 on what strokes solid.
  **Twelve unit tests** check dash lengths, odd patterns, offsets, restarts,
  curves, dots, closed joining, solid fallbacks, transforms and the budget by
  area and point probes; the **stroke fuzz target** now draws patterns too —
  zero, tiny, huge, negative and non-finite lengths, wild offsets — and peaks
  at 105 MB over 3000 cases. **Five golden cases** (`dash_*`) cover caps,
  curves, joining through the start, dots and a transform. A
  **`ci/invariants.sh` gate** keeps the word out of binning, strips and the
  fine raster. **`stroke/dashed_ribbons_1080p`** benchmarks it: 26.1 ms
  against 23.4 ms for the same ribbons solid.
- **T3.4** — Linear and radial gradients with pad, repeat and reflect, evaluated
  per pixel inside the fine loop — no gradient buffer exists at any point. A
  pixel centre is carried back through the draw's inverse transform; a linear
  gradient folds that and its axis into one affine function of the pixel, a
  radial one solves the two-point conical quadratic from the focal point to
  the circle, taking the larger root (Canvas 2D / SVG 2), so a focal point
  outside the circle paints only its cone. Stops are interpolated in
  gamma-encoded sRGB, premultiplied (D-71), rounded to the target byte, then
  composited in linear light like any colour; out-of-order offsets are raised
  to the stop before (CSS), and a gradient with no extent paints its last
  stop. One scalar kernel serves every `Simd` choice (D-72). Stops are
  prepared into a buffer the renderer reuses. Solids and gradients now share
  the band dispatch and the blend (`blend_levels`); every existing golden is
  unchanged. **Unit tests** cover the extend folds, the conical solve (centred,
  focal, outside the cone) and stop preparation; **twelve end-to-end tests**
  check exact bytes — black to white hits `round(255·t)` in every column,
  fading to transparent leaves no tint — plus extends, hard stops, ordering,
  radial symmetry, focal placement, degenerate geometry, transforms, strokes,
  thread and SIMD independence, and **a second frame allocating nothing**.
  **Five golden cases** (`gradient_*`) cover each extend mode, linear and
  radial, focal points inside and outside, hard stops over translucency, and
  a gradient on a transformed stroke.
- **T3.5** — Clipping to arbitrary paths. A clip that is not an axis-aligned
  rect becomes a `CoverageMask`: one byte per pixel over the clip's bounding
  rect, rasterized by stages 3–5 (filled non-zero, D-73) into a buffer the
  renderer reuses, nested clips multiplied in, and built once for however
  many consecutive draws share the clip. Stage 6 multiplies it into each
  pixel's coverage, for solids (`render_solid_masked`) and gradients alike,
  through one per-pixel loop for every `Simd` choice. Rect clips keep the
  exact geometric path and never build a mask. `ResolvedClip` gains
  `exact`, the rect clips without the mask bounds (D-74), so no clip edge is
  applied twice; `RenderStats` gains `clip_masks` and `draws_masked`.
  **Unit tests** cover coverage multiplication and mask bounds; **four raster
  tests** build masks from strips; a **resolver test** checks `exact`;
  **thirteen end-to-end tests** cover a disc's area within the flattening
  bound, four nested path clips against the analytic intersection, rect and
  path clips mixed, rect clips (including an exact quarter turn) building no
  mask, a rotated rect's area, a path-spelled rect matching the rect clip to
  the byte, non-zero clip filling, mask sharing between draws and siblings,
  clip and draw transforms, strokes and gradients under clips, empty and
  off-surface clips, thread and SIMD independence, and **a second clipped
  frame allocating nothing**. **Three golden cases** (`clip_*`). The mask is
  boxed in the renderer (D-75): inline, it slowed unclipped fills by 7.5%.
- **TV.6** — Glyph runs carry the text they were shaped from, so a PDF made
  from a scene has searchable, copyable text (D-63). `draw_glyphs` takes
  `Option<SourceText>`: the text plus one cluster byte offset per glyph, as
  `otf-fonts` shaping emits them (offsets may run backwards, for RTL), or
  none, mapping the run to the text whole. `Scene::run_text` reads it back.
  `InvalidSourceText` rejects a cluster count that is neither zero nor the
  glyph count and any offset at or past the end of the text or inside a
  UTF-8 sequence; decoding rejects the same, and non-UTF-8 text. New arena
  buffers `text` and `clusters`; `GlyphRunDesc` grows to 56 bytes and the
  serialised format to version 2 (19 buffers). The raster path never reads
  it — a **`ci/invariants.sh` gate** keeps it that way. **Tests:** Tamil,
  Arabic (RTL) and Devanagari round trips through the builder and the byte
  format, empty text, every rejection, decode corruption, the scene hash,
  **re-encoding with text allocating nothing**, the **builder fuzz target**
  drawing random multi-byte text and offsets, and a render with and without
  text producing the same bytes and statistics (glyphs draw from M4, when
  the same test starts covering them).
- **TV.7** — Print colours and overprint are carried in the scene and handed
  back exactly as given, for print, PDF/A and e-invoice writers (D-64,
  D-76); Q-11 stands, so the rasterizer converts them rather than rendering
  inks. Colours in solids and gradient stops are now a `PaintColor`: RGB, a
  `Cmyk` (new in `otf-2d-engine-color`, with alpha), or a spot —
  `SceneBuilder::spot(name)` interns a name into a `SpotRef`, and a spot
  carries a tint and an RGB or CMYK alternate. `fill_with`, `stroke_with`
  and `draw_glyphs_with` take `DrawOptions { overprint }`
  (`OverprintMode::Standard` / `Nonzero`, PDF OPM 0 / 1), stored as draw-tag
  flags and carried on `ResolvedDraw::overprint`; the raster path never reads it — a
  **`ci/invariants.sh` gate** keeps it that way. Readers:
  `Scene::paint_color`, `stop_color`, `spot_name`, `draw_overprint`.
  `EncodeError::InvalidColor` rejects CMYK or tints outside `0..=1` (or
  NaN), empty spot names and dangling spots; decoding rejects the same with
  the new `SceneDecodeError::InvalidValue`. `RenderParams::cmyk` takes an
  optional `CmykConversion` grid table (quadrilinear; `otf-pdf` builds it
  from an output intent), checked before drawing —
  `RenderError::InvalidCmykTable`; without one CMYK uses the naive formula
  into sRGB and a spot draws as its alternate. Conversion is out of line
  (`#[cold]`) behind a check for plain RGB: inline, it slowed
  `rounded_rects` by 7% in same-machine A/B runs. `Paint::Solid` holds a
  `PaintColor` (`Paint::solid(x)` or `.into()` from `Color`/`Cmyk`), and
  `ColorStop::new` is no longer `const`. New arena buffers `print_colors`
  and `spots`; `PaintDesc` grows to 104 bytes, `ColorStopRec` to 28, and
  the format to version 3 (21 buffers). **Tests:** CMYK, spot names, tints
  and alternates read back bit-exact in solids and stops through the byte
  format, spot interning, every `InvalidColor` path and the range edges,
  decode corruption of a print record, overprint per draw on fill, stroke
  and glyphs (and through resolve), **re-encoding print colours allocating
  nothing**, the builder fuzz drawing random CMYK, spots and overprint; on
  the CPU, a spot rendering byte-identical to its RGB or CMYK alternate,
  CMYK matching its naive RGB everywhere and at anchor pixels, a table of
  the naive formula rendering identically, a caller table honoured (and
  never applied to RGB), malformed tables refused before the target is
  touched, overprint changing no byte, and **two golden cases**
  (`print_*`).
- **TV.8** — Draws and layers can be marked with content tags for tagged,
  accessible PDF and SVG element IDs (D-65, D-80). `push_tag(&ContentTag)`
  / `pop_tag` take a role and/or ID plus optional `alt` and `lang`, all
  carried exactly as given (an empty `alt` included). Tags nest strictly with
  layers and each other: `UnbalancedTag` for a stray pop or a tag and layer
  crossing, `EmptyTag` without a non-empty role or ID, `TagDepthExceeded`
  past `MAX_TAG_DEPTH` (256). Dropping the builder closes open tags
  innermost first; `finish()` reports them. Tags are `BeginTag`/`EndTag`
  entries in the draw stream with strings in the new `content_tags` buffer
  (format version 4, 22 buffers); `Scene::content_tag` reads one back.
  Stage 2 lists them in `ResolvedScene::tags()` apart from the draws, so the
  rasterizer never sees one — a **`ci/invariants.sh` gate** keeps it that
  way — and repairs a hand-built scene's crossing or unclosed tags
  (`ResolveStats::repaired_tags`). `CpuRenderer` now holds its resolver
  boxed: with the tag lists inline it moved the hot workspaces and cost
  `rounded_rects` 3% in same-machine A/B runs, as D-75 found for the clip
  mask (the scene crate itself stays free of `Box`, per I-2). **Tests:** nesting read back from the
  stream, through stage 2 and the byte format; alt and lang (Tamil, Hindi,
  empty) unchanged; every `EmptyTag` and `UnbalancedTag` case, with refused
  calls leaving no trace; drop and `finish`; the depth bound; tags kept
  around culled draws and counted in the content hash; stage 2 repairs;
  decode corruption; **encoding and resolving tags allocating nothing**;
  the builder fuzz pushing and popping random tags and checking strict
  nesting; and a tagged scene rendering **byte-identical to the
  `clip_nested_four_deep` golden**, with the same statistics.
- **TV.2** — A public, stable way for format writers (`otf-pdf`, `otf-svg`)
  to read a resolved scene (D-61, Doc 02 §7). `ResolvedScene::items()`
  yields `DrawItem`s in paint order — `Fill`, `Stroke`, `Glyphs`, `Image`,
  `BeginLayer`/`EndLayer`, `BeginTag`/`EndTag` — through views that decode
  the arena in place and allocate nothing: `PathView` (elements with
  `QuadTo`/`CurveTo` intact, recognised shape, `to_path`), `StrokeView`
  (width, join, caps, dash pattern and offset as given, `to_style`),
  `GlyphRunView` (font, size, glyphs, options, variations, source text) and
  `ClipView` (clips in effect outermost first, rectangles as `Rect`, `own()`
  for a layer's own). Paints arrive as `Paint` with `PaintColor`, so CMYK,
  spots and overprint reach the writer unchanged; `stops`, `spot_name`,
  `transform` and `variations` read what a paint's handles name.
  `unit()`/`physical_unit()` return `UnitRequired` for a `Logical` scene,
  and the `VectorBackend` trait and `VectorParams` give writers a common
  shape (TV.1's vector half). `ResolvedLayer` gains `parent` and
  `clip_path`. `PathView` moves to the interface; its raw accessors are
  hidden and `desc()` is gone. The module denies missing docs and names no
  arena record — a **`ci/invariants.sh` gate**. **Tests:** units through the
  trait; curves and dashed strokes read back unflattened and unexpanded;
  rect shapes; clip chains with rect, path and rotated-rect clips; every
  variant and every paint and colour kind; reading allocating nothing;
  culling; and the **round trip** — read every item, rebuild through
  `SceneBuilder`, resolve, compare — over **the whole golden corpus** and
  **256 random scenes**. The corpus run found the `rounded_rect` ulp (see
  Fixed).
- **TV.1** — The raster half of the trait split (D-81). `RasterBackend`
  (`rasterize`, `capabilities`, `memory_usage`) and a generic `Renderer<B>`
  that runs stage 2 and hands the backend each resolved frame, both in
  `otf-2d-engine-raster`, with `Capabilities`. The CPU workspaces become
  `CpuBackend`; `CpuRenderer` is now `Renderer<CpuBackend>`, so callers are
  unchanged. The seam is after stage 2 rather than Doc 02's stage 4: the CPU
  backend bins per draw, and moving to frame-wide bins belongs with the
  threading and tile-cache work that needs them. **Tests:** a caller generic
  over the trait; `Renderer` matching `Resolver` plus `CpuBackend` driven by
  hand, pixels and statistics; a recording backend showing stage 2 resolves
  over the params' surface, damage and transform, and that its own error
  type reaches the caller; capabilities; memory accounting. The golden
  corpus passes unchanged.
- **TP.1 (prepared, not published)** — `otf-2d-engine-geom`, `-color` and
  `-scene` are ready for crates.io at 0.1.0 (D-78): a README for each (its
  example runs as a doctest), keywords, categories, a LICENSE copy, and an
  `include` list so each packages only its sources — no tests, benches or
  goldens. `release.toml` for the org `release` tool lists them in
  dependency order. The other crates carry `publish = false` until 1.0.
  Crate docs link to the design documents on GitHub rather than to paths
  that do not exist on docs.rs. A new **`package` step in `ci/check.sh`**
  runs `cargo publish --dry-run` over the three, in order, uploading
  nothing. The maintainer runs the release.
  `.github/workflows/release.yml` is generated from `release.toml` by
  `release upgrade` (release 0.43.0), the same workflow the sibling
  repositories run; `release doctor` reports the setup healthy.
  **Cost:** the renderer's hot code is unchanged, and `PathView` keeps its
  record and decodes the shape only when asked, as before. Alternating runs
  against TV.8 on one machine still show about 2% on fill and stroke
  (1–4% per run), the layout shift seen at D-70 and D-75; the gate passes
  against the committed baseline.

### Changed

- Workspace version 0.0.0 → 0.1.0 (TP.1).
- CI's `actions/checkout` moved from v4 to v7, matching the release workflow
  (`release doctor`'s suggestion).
- `RenderParams`, `RenderStats`, `RenderError` and `Pipeline` moved from
  `otf-2d-engine-cpu` to `otf-2d-engine-raster`, which every raster backend
  shares (D-81); `otf-2d-engine-cpu` re-exports them.
- MSRV raised from 1.93 to 1.98.1, the org-wide `rust-version` (D-79).
- Benchmark baseline re-recorded on the current machine after the repository
  moved to a spinning disk (commit f3ced43, with the A/B in its message);
  the old baseline failed `rounded_rects` for unchanged code.

- `Flattener` holds its `Stroker` behind a `Box` (D-70). Fills never touch
  the stroker, but held inline its size reached them: adding 88 bytes to it —
  the T3.3 dash state, or padding nothing reads — made
  `fill/rounded_rects_1080p` 39.1 to 43.6 ms and `fill/circles_1080p` 60.1 to
  65.2 ms, measured side by side on the same machine. Boxed, they are 39.0 and
  58.1 ms, and the `stroke` group is unchanged (polylines 13.5 ms, rings 40.1,
  ribbons 23.4). Placing the field last, the T3.2 fix, could not have held:
  Rust reorders struct fields, so declaration order is no promise of layout.
  The box is allocated once, with the flattener, so steady state stays
  allocation-free (I-9).
- `ci/invariants.sh` no longer greps comment lines. A rule whose own
  explanation trips it is a rule nobody can document.

### Fixed

- Clippy on Rust 1.99 rejects `chunks_exact` with a constant size
  (`chunks_exact_to_as_chunks`), which failed `ci/check.sh`. Every pixel loop
  now walks `as_chunks::<4>` / `as_chunks_mut::<N>` instead (stable since 1.88,
  under the 1.93 MSRV). Output is unchanged — the golden corpus and the
  scalar/AVX2 bit-identity checks pass as before — and the fixed-size chunks
  also brought `fill/rounded_rects_1080p` from +11% back inside the 5%
  benchmark threshold (41.9 ms to 39.5 ms against a 37.8 ms baseline).
- `FineTables::raw` is compiled only alongside the AVX2 kernel that reads
  it, so the `no_std` and aarch64 builds no longer warn about dead code.
- `otf-2d-engine-raster`, `-cpu`, `-cache`, `-text` and the `otf-2d-engine`
  facade now forward `std` and `libm` to their dependencies. Without it, the
  workspace only built because feature unification across `--workspace` turned
  `std` on for `-geom` and `-color`; building any one of those crates on its
  own — which is what `cargo bench -p otf-2d-engine-bench` does — hit the
  "needs float math" `compile_error!`.

### Changed

- Docs: 2D-Engine writes no vector format (D-61). TV.3 (SVG output) and TV.4
  (PDF output) are dropped; TV.1–TV.2 become a public, stable read interface
  over the resolved scene — curves as curves, with layers, clips and paints
  (Doc 02 §7) — and SVG and PDF output move to `otf-svg` and `otf-pdf`,
  closing Q-09 and Q-10. TV.5 becomes region rasterization, a helper writers
  use to embed what their format cannot express (D-62, superseding D-20). New
  tasks: TV.6 source text and cluster offsets on glyph runs, for searchable
  PDF text (D-63); TV.7 CMYK and spot colours carried through to writers and
  converted only when rasterizing (D-64); TV.8 content tags
  with a role and/or ID, for tagged PDF and SVG IDs (D-65). Carried-only data
  is in the node hash and out of the tile hash (D-66). CMYK converts by the
  naive formula unless the caller supplies a lookup table (D-67, closes
  Q-12); tags also carry alternate text and language (D-68). Q-11 narrows to
  overprint. Doc 01 §1.2 lists the sibling projects: `otf-fonts`,
  `otf-pixels`, `otf-pdf`, `otf-svg`, `otf-compress`.
- `AGENTS.md` is now the Open Tech Foundation template, with a short project
  section. The engine's own rules — invariants I-1…I-10, removed by design,
  working rules, when to stop and ask — move unchanged to `docs/00-rules.md`,
  and code comments, CI scripts and harness messages point there.
- Docs: 2D-Engine is the ecosystem's generic drawing home. Higher-level drawing
  APIs are optional front-end crates in this repository: `otf-2d-engine-draw`
  (drawing steps as data → scene, TF.1) and later `otf-2d-engine-canvas` (the
  Canvas 2D adapter, TF.2) — Doc 01 §1.1, D-58. Shaping, bidi, fallback and font
  matching move to the sibling project `otf-fonts`, which replaces the planned
  `otf-2d-engine-text` (D-59, removed in TF.0); this closes Q-03. PDF and SVG
  renderers live in their format's project (D-60), and milestone MD plans the
  engine features they need: soft masks, non-separable blend modes, isolated
  and knockout groups, pattern paints, mesh gradients. New open questions:
  Q-09 (SVG renderer's home), Q-10 (PDF backend writes through otf-pdf), Q-11
  (CMYK and overprint).
