//! Text boxes (DA.4): one `otf-fonts-layout` `layout_spans` call per box,
//! with one span in one style, so the organisation has one text layout
//! path. Fonts come from the caller's `Collection` (Doc 05 D5).
//!
//! A box is laid out while it is checked: a font that cannot be used or
//! text that cannot be laid out is a build error before anything is
//! encoded, and encoding places the layout it was checked with.

use core::ops::Range;

use otf_2d_engine_geom::{Affine, PathBuilder, Rect, RectRadii};
use otf_2d_engine_scene::{
    DrawOptions, EncodeError, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene,
    SceneBuilder, SourceText, StrokeStyle, TextRenderMode, TextRun, VariationsRef,
};
use otf_fonts_core::{Font, Query};
use otf_fonts_layout::{Layout, LayoutOptions, LineHeight, Span, layout_spans};
use otf_fonts_shape::Shaper;

use crate::build::{Encoding, Limits, finite, non_negative, paint, positive, shadows};
use crate::error::{BuildError, Problem, Trail};
use crate::model::{Direction, FontSpec, FontStyle, TextBox, VAlign};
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
        .flat_map(|laid| &laid.faces)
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

/// A text box, laid out and placed.
pub(crate) struct Laid {
    faces: Vec<Face>,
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

/// Checks a text box's own fields, matches its fonts and lays it out. The
/// box's style, background and tag are checked with the other steps'.
pub(crate) fn lay_out(
    text: &TextBox,
    at: &Trail<'_>,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<Laid, BuildError> {
    if text.text.chars().count() > limits.text {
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
    let at_font = at.field("font");
    check_font(&text.font, &at_font)?;

    // Fonts: the families the box lists, then a face for each character
    // they lack (CSS Fonts 4 matching, in the collection).
    let no_font = || at_font.field("families").error(Problem::NoFont);
    let collection = resources.fonts.ok_or_else(no_font)?;
    let query = query(&text.font);
    if collection.match_font(&query).is_none() {
        return Err(no_font());
    }
    // The ellipsis is drawn from the same stack, so a face for it is
    // matched as for the text's own characters.
    let cut = text.ellipsis && text.max_lines.is_some();
    let matches = if cut {
        collection.stack(&query, &format!("{}{ELLIPSIS}", text.text))
    } else {
        collection.stack(&query, &text.text)
    };
    if matches.is_empty() {
        return Err(no_font());
    }
    let italic = !matches!(text.font.style, FontStyle::Normal);
    let mut faces = Vec::with_capacity(matches.len());
    let mut shapers = Vec::with_capacity(matches.len());
    for found in matches {
        let shaper = Shaper::new(&found.font, &found.variations)
            .map_err(|e| at_font.error(Problem::Text(e.to_string())))?;
        let font_ref = u32::try_from(found.face.0).map(FontRef::new).map_err(|_| {
            at_font.error(Problem::Text("the collection has too many faces".into()))
        })?;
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
            synthetic_bold: text.font.weight >= 600.0 && info.weight <= 500.0 && !has_axis(b"wght"),
            synthetic_italic: italic
                && matches!(info.style, FontStyle::Normal)
                && !has_axis(b"slnt")
                && !has_axis(b"ital"),
            font: found.font,
            coordinates,
        });
        shapers.push(shaper);
    }

