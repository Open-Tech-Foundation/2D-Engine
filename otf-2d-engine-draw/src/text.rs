//! Text boxes (DA.4, D-112): one `otf-fonts-layout` `layout_spans` call per
//! box, whatever spans it has, so the organisation has one text layout path. Fonts come from the caller's `Collection` (Doc 05 D5).
//!
//! A box is laid out while it is checked: a font that cannot be used or
//! text that cannot be laid out is a build error before anything is
//! encoded, and encoding places the layout it was checked with.

use core::ops::Range;

use otf_2d_engine_geom::{Affine, PathBuilder, Rect, RectRadii};
use otf_2d_engine_scene::{
    DrawOptions, EncodeError, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, LayerOptions,
    Paint, Scene, SceneBuilder, SourceText, StrokeStyle, TextRenderMode, TextRun, VariationsRef,
};
use otf_fonts_core::{Font, Query};
use otf_fonts_layout::{
    InlineBox, Layout, LayoutOptions, LineHeight, Span, WhiteSpace, layout_spans,
};
use otf_fonts_shape::Shaper;

use crate::build::{
    Encoding, Limits, drop_shadows, finite, layered, non_negative, paint, positive, shadows,
};
use crate::error::{BuildError, Problem, Trail};
use crate::model::{Direction, Fill, FontSpec, FontStyle, Stroke, TextBox, VAlign};
use crate::resources::Resources;

/// What an ellipsis is drawn with.
const ELLIPSIS: &str = "\u{2026}";

/// A face of a box's font stack, as it is drawn.
pub(crate) struct Face {
    /// The face's place in the collection, as the scene names it.
    font_ref: FontRef,
    font: Font,
    /// One value per axis in `fvar` order: what the scene takes.
    coordinates: Vec<f32>,
    synthetic_bold: bool,
    synthetic_italic: bool,
}

impl Face {
    /// Which face this is, as the scene records it (D-97). The fingerprint
    /// is computed once per font file and shared by the collection's fonts.
    fn identity(&self) -> FontIdentity {
        FontIdentity::new(self.font.fingerprint(), self.font.index())
    }
}

/// The first font, by handle, that `scene` already records as a face other
/// than the one these boxes draw with: what `build` refuses before encoding
/// anything, so a drawing added to a scene from another collection fails
/// whole instead of halfway.
pub(crate) fn font_conflict<'l>(
    laid: impl IntoIterator<Item = &'l Laid>,
    scene: &Scene,
) -> Option<EncodeError> {
    laid.into_iter()
        .flat_map(|laid| laid.stacks.iter().flatten())
        .filter_map(|face| {
            let recorded = scene.font_identity(face.font_ref)?;
            (recorded != face.identity()).then_some(EncodeError::FontConflict {
                font: face.font_ref,
                recorded,
            })
        })
        .min_by_key(|error| match error {
            EncodeError::FontConflict { font, .. } => font.index(),
            _ => u32::MAX,
        })
}

/// A piece of a box's text in one style.
struct Piece {
    /// Which of the box's stacks it is set in, and how large.
    stack: usize,
    size: f32,
}

/// A text box, laid out and placed.
pub(crate) struct Laid {
    /// The box's text and its spans', run on.
    text: String,
    /// One stack of faces per distinct font the box asks for.
    stacks: Vec<Vec<Face>>,
    /// The box's own style, then each span's.
    pieces: Vec<Piece>,
    /// Which of the pieces each span of the layout is: those with text.
    spans: Vec<usize>,
    layout: Layout,
    /// The box's outer rectangle, before the style's transform.
    outer: Rect,
    /// Where the layout's origin lands.
    origin: (f32, f32),
}

/// A text box's size and lines, as [`measure_text`] reports them.
///
/// Positions are in the drawing's space, before the box's transform.
#[derive(Debug, Clone, PartialEq)]
pub struct TextMetrics {
    /// The box's outer width: its own, or its text's plus padding.
    pub width: f32,
    /// The box's outer height: its own, or its text's plus padding.
    pub height: f32,
    /// The widest line's width.
    pub text_width: f32,
    /// The lines' total height.
    pub text_height: f32,
    /// The lines, top to bottom.
    pub lines: Vec<TextLine>,
    /// Text was cut by `max_lines`.
    pub truncated: bool,
    /// Byte ranges of the text that no font in the resources covers; they
    /// are drawn as each font's missing-glyph box.
    pub missing: Vec<Range<usize>>,
}

/// One line of a measured text box.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    /// The byte range of the text the line shows.
    pub range: Range<usize>,
    /// Left edge of the line's content.
    pub x: f32,
    /// Top of the line box.
    pub top: f32,
    /// The baseline.
    pub baseline: f32,
    /// Width of the content, ellipsis included.
    pub width: f32,
    /// Height of the line box.
    pub height: f32,
    /// Largest ascent above the baseline.
    pub ascent: f32,
    /// Largest descent below the baseline, as a positive distance.
    pub descent: f32,
    /// The line ends with an ellipsis.
    pub ellipsis: bool,
}

/// Measures a text box as [`build`](crate::build) would lay it out: its
/// size, its lines, and whether text was cut. What `build` refuses in the
/// box, this refuses, with the field named from the box down
/// (`font.size: must be greater than 0`).
///
/// Canvas `measureText` and labels that size their own background build on
/// this.
pub fn measure_text(
    text: &TextBox,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<TextMetrics, BuildError> {
    let laid = lay_out(text, &Trail::ROOT, resources, limits)?;
    let (ox, oy) = laid.origin;
    Ok(TextMetrics {
        width: laid.outer.width() as f32,
        height: laid.outer.height() as f32,
        text_width: laid.layout.width,
        text_height: laid.layout.height,
        lines: laid
            .layout
            .lines
            .iter()
            .map(|line| TextLine {
                range: line.content.clone(),
                x: ox + line.x,
                top: oy + line.top,
                baseline: oy + line.baseline,
                width: line.width,
                height: line.height,
                ascent: line.ascent,
                descent: line.descent,
                ellipsis: line.ellipsis,
            })
            .collect(),
        truncated: laid.layout.truncated,
        missing: laid.layout.missing.clone(),
    })
}

/// The CSS Fonts query a spec makes.
fn query(spec: &FontSpec) -> Query {
    let mut query = Query::default()
        .weight(spec.weight)
        .width(spec.stretch)
        .style(spec.style);
    query.families.clone_from(&spec.families);
    query
}

fn in_range(value: f32, min: f32, max: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    finite(value, at)?;
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(at.error(Problem::OutOfRange { min, max }))
    }
}

fn check_font(spec: &FontSpec, at: &Trail<'_>) -> Result<(), BuildError> {
    if spec.families.is_empty() {
        return Err(at.field("families").error(Problem::Empty));
    }
    for (index, family) in spec.families.iter().enumerate() {
        if let otf_fonts_core::Family::Named(name) = family
            && name.trim().is_empty()
        {
            return Err(at.field("families").index(index).error(Problem::Empty));
        }
    }
    positive(spec.size, &at.field("size"))?;
    in_range(spec.weight, 1.0, 1000.0, &at.field("weight"))?;
    in_range(spec.stretch, 50.0, 200.0, &at.field("stretch"))?;
    if let FontStyle::Oblique { angle: Some(angle) } = spec.style {
        in_range(angle, -90.0, 90.0, &at.field("style"))?;
    }
    Ok(())
}

fn layout_style<'s>(
    piece: &Piece,
    shapers: &'s [Vec<Shaper>],
    language: Option<&'s str>,
) -> otf_fonts_layout::Style<'s> {
    let mut style = otf_fonts_layout::Style::new(&shapers[piece.stack], piece.size);
    style.language = language;
    style
}

/// Checks that a language has the shape of a BCP 47 tag: subtags of one to
/// eight letters and digits, the first of them letters. Whether the language
/// exists is not checked: a font that knows nothing of it sets the text as
/// it does any other.
fn check_language(language: Option<&str>, at: &Trail<'_>) -> Result<(), BuildError> {
    let Some(tag) = language else {
        return Ok(());
    };
    if tag.is_empty() {
        return Err(at.error(Problem::Empty));
    }
    let subtag =
        |s: &str| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric());
    let primary = tag.split('-').next().unwrap_or_default();
    if tag.split('-').all(subtag) && primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        Ok(())
    } else {
        Err(at.error(Problem::NotALanguage))
    }
}