    // One span, one style: the box's whole text.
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
        if cut {
            options.ellipsis = Some(ELLIPSIS.to_owned());
        }
    }
    options.shape.direction = match text.direction {
        Direction::Auto => None,
        Direction::Ltr => Some(otf_fonts_shape::Direction::LeftToRight),
        Direction::Rtl => Some(otf_fonts_shape::Direction::RightToLeft),
    };
    let base = otf_fonts_layout::Style::new(&shapers, size);
    let spans: Vec<Span<'_>> = if text.text.is_empty() {
        Vec::new()
    } else {
        vec![Span::text(0..text.text.len(), base)]
    };
    let layout = layout_spans(&text.text, &base, &spans, &[], &options)
        .map_err(|e| at.field("text").error(Problem::Text(e.to_string())))?;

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
        faces,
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
    let mode = text
        .mode
        .or(match (style.fill.is_some(), style.stroke.is_some()) {
            (true, true) => Some(TextRenderMode::FillStroke),
            (true, false) => Some(TextRenderMode::Fill),
            (false, true) => Some(TextRenderMode::Stroke),
            (false, false) => None,
        });
    // Faded to nothing, a box draws nothing; its clip and its unseen text
    // are not drawn in the first place.
    let shown = style.opacity > 0.0;
    let boxed = shown && (text.background.is_some() || !style.shadows.is_empty());
    let inked = mode.filter(|mode| shown && (mode.fills() || mode.strokes()));
    let clips = mode.is_some_and(TextRenderMode::clips);
    let hidden = mode == Some(TextRenderMode::Invisible);
    if !boxed && inked.is_none() && !clips && !hidden {
        return Ok(false);
    }
    let transform = style.transform.then(outer);
    if let Some(tag) = &text.tag {
        crate::build::push_tag(sb, tag)?;
    }
    let layered = (boxed || inked.is_some())
        && (style.opacity < 1.0 || style.blend != otf_2d_engine_color::BlendMode::SrcOver);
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
    let unpainted = Runs {
        transform,
        fill: Paint::hex(0x000000ff),
        stroke: None,
        mode: TextRenderMode::Invisible,
        options,
        sourced: true,
    };
    let mut drawn = 0;
    if let Some(mode) = inked {
        let runs = Runs {
            fill: match &style.fill {
                Some(fill) if mode.fills() => paint(sb, fill, enc)?,
                _ => Paint::hex(0x000000ff),
            },
            stroke: match &style.stroke {
                Some(stroke) if mode.strokes() => Some((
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
            // A run inside the box's own layer cannot clip outside it.
            mode: match mode {
                TextRenderMode::FillClip if layered => TextRenderMode::Fill,
                TextRenderMode::StrokeClip if layered => TextRenderMode::Stroke,
                TextRenderMode::FillStrokeClip if layered => TextRenderMode::FillStroke,
                mode => mode,
            },
            ..unpainted.clone()
        };
        drawn = draw_runs(sb, text, laid, &runs)?;
    }
    if layered {
        sb.pop_layer()?;
    }
    if hidden {
        draw_runs(sb, text, laid, &unpainted)?;
    } else if clips && (layered || inked.is_none()) {
        let runs = Runs {
            mode: TextRenderMode::Clip,
            // The text is in the scene once: where it is drawn, if it is.
            sourced: inked.is_none(),
            ..unpainted
        };
        drawn = draw_runs(sb, text, laid, &runs)?;
    }
    if text.tag.is_some() {
        sb.pop_tag()?;
    }
    Ok(clips && drawn > 0)
}

/// How a text box's glyph runs are encoded.
#[derive(Clone)]
struct Runs {
    transform: Affine,
    fill: Paint,
    stroke: Option<(StrokeStyle, Paint)>,
    mode: TextRenderMode,
    options: DrawOptions,
    /// Whether they carry their source text.
    sourced: bool,
}

/// One glyph run per laid-out run, each with its source text as per-glyph
/// clusters, so a vector writer can make it searchable. Says how many.
fn draw_runs(
    sb: &mut SceneBuilder<'_>,
    text: &TextBox,
    laid: &Laid,
    how: &Runs,
) -> Result<usize, EncodeError> {
    let (ox, oy) = laid.origin;
    let mut drawn = 0;
    let mut glyphs = Vec::new();
    let mut clusters = Vec::new();
    for run in laid.layout.lines.iter().flat_map(|line| &line.runs) {
        let Some(face) = laid.faces.get(run.font) else {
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
            SourceText::with_clusters(&text.text, &clusters)
        };
        sb.add_font(face.font_ref, face.identity())?;
        sb.draw_text_run(&TextRun {
            transform: how.transform,
            options: glyph_options,
            text: how.sourced.then_some(source),
            draw: how.options,
            mode: how.mode,
            stroke: how.stroke.as_ref().map(|(style, paint)| (style, paint)),
            ..TextRun::new(face.font_ref, text.font.size, &how.fill, &glyphs)
        })?;
        drawn += 1;
    }
    Ok(drawn)
}