/// The faces to set `chars` in: the families `spec` lists, then a face for
/// each character they lack (CSS Fonts 4 matching, in the collection).
fn stack(
    spec: &FontSpec,
    chars: &str,
    resources: &Resources<'_>,
    at: &Trail<'_>,
) -> Result<(Vec<Face>, Vec<Shaper>), BuildError> {
    let no_font = || at.field("families").error(Problem::NoFont);
    let collection = resources.fonts.ok_or_else(no_font)?;
    let query = query(spec);
    if collection.match_font(&query).is_none() {
        return Err(no_font());
    }
    let matches = collection.stack(&query, chars);
    if matches.is_empty() {
        return Err(no_font());
    }
    let italic = !matches!(spec.style, FontStyle::Normal);
    let mut faces = Vec::with_capacity(matches.len());
    let mut shapers = Vec::with_capacity(matches.len());
    for found in matches {
        let shaper = Shaper::new(&found.font, &found.variations)
            .map_err(|e| at.error(Problem::Text(e.to_string())))?;
        let font_ref = u32::try_from(found.face.0)
            .map(FontRef::new)
            .map_err(|_| at.error(Problem::Text("the collection has too many faces".into())))?;
        let info = found.font.info();
        let has_axis = |tag: &[u8; 4]| info.axes.iter().any(|a| a.tag.0 == *tag);
        let coordinates = info
            .axes
            .iter()
            .map(|axis| {
                found
                    .variations
                    .settings()
                    .iter()
                    .find(|(tag, _)| *tag == axis.tag)
                    .map_or(axis.default, |&(_, value)| value)
            })
            .collect();
        faces.push(Face {
            font_ref,
            synthetic_bold: spec.weight >= 600.0 && info.weight <= 500.0 && !has_axis(b"wght"),
            synthetic_italic: italic
                && matches!(info.style, FontStyle::Normal)
                && !has_axis(b"slnt")
                && !has_axis(b"ital"),
            font: found.font,
            coordinates,
        });
        shapers.push(shaper);
    }
    Ok((faces, shapers))
}

/// Checks a text box's own fields, matches its fonts and lays it out. The
/// box's style, background and tag are checked with the other steps'.
pub(crate) fn lay_out(
    text: &TextBox,
    at: &Trail<'_>,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<Laid, BuildError> {
    if text.spans.len() > limits.spans {
        let limit = limits.spans;
        return Err(at.field("spans").error(Problem::TooMany { limit }));
    }
    let texts = || core::iter::once(&text.text).chain(text.spans.iter().map(|span| &span.text));
    if texts().map(|text| text.chars().count()).sum::<usize>() > limits.text {
        return Err(at
            .field("text")
            .error(Problem::TooMany { limit: limits.text }));
    }
    finite(text.x, &at.field("x"))?;
    finite(text.y, &at.field("y"))?;
    non_negative(text.padding, &at.field("padding"))?;
    let room = 2.0 * text.padding;
    if let Some(width) = text.width {
        positive(width, &at.field("width"))?;
        if width <= room {
            return Err(at.field("width").error(Problem::NoRoom));
        }
    }
    if let Some(height) = text.height {
        non_negative(height, &at.field("height"))?;
        if height < room {
            return Err(at.field("height").error(Problem::NoRoom));
        }
    }
    if let Some(line_height) = text.line_height {
        positive(line_height, &at.field("line_height"))?;
    }
    if text.max_lines == Some(0) {
        return Err(at.field("max_lines").error(Problem::NotPositive));
    }
    check_font(&text.font, &at.field("font"))?;
    check_language(text.language.as_deref(), &at.field("language"))?;
    finite(text.word_spacing, &at.field("word_spacing"))?;
    let at_spans = at.field("spans");
    for (index, span) in text.spans.iter().enumerate() {
        let at = at_spans.index(index);
        if let Some(font) = &span.font {
            check_font(font, &at.field("font"))?;
        }
        check_language(span.language.as_deref(), &at.field("language"))?;
        if let Some(spacing) = span.word_spacing {
            finite(spacing, &at.field("word_spacing"))?;
        }
    }

    // One stack for all the pieces that ask for the same font, whatever
    // their sizes: the layout kerns and joins only across spans of one
    // stack. Each is matched for the characters set in it.
    let mut fonts = vec![(&text.font, None, text.text.clone())];
    let mut pieces = vec![Piece {
        stack: 0,
        size: text.font.size,
    }];
    for (index, span) in text.spans.iter().enumerate() {
        let font = span.font.as_ref().unwrap_or(&text.font);
        let same = |(other, ..): &(&FontSpec, Option<usize>, String)| {
            (&other.families, other.weight, other.style, other.stretch)
                == (&font.families, font.weight, font.style, font.stretch)
        };
        let stack = fonts.iter().position(same).unwrap_or(fonts.len());
        match fonts.get_mut(stack) {
            Some((_, _, chars)) => chars.push_str(&span.text),
            None => fonts.push((font, Some(index), span.text.clone())),
        }
        pieces.push(Piece {
            stack,
            size: font.size,
        });
    }
    // The ellipsis is drawn in the box's own font, so a face for it is
    // matched as for the text's own characters.
    let one_line = |space: WhiteSpace| matches!(space, WhiteSpace::NoWrap | WhiteSpace::Pre);
    let unwrapped = one_line(text.white_space)
        || (text.spans.iter()).any(|span| span.white_space.is_some_and(one_line));
    let cut = text.ellipsis && (text.max_lines.is_some() || (unwrapped && text.width.is_some()));
    if cut {
        fonts[0].2.push_str(ELLIPSIS);
    }
    let mut stacks = Vec::with_capacity(fonts.len());
    let mut shapers = Vec::with_capacity(fonts.len());
    for (font, span, chars) in &fonts {
        let (faces, shaped) = match span {
            None => stack(font, chars, resources, &at.field("font"))?,
            Some(index) => {
                let at = at_spans.index(*index);
                stack(font, chars, resources, &at.field("font"))?
            }
        };
        stacks.push(faces);
        shapers.push(shaped);
    }

    let size = text.font.size;
    let mut options = LayoutOptions::new(size);
    if let Some(width) = text.width {
        options = options.width(width - room);
    }
    options = options.align(text.align).line_height(
        text.line_height
            .map_or(LineHeight::Normal, LineHeight::Relative),
    );
    if let Some(lines) = text.max_lines {
        options.max_lines = Some(lines as usize);
    }
    if cut {
        options.ellipsis = Some(ELLIPSIS.to_owned());
    }
    options.white_space = text.white_space;
    options.word_break = text.word_break;
    options.overflow_wrap = text.overflow_wrap;
    options.max_work = limits.text_work;
    options.shape.direction = match text.direction {
        Direction::Auto => None,
        Direction::Ltr => Some(otf_fonts_shape::Direction::LeftToRight),
        Direction::Rtl => Some(otf_fonts_shape::Direction::RightToLeft),
    };
    let language = text.language.as_deref();
    let whole: String = texts().map(String::as_str).collect();
    let mut spans: Vec<Span<'_>> = Vec::with_capacity(pieces.len());
    let mut shown = Vec::with_capacity(pieces.len());
    // A span with a `white_space` of its own is an element with one: only a
    // box says that a line may not break between two such spans, or may
    // beside one (CSS Text 3 §5.1). It has no edges, so no `direction` that
    // would say which side they are on.
    let mut boxes = Vec::new();
    for (index, (piece, piece_text)) in pieces.iter().zip(texts()).enumerate() {
        let from = spans.last().map_or(0, |span| span.range.end);
        if piece_text.is_empty() {
            continue;
        }
        let range = from..from + piece_text.len();
        let own = index.checked_sub(1).map(|index| &text.spans[index]);
        let own_language = own.and_then(|span| span.language.as_deref());
        let mut style = layout_style(piece, &shapers, own_language.or(language));
        style.word_spacing = text.word_spacing;
        if let Some(own) = own {
            style.white_space = own.white_space;
            style.word_break = own.word_break;
            style.overflow_wrap = own.overflow_wrap;
            style.word_spacing = own.word_spacing.unwrap_or(text.word_spacing);
            if let Some(space) = own.white_space {
                boxes.push(InlineBox::new(range.clone()).white_space(space));
            }
        }
        spans.push(Span::text(range, style));
        shown.push(index);
    }
    let mut base = layout_style(&pieces[0], &shapers, language);
    base.word_spacing = text.word_spacing;
    let layout = layout_spans(&whole, &base, &spans, &boxes, &options).map_err(|e| {
        at.field("text").error(match e {
            otf_fonts_layout::Error::TooMuchWork { max } => Problem::TooMuchWork { limit: max },
            e => Problem::Text(e.to_string()),
        })
    })?;

    // Place it: the box, then the text in it.
    let width = text.width.unwrap_or(layout.width + room);
    let height = text.height.unwrap_or(layout.height + room);
    let free = height - room - layout.height;
    let down = match text.valign {
        VAlign::Top => 0.0,
        VAlign::Middle => free / 2.0,
        VAlign::Bottom => free,
    };
    let (x, y) = (text.x as f64, text.y as f64);
    Ok(Laid {
        text: whole,
        stacks,
        pieces,
        spans: shown,
        layout,
        outer: Rect::new(x, y, x + width as f64, y + height as f64),
        origin: (text.x + text.padding, text.y + text.padding + down),
    })
}

/// Encodes a laid-out text box: its shadows and background, then its text as
/// glyph runs, faded as one when its style has opacity, and tagged outside
/// that. True when the text clips and there is some: the runs then wait for
/// `push_text_clip`.
pub(crate) fn encode_text(
    sb: &mut SceneBuilder<'_>,
    text: &TextBox,
    laid: &Laid,
    outer: Affine,
    enc: &Encoding<'_, '_>,
) -> Result<bool, EncodeError> {
    let style = &text.style;
    // The box's own style, then each span's, which has the box's where it
    // gives none of its own.
    let paints: Vec<PiecePaint<'_>> = core::iter::once((None, None))
        .chain(
            text.spans
                .iter()
                .map(|span| (span.fill.as_ref(), span.stroke.as_ref())),
        )
        .map(|(fill, stroke)| {
            let fill = fill.or(style.fill.as_ref());
            let stroke = stroke.or(style.stroke.as_ref());
            let mode = text.mode.or(match (fill.is_some(), stroke.is_some()) {
                (true, true) => Some(TextRenderMode::FillStroke),
                (true, false) => Some(TextRenderMode::Fill),
                (false, true) => Some(TextRenderMode::Stroke),
                (false, false) => None,
            });
            PiecePaint { fill, stroke, mode }
        })
        .collect();
    // Faded to nothing, a box draws nothing; its clip and its unseen text
    // are not drawn in the first place.
    let shown = style.opacity > 0.0;
    let boxed = shown && (text.background.is_some() || !style.shadows.is_empty());
    let inks = |mode: TextRenderMode| mode.fills() || mode.strokes();
    let inked = shown && paints.iter().any(|paint| paint.mode.is_some_and(inks));
    let clips = text.mode.is_some_and(TextRenderMode::clips);
    let hidden = text.mode == Some(TextRenderMode::Invisible);
    if !boxed && !inked && !clips && !hidden {
        return Ok(false);
    }
    let transform = style.transform.then(outer);
    if let Some(tag) = &text.tag {
        crate::build::push_tag(sb, tag)?;
    }
    let layered = (boxed || inked) && layered(style);
    if layered {
        sb.push_layer(style.blend, style.opacity, Affine::IDENTITY, None)?;
    }
    let options = style
        .overprint
        .map_or_else(DrawOptions::default, DrawOptions::overprint);
    if boxed {
        let area = (laid.outer, RectRadii::ZERO);
        shadows(sb, &style.shadows, false, area, transform)?;
        if let Some(background) = &text.background {
            let area = PathBuilder::new().rect(laid.outer).build();
            let paint = paint(sb, background, enc)?;
            sb.fill_with(FillRule::NonZero, transform, &paint, &area, &options)?;
        }
        shadows(sb, &style.shadows, true, area, transform)?;
    }
    let unpainted = Painted {
        fill: Paint::hex(0x000000ff),
        stroke: None,
        mode: Some(TextRenderMode::Invisible),
    };
    let runs = Runs {
        transform,
        options,
        sourced: true,
    };
    let mut drawn = 0;
    let cast = inked && !text.text_shadows.is_empty();
    if inked {
        if cast {
            let shadows = drop_shadows(sb, &text.text_shadows)?;
            sb.push_layer_with_shadows(&LayerOptions::default(), &shadows, transform, None)?;
        }
        let mut painted = Vec::with_capacity(paints.len());
        for piece in &paints {
            painted.push(piece.encode(sb, layered || cast, enc)?);
        }
        drawn = draw_runs(sb, laid, &painted, &runs)?;
        if cast {
            sb.pop_layer()?;
        }
    }
    if layered {
        sb.pop_layer()?;
    }
    if hidden {
        draw_runs(sb, laid, core::slice::from_ref(&unpainted), &runs)?;
    } else if clips && (layered || cast || !inked) {
        let clip = Painted {
            mode: Some(TextRenderMode::Clip),
            ..unpainted
        };
        let runs = Runs {
            // The text is in the scene once: where it is drawn, if it is.
            sourced: !inked,
            ..runs
        };
        drawn = draw_runs(sb, laid, core::slice::from_ref(&clip), &runs)?;
    }
    if text.tag.is_some() {
        sb.pop_tag()?;
    }
    Ok(clips && drawn > 0)
}

/// What a piece of a text box is painted with.
struct PiecePaint<'t> {
    fill: Option<&'t Fill>,
    stroke: Option<&'t Stroke>,
    /// `None` draws nothing.
    mode: Option<TextRenderMode>,
}

impl PiecePaint<'_> {
    /// As the scene takes it. `enclosed` in a layer of the box's own, a run
    /// cannot clip outside it.
    fn encode(
        &self,
        sb: &mut SceneBuilder<'_>,
        enclosed: bool,
        enc: &Encoding<'_, '_>,
    ) -> Result<Painted, EncodeError> {
        let mode = self.mode.map(|mode| match mode {
            TextRenderMode::FillClip if enclosed => TextRenderMode::Fill,
            TextRenderMode::StrokeClip if enclosed => TextRenderMode::Stroke,
            TextRenderMode::FillStrokeClip if enclosed => TextRenderMode::FillStroke,
            mode => mode,
        });
        Ok(Painted {
            fill: match self.fill {
                Some(fill) if mode.is_some_and(TextRenderMode::fills) => paint(sb, fill, enc)?,
                _ => Paint::hex(0x000000ff),
            },
            stroke: match self.stroke {
                Some(stroke) if mode.is_some_and(TextRenderMode::strokes) => Some((
                    StrokeStyle {
                        width: stroke.width,
                        join: stroke.join,
                        start_cap: stroke.cap,
                        end_cap: stroke.cap,
                        dash: stroke.dash.clone(),
                    },
                    paint(sb, &stroke.fill, enc)?,
                )),
                _ => None,
            },
            mode,
        })
    }
}

/// A piece's paints, in the scene.
struct Painted {
    fill: Paint,
    stroke: Option<(StrokeStyle, Paint)>,
    mode: Option<TextRenderMode>,
}

/// How a text box's glyph runs are encoded.
struct Runs {
    transform: Affine,
    options: DrawOptions,
    /// Whether they carry their source text.
    sourced: bool,
}

/// One glyph run per laid-out run, each with its source text as per-glyph
/// clusters, so a vector writer can make it searchable. Says how many.
///
/// `painted` is the box's paint, then each span's, or one for them all.
fn draw_runs(
    sb: &mut SceneBuilder<'_>,
    laid: &Laid,
    painted: &[Painted],
    how: &Runs,
) -> Result<usize, EncodeError> {
    let (ox, oy) = laid.origin;
    let mut drawn = 0;
    let mut glyphs = Vec::new();
    let mut clusters = Vec::new();
    for run in laid.layout.lines.iter().flat_map(|line| &line.runs) {
        // The ellipsis is of no span: it is set in the box's own style.
        let index = run
            .span
            .and_then(|span| laid.spans.get(span).copied())
            .unwrap_or(0);
        let piece = &laid.pieces[index];
        let Some(face) = laid.stacks[piece.stack].get(run.font) else {
            continue;
        };
        let Some(paint) = painted.get(index).or(painted.first()) else {
            continue;
        };
        let Some(mode) = paint.mode else {
            continue;
        };
        if run.glyphs.is_empty() {
            continue;
        }
        glyphs.clear();
        clusters.clear();
        for g in &run.glyphs {
            glyphs.push(Glyph::new(g.id.0, ox + g.x, oy + g.y));
            clusters.push(g.cluster);
        }
        let variations = if face.coordinates.is_empty() {
            VariationsRef::NONE
        } else {
            sb.intern_variations(&face.coordinates)?
        };
        let glyph_options = GlyphOptions {
            synthetic_bold: if face.synthetic_bold {
                GlyphOptions::SYNTHETIC_BOLD
            } else {
                0.0
            },
            synthetic_skew: if face.synthetic_italic {
                GlyphOptions::SYNTHETIC_SKEW
            } else {
                0.0
            },
            variations,
            ..GlyphOptions::default()
        };
        let source = if run.ellipsis {
            SourceText::whole(ELLIPSIS)
        } else {
            SourceText::with_clusters(&laid.text, &clusters)
        };
        sb.add_font(face.font_ref, face.identity())?;
        sb.draw_text_run(&TextRun {
            transform: how.transform,
            options: glyph_options,
            text: how.sourced.then_some(source),
            // A text box has no letter spacing to ask for (D-121).
            letter_spacing: Some(0.0),
            draw: how.options,
            mode,
            stroke: paint.stroke.as_ref().map(|(style, paint)| (style, paint)),
            ..TextRun::new(face.font_ref, piece.size, &paint.fill, &glyphs)
        })?;
        drawn += 1;
    }
    Ok(drawn)
}
