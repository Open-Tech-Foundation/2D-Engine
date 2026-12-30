//! Checking a drawing and encoding it into a scene (Doc 05 §4).
//!
//! Two passes over the same tree: [`check`] proves every field sound before
//! anything is encoded (Doc 05 D3), then [`encode`] maps each step onto
//! `SceneBuilder` calls. Both carry a [`Trail`], so an error names its field.

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, ColorStop, ContentTag, Dash, DrawOptions, EncodeError, FillRule, Join,
    LayerOptions, MAX_LAYER_DEPTH, MAX_PATTERN_DEPTH, MAX_PATTERN_OVERLAP, MAX_TAG_DEPTH, Paint,
    PaintColor, PatternRef, Scene, SceneBuilder, StopsRef, StrokeStyle, TextRenderMode, Tiling,
    TransformRef,
};

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crate::css::SyntaxError;
use crate::error::{BuildError, Problem, Trail};
use crate::model::{
    ClipShape, Drawing, DropShadow, Fill, Fit, Ink, PathData, Pattern, Radius, Shadow, Step, Stop,
    Stroke, Style, Tag, TextBox,
};
use crate::resources::Resources;
use crate::svg::{PathError, parse_path, parse_path_limited};
use crate::text::{Laid, encode_text, lay_out};

/// How much a drawing may ask for (Doc 05 D4).
///
/// Drawings often come from JSON over the network; these bound the work one
/// can cause. Every limit is checked before anything is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Steps in the whole drawing, those inside groups included, and those
    /// inside a pattern once for each fill that uses it.
    pub steps: usize,
    /// How deep groups and patterns may nest. Never more than [`Limits::MAX_DEPTH`],
    /// whatever is set here.
    pub depth: usize,
    /// Commands in one path, a line's points included.
    pub path_commands: usize,
    /// Stops in one gradient.
    pub stops: usize,
    /// Characters in one text box, its spans included.
    pub text: usize,
    /// Spans in one text box.
    pub spans: usize,
    /// Steps laying out one text box may take, where a step is about a byte
    /// of text each time it is looked at: ordinary text takes two to four a
    /// byte. The same box takes the same steps on any machine. Raise it
    /// along with [`text`](Self::text).
    pub text_work: u64,
    /// Shadows on one box, on one group, or of one box's text.
    pub shadows: usize,
}

impl Limits {
    /// The deepest groups may nest, whatever [`Limits::depth`] says: one less
    /// than the scene's [`MAX_LAYER_DEPTH`] and [`MAX_TAG_DEPTH`]. Each group
    /// opens at most one layer and one tag, and a step inside the innermost
    /// may open one more of each, so a drawing within it always fits the
    /// scene and is never refused halfway through encoding. The one step that
    /// opens two layers, a faded text box whose text has shadows, is refused
    /// inside the deepest.
    pub const MAX_DEPTH: usize = {
        let scene = if MAX_LAYER_DEPTH < MAX_TAG_DEPTH {
            MAX_LAYER_DEPTH
        } else {
            MAX_TAG_DEPTH
        };
        scene as usize - 1
    };
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            steps: 10_000,
            depth: 32,
            path_commands: 100_000,
            stops: 256,
            text: 10_000,
            spans: 1_000,
            text_work: otf_fonts_layout::LayoutOptions::DEFAULT_MAX_WORK,
            shadows: 64,
        }
    }
}

/// Checks `drawing` and appends it to `scene`.
///
/// A drawing composites in gamma-encoded sRGB, as Canvas 2D and CSS do:
/// `build` declares `BlendSpace::Srgb` on the scene (D-100).
///
/// Every field is checked first; on a validation error nothing is added to
/// the scene. A scene that already records another face under a font
/// handle the drawing's text uses is refused the same way, with
/// [`Problem::Encode`] holding `EncodeError::FontConflict` (D-97); so is a
/// scene that already holds content blending in linear light, with
/// `EncodeError::BlendSpaceTooLate`. The only
/// error that can follow a successful check is [`Problem::Encode`], when
/// the scene runs out of room, and then the scene holds the steps before
/// the one named.
pub fn build(
    drawing: &Drawing,
    scene: &mut Scene,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<(), BuildError> {
    let laid = check_and_lay_out(drawing, resources, limits)?;
    if let Some(error) = crate::text::font_conflict(laid.values(), scene) {
        return Err(Trail::ROOT.error(Problem::Encode(error)));
    }
    let mut sb = SceneBuilder::new(scene);
    // A drawing composites as Canvas 2D and CSS do (D-100). Refused before
    // anything is added when the scene already holds content in another
    // space.
    sb.set_blend_space(BlendSpace::Srgb)
        .map_err(|error| Trail::ROOT.error(Problem::Encode(error)))?;
    let enc = Encoding {
        resources,
        laid: &laid,
        patterns: RefCell::default(),
    };
    encode(drawing, &enc, &mut sb)?;
    sb.finish()
        .map_err(|error| Trail::ROOT.error(Problem::Encode(error)))
}

/// Checks `drawing` without building it: what [`build`] would refuse, it
/// refuses here.
pub fn check(
    drawing: &Drawing,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<(), BuildError> {
    check_and_lay_out(drawing, resources, limits).map(|_| ())
}

/// Text boxes laid out while checked, by the address of their box in the
/// drawing, which neither pass moves.
type LaidOut = HashMap<*const TextBox, Laid>;

fn check_and_lay_out(
    drawing: &Drawing,
    resources: &Resources<'_>,
    limits: &Limits,
) -> Result<LaidOut, BuildError> {
    let root = Trail::ROOT;
    positive(drawing.width, &root.field("width"))?;
    positive(drawing.height, &root.field("height"))?;
    let mut walk = Walk {
        resources,
        limits,
        laid: HashMap::new(),
        count: 0,
        depth: 0,
        patterns: 0,
        uncolored: false,
    };
    if let Some(fill) = &drawing.background {
        check_fill(fill, &root.field("background"), &mut walk)?;
    }
    check_steps(&drawing.steps, &root.field("steps"), &mut walk)?;
    Ok(walk.laid)
}

/// What every check further down needs, and what it lays out.
struct Walk<'w, 'r> {
    resources: &'w Resources<'r>,
    limits: &'w Limits,
    laid: LaidOut,
    /// Steps seen, those in groups and patterns included.
    count: usize,
    /// Groups and patterns around the current step.
    depth: usize,
    /// Patterns around it, and whether one is uncoloured.
    patterns: usize,
    uncolored: bool,
}

// ------------------------------------------------------------ checking

pub(crate) fn finite(value: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(at.error(Problem::NotFinite))
    }
}

pub(crate) fn non_negative(value: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    finite(value, at)?;
    if value < 0.0 {
        Err(at.error(Problem::Negative))
    } else {
        Ok(())
    }
}

pub(crate) fn positive(value: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    finite(value, at)?;
    if value > 0.0 {
        Ok(())
    } else {
        Err(at.error(Problem::NotPositive))
    }
}

fn fraction(value: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    finite(value, at)?;
    if (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(at.error(Problem::NotAFraction))
    }
}

fn point(value: Point, at: &Trail<'_>) -> Result<(), BuildError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(at.error(Problem::NotFinite))
    }
}

fn transform(value: Affine, at: &Trail<'_>) -> Result<(), BuildError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(at.error(Problem::NotFinite))
    }
}

fn rgb(value: Color, at: &Trail<'_>) -> Result<(), BuildError> {
    for component in [value.r, value.g, value.b] {
        finite(component, at)?;
    }
    fraction(value.a, at)
}

fn cmyk(value: Cmyk, at: &Trail<'_>) -> Result<(), BuildError> {
    for component in [value.c, value.m, value.y, value.k, value.a] {
        fraction(component, at)?;
    }
    Ok(())
}

fn process(value: ProcessColor, at: &Trail<'_>) -> Result<(), BuildError> {
    match value {
        ProcessColor::Rgb(value) => rgb(value, at),
        ProcessColor::Cmyk(value) => cmyk(value, at),
    }
}

fn ink(value: &Ink, at: &Trail<'_>) -> Result<(), BuildError> {
    match value {
        Ink::Rgb(value) => rgb(*value, at),
        Ink::Cmyk(value) => cmyk(*value, at),
        Ink::Spot {
            name,
            tint,
            alternate,
        } => {
            if name.is_empty() {
                return Err(at.field("name").error(Problem::Empty));
            }
            fraction(*tint, &at.field("tint"))?;
            process(*alternate, &at.field("alternate"))
        }
    }
}

fn check_tag(tag: &Tag, at: &Trail<'_>, walk: &Walk<'_, '_>) -> Result<(), BuildError> {
    if walk.patterns > 0 {
        return Err(at.error(Problem::NotInPattern { what: "tag" }));
    }
    // Match `ContentTag::is_named`: a role or an ID must be present *and*
    // non-empty, or `SceneBuilder::push_tag` would refuse it after part of the
    // drawing was already encoded.
    let named = tag.role.as_deref().is_some_and(|role| !role.is_empty())
        || tag.id.as_deref().is_some_and(|id| !id.is_empty());
    if named {
        Ok(())
    } else {
        Err(at.error(Problem::EmptyTag))
    }
}

fn check_steps(steps: &[Step], at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    let limits = walk.limits;
    let depth = walk.depth;
    for (index, step) in steps.iter().enumerate() {
        let at = at.index(index);
        walk.count += 1;
        if walk.count > limits.steps {
            return Err(at.error(Problem::TooMany {
                limit: limits.steps,
            }));
        }
        check_step(step, &at, walk)?;
        // The steps after a text clip are in a layer of its own.
        if let Step::Text(text) = step
            && text.mode.is_some_and(TextRenderMode::clips)
        {
            check_depth(&at, walk)?;
            walk.depth += 1;
        }
    }
    walk.depth = depth;
    Ok(())
}

/// Checks one step. Only a group recurses, and it is checked apart from the
/// other kinds: one function holding every kind's locals would cost a deep
/// drawing kilobytes of stack at each level, and overflow a thread's in a
/// debug build.
fn check_step(step: &Step, at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    match step {
        Step::Group { .. } => check_group(step, at, walk),
        _ => check_leaf(step, at, walk),
    }
}

/// [`check_step`] for a group.
#[inline(never)]
fn check_group(step: &Step, at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    let Step::Group { steps, .. } = step else {
        return Ok(());
    };
    check_depth(at, walk)?;
    check_group_fields(step, at, walk)?;
    walk.depth += 1;
    check_steps(steps, &at.field("steps"), walk)?;
    walk.depth -= 1;
    Ok(())
}

/// A group's own fields, its steps aside.
#[inline(never)]
fn check_group_fields(
    step: &Step,
    at: &Trail<'_>,
    walk: &mut Walk<'_, '_>,
) -> Result<(), BuildError> {
    let Step::Group {
        steps: _,
        transform: group_transform,
        opacity,
        blend: _,
        isolated: _,
        knockout: _,
        shadows,
        clip,
        tag,
    } = step
    else {
        return Ok(());
    };
    transform(*group_transform, &at.field("transform"))?;
    fraction(*opacity, &at.field("opacity"))?;
    check_drop_shadows(shadows, &at.field("shadows"), walk.limits)?;
    if let Some(clip) = clip {
        check_clip(clip, &at.field("clip"), walk.limits)?;
    }
    if let Some(tag) = tag {
        check_tag(tag, &at.field("tag"), walk)?;
    }
    Ok(())
}

/// [`check_step`] for a step that holds no others.
#[inline(never)]
fn check_leaf(step: &Step, at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    let limits = walk.limits;
    match step {
        Step::Rect {
            x,
            y,
            width,
            height,
            radius,
            style,
        } => {
            check_rect(*x, *y, *width, *height, radius, at)?;
            check_style(style, &at.field("style"), walk)
        }
        Step::Ellipse {
            cx,
            cy,
            rx,
            ry,
            style,
        } => {
            check_ellipse(*cx, *cy, *rx, *ry, at)?;
            no_shadows(style, "ellipse", at)?;
            check_style(style, &at.field("style"), walk)
        }
        Step::Line { points, style } => {
            let at_points = at.field("points");
            if points.len() < 2 {
                return Err(at_points.error(Problem::TooFewPoints));
            }
            if points.len() > limits.path_commands {
                return Err(at_points.error(Problem::TooMany {
                    limit: limits.path_commands,
                }));
            }
            for (index, p) in points.iter().enumerate() {
                point(*p, &at_points.index(index))?;
            }
            if style.fill.is_some() {
                return Err(at.field("style").field("fill").error(Problem::FillOnLine));
            }
            no_shadows(style, "line", at)?;
            check_style(style, &at.field("style"), walk)
        }
        Step::Path { data, style } => {
            check_path_data(data, &at.field("data"), limits)?;
            no_shadows(style, "path", at)?;
            check_style(style, &at.field("style"), walk)
        }
        Step::Text(text) => {
            let laid = lay_out(text, at, walk.resources, limits)?;
            if let Some(fill) = &text.background {
                check_fill(fill, &at.field("background"), walk)?;
            }
            let at_style = at.field("style");
            check_style(&text.style, &at_style, walk)?;
            for (index, span) in text.spans.iter().enumerate() {
                let at_spans = at.field("spans");
                let at = at_spans.index(index);
                if let Some(fill) = &span.fill {
                    check_fill(fill, &at.field("fill"), walk)?;
                }
                if let Some(stroke) = &span.stroke {
                    check_stroke(stroke, &at.field("stroke"), walk)?;
                }
            }
            if let Some(mode) = text.mode {
                check_mode(text, mode, at)?;
            }
            check_drop_shadows(&text.text_shadows, &at.field("text_shadows"), limits)?;
            let limit = Limits::MAX_DEPTH;
            if !text.text_shadows.is_empty() && layered(&text.style) && walk.depth >= limit {
                return Err(at.error(Problem::TooDeep { limit }));
            }
            if let Some(tag) = &text.tag {
                check_tag(tag, &at.field("tag"), walk)?;
            }
            walk.laid.insert(text, laid);
            Ok(())
        }
        Step::Image {
            image,
            x,
            y,
            width,
            height,
            fit: _,
            radius,
            opacity,
            sampling: _,
            tag,
        } => {
            if walk.uncolored {
                return Err(at.error(Problem::NotInUncolored { what: "an image" }));
            }
            match walk.resources.image_size(*image) {
                Some((w, h)) if w > 0 && h > 0 => {}
                _ => return Err(at.field("image").error(Problem::NoImage)),
            }
            check_rect(*x, *y, *width, *height, radius, at)?;
            fraction(*opacity, &at.field("opacity"))?;
            if let Some(tag) = tag {
                check_tag(tag, &at.field("tag"), walk)?;
            }
            Ok(())
        }
        Step::Group { .. } => Ok(()),
    }
}

/// Whether every piece of a text box has the paints its mode names. The
/// box's own style is asked first: what it has, every span has.
fn check_mode(text: &TextBox, mode: TextRenderMode, at: &Trail<'_>) -> Result<(), BuildError> {
    let missing = |fill: bool, stroke: bool| match () {
        () if mode.fills() && !fill => Some("fill"),
        () if mode.strokes() && !stroke => Some("stroke"),
        () => None,
    };
    let (fill, stroke) = (text.style.fill.is_some(), text.style.stroke.is_some());
    if (text.spans.is_empty() || !text.text.is_empty())
        && let Some(what) = missing(fill, stroke)
    {
        let at = at.field("style");
        return Err(at.field(what).error(Problem::ModeNeeds { what }));
    }
    for (index, span) in text.spans.iter().enumerate() {
        let (fill, stroke) = (fill || span.fill.is_some(), stroke || span.stroke.is_some());
        if let Some(what) = missing(fill, stroke) {
            let at = at.field("spans");
            let at = at.index(index);
            return Err(at.field(what).error(Problem::ModeNeeds { what }));
        }
    }
    Ok(())
}

/// Whether the current step may hold steps of its own.
fn check_depth(at: &Trail<'_>, walk: &Walk<'_, '_>) -> Result<(), BuildError> {
    let limit = walk.limits.depth.min(Limits::MAX_DEPTH);
    if walk.depth >= limit {
        return Err(at.error(Problem::TooDeep { limit }));
    }
    Ok(())
}

fn check_rect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: &Radius,
    at: &Trail<'_>,
) -> Result<(), BuildError> {
    finite(x, &at.field("x"))?;
    finite(y, &at.field("y"))?;
    non_negative(width, &at.field("width"))?;
    non_negative(height, &at.field("height"))?;
    let at = at.field("radius");
    match *radius {
        Radius::None => Ok(()),
        Radius::All(r) => non_negative(r, &at),
        Radius::Each { tl, tr, br, bl } => {
            non_negative(tl, &at.field("tl"))?;
            non_negative(tr, &at.field("tr"))?;
            non_negative(br, &at.field("br"))?;
            non_negative(bl, &at.field("bl"))
        }
    }
}

fn check_ellipse(cx: f32, cy: f32, rx: f32, ry: f32, at: &Trail<'_>) -> Result<(), BuildError> {
    finite(cx, &at.field("cx"))?;
    finite(cy, &at.field("cy"))?;
    non_negative(rx, &at.field("rx"))?;
    non_negative(ry, &at.field("ry"))
}

fn check_path_data(data: &PathData, at: &Trail<'_>, limits: &Limits) -> Result<(), BuildError> {
    let too_many = || {
        at.error(Problem::TooMany {
            limit: limits.path_commands,
        })
    };
    let parsed;
    let path = match data {
        PathData::Path(path) => {
            if path.verbs().len() > limits.path_commands {
                return Err(too_many());
            }
            path
        }
        // The limit counts the commands written; an arc becomes up to four
        // curves, which is bounded and not the caller's to count.
        PathData::Svg(text) => {
            parsed =
                parse_path_limited(text, limits.path_commands).map_err(|error| match error {
                    PathError::TooMany => too_many(),
                    PathError::Syntax(SyntaxError { offset, reason }) => {
                        at.error(Problem::Syntax { offset, reason })
                    }
                })?;
            &parsed
        }
    };
    if !path.is_finite() {
        return Err(at.error(Problem::NotFinite));
    }
    Ok(())
}

/// The path `data` describes. Checked already, so SVG data parses; were it
/// somehow not to, the result is empty and draws nothing.
fn path_of(data: &PathData) -> Cow<'_, Path> {
    match data {
        PathData::Path(path) => Cow::Borrowed(path),
        PathData::Svg(text) => Cow::Owned(parse_path(text).unwrap_or_default()),
    }
}

fn check_clip(clip: &ClipShape, at: &Trail<'_>, limits: &Limits) -> Result<(), BuildError> {
    match clip {
        ClipShape::Rect {
            x,
            y,
            width,
            height,
            radius,
        } => check_rect(*x, *y, *width, *height, radius, at),
        ClipShape::Ellipse { cx, cy, rx, ry } => check_ellipse(*cx, *cy, *rx, *ry, at),
        ClipShape::Path(data) => check_path_data(data, at, limits),
    }
}

fn check_style(style: &Style, at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    let limits = walk.limits;
    if let Some(fill) = &style.fill {
        check_fill(fill, &at.field("fill"), walk)?;
    }
    if let Some(stroke) = &style.stroke {
        check_stroke(stroke, &at.field("stroke"), walk)?;
    }
    fraction(style.opacity, &at.field("opacity"))?;
    transform(style.transform, &at.field("transform"))?;
    let at = at.field("shadows");
    if style.shadows.len() > limits.shadows {
        return Err(at.error(Problem::TooMany {
            limit: limits.shadows,
        }));
    }
    for (index, shadow) in style.shadows.iter().enumerate() {
        let at = at.index(index);
        finite(shadow.offset_x, &at.field("offset_x"))?;
        finite(shadow.offset_y, &at.field("offset_y"))?;
        non_negative(shadow.blur, &at.field("blur"))?;
        finite(shadow.spread, &at.field("spread"))?;
        ink(&shadow.color, &at.field("color"))?;
    }
    Ok(())
}

pub(crate) fn check_drop_shadows(
    shadows: &[DropShadow],
    at: &Trail<'_>,
    limits: &Limits,
) -> Result<(), BuildError> {
    if shadows.len() > limits.shadows {
        return Err(at.error(Problem::TooMany {
            limit: limits.shadows,
        }));
    }
    for (index, shadow) in shadows.iter().enumerate() {
        let at = at.index(index);
        finite(shadow.offset_x, &at.field("offset_x"))?;
        finite(shadow.offset_y, &at.field("offset_y"))?;
        non_negative(shadow.blur, &at.field("blur"))?;
        ink(&shadow.color, &at.field("color"))?;
    }
    Ok(())
}

/// Refuses box shadows on a step that is not a box.
fn no_shadows(style: &Style, step: &'static str, at: &Trail<'_>) -> Result<(), BuildError> {
    if style.shadows.is_empty() {
        Ok(())
    } else {
        Err(at
            .field("style")
            .field("shadows")
            .error(Problem::ShadowOnStep { step }))
    }
}

fn check_fill(fill: &Fill, at: &Trail<'_>, walk: &mut Walk<'_, '_>) -> Result<(), BuildError> {
    let limits = walk.limits;
    if walk.uncolored {
        let what = match fill {
            Fill::Color(_) => None,
            Fill::Linear { .. } | Fill::Radial { .. } | Fill::Conic { .. } => Some("a gradient"),
            Fill::Pattern { .. } => Some("a pattern"),
        };
        if let Some(what) = what {
            return Err(at.error(Problem::NotInUncolored { what }));
        }
    }
    match fill {
        Fill::Pattern {
            pattern,
            transform: placed,
            color,
        } => {
            transform(*placed, &at.field("transform"))?;
            match color {
                Some(_) if !pattern.uncolored => {
                    return Err(at.field("color").error(Problem::ColorOnPattern));
                }
                None if pattern.uncolored => {
                    return Err(at.field("color").error(Problem::NoPatternColor));
                }
                Some(color) => ink(color, &at.field("color"))?,
                None => {}
            }
            check_pattern(pattern, &at.field("pattern"), walk)
        }
        Fill::Color(value) => ink(value, at),
        Fill::Linear {
            from, to, stops, ..
        } => {
            point(*from, &at.field("from"))?;
            point(*to, &at.field("to"))?;
            check_stops(stops, &at.field("stops"), limits)
        }
        Fill::Radial {
            center,
            radius,
            stops,
            ..
        } => {
            point(*center, &at.field("center"))?;
            non_negative(*radius, &at.field("radius"))?;
            check_stops(stops, &at.field("stops"), limits)
        }
        Fill::Conic {
            center,
            start_angle,
            turns: (first, last),
            stops,
            ..
        } => {
            point(*center, &at.field("center"))?;
            finite(*start_angle, &at.field("start_angle"))?;
            finite(*first, &at.field("turns"))?;
            finite(*last, &at.field("turns"))?;
            check_stops(stops, &at.field("stops"), limits)
        }
    }
}

fn check_pattern(
    pattern: &Pattern,
    at: &Trail<'_>,
    walk: &mut Walk<'_, '_>,
) -> Result<(), BuildError> {
    finite(pattern.x, &at.field("x"))?;
    finite(pattern.y, &at.field("y"))?;
    positive(pattern.width, &at.field("width"))?;
    positive(pattern.height, &at.field("height"))?;
    positive(pattern.x_step, &at.field("x_step"))?;
    positive(pattern.y_step, &at.field("y_step"))?;
    if !tiling(pattern).is_valid() {
        // The only thing left to be wrong is how far tiles overlap.
        let across = Tiling {
            y_step: f64::from(pattern.height),
            ..tiling(pattern)
        };
        let (name, length, step) = if across.is_valid() {
            ("height", pattern.height, pattern.y_step)
        } else {
            ("width", pattern.width, pattern.x_step)
        };
        debug_assert!(length > step);
        return Err(at.field(name).error(Problem::OutOfRange {
            min: 0.0,
            max: step * MAX_PATTERN_OVERLAP as f32,
        }));
    }
    let limit = MAX_PATTERN_DEPTH as usize;
    if walk.patterns >= limit {
        return Err(at.error(Problem::TooDeep { limit }));
    }
    check_depth(at, walk)?;
    let uncolored = walk.uncolored;
    walk.uncolored |= pattern.uncolored;
    walk.patterns += 1;
    walk.depth += 1;
    check_steps(&pattern.steps, &at.field("steps"), walk)?;
    walk.depth -= 1;
    walk.patterns -= 1;
    walk.uncolored = uncolored;
    Ok(())
}

fn tiling(pattern: &Pattern) -> Tiling {
    let (x, y) = (f64::from(pattern.x), f64::from(pattern.y));
    let (width, height) = (f64::from(pattern.width), f64::from(pattern.height));
    Tiling {
        rect: Rect::new(x, y, x + width, y + height),
        x_step: f64::from(pattern.x_step),
        y_step: f64::from(pattern.y_step),
        uncolored: pattern.uncolored,
    }
}

fn check_stops(stops: &[Stop], at: &Trail<'_>, limits: &Limits) -> Result<(), BuildError> {
    if stops.is_empty() {
        return Err(at.error(Problem::NoStops));
    }
    if stops.len() > limits.stops {
        return Err(at.error(Problem::TooMany {
            limit: limits.stops,
        }));
    }
    let mut previous = 0.0;
    for (index, stop) in stops.iter().enumerate() {
        let at = at.index(index);
        let at_offset = at.field("offset");
        fraction(stop.offset, &at_offset)?;
        if stop.offset < previous {
            return Err(at_offset.error(Problem::StopsOutOfOrder));
        }
        previous = stop.offset;
        ink(&stop.color, &at.field("color"))?;
    }
    Ok(())
}

fn check_stroke(
    stroke: &Stroke,
    at: &Trail<'_>,
    walk: &mut Walk<'_, '_>,
) -> Result<(), BuildError> {
    let limits = walk.limits;
    check_fill(&stroke.fill, &at.field("fill"), walk)?;
    non_negative(stroke.width, &at.field("width"))?;
    if let Join::Miter { limit } = stroke.join {
        positive(limit, &at.field("join"))?;
    }
    if let Some(Dash { pattern, offset }) = &stroke.dash {
        let at = at.field("dash");
        finite(*offset, &at.field("offset"))?;
        let at_pattern = at.field("pattern");
        if pattern.len() > limits.path_commands {
            return Err(at_pattern.error(Problem::TooMany {
                limit: limits.path_commands,
            }));
        }
        for (index, length) in pattern.iter().enumerate() {
            non_negative(*length, &at_pattern.index(index))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ encoding

/// What every encoder needs: what checking laid out, and the patterns
/// encoded so far, by the address of each.
pub(crate) struct Encoding<'e, 'r> {
    resources: &'e Resources<'r>,
    laid: &'e LaidOut,
    patterns: RefCell<HashMap<*const Pattern, PatternRef>>,
}

fn encode(
    drawing: &Drawing,
    enc: &Encoding<'_, '_>,
    sb: &mut SceneBuilder<'_>,
) -> Result<(), BuildError> {
    let root = Trail::ROOT;
    if let Some(fill) = &drawing.background {
        let at = root.field("background");
        let area = PathBuilder::new()
            .rect(Rect::new(
                0.0,
                0.0,
                drawing.width as f64,
                drawing.height as f64,
            ))
            .build();
        let paint = paint(sb, fill, enc).map_err(|e| at.error(Problem::Encode(e)))?;
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &area)
            .map_err(|e| at.error(Problem::Encode(e)))?;
    }
    encode_steps(&drawing.steps, Affine::IDENTITY, enc, sb)
        .map_err(|(index, e)| root.field("steps").index(index).error(Problem::Encode(e)))
}

/// Encodes a list of steps, each text clip in it lasting to its end; the
/// error comes with the index of its step.
fn encode_steps(
    steps: &[Step],
    outer: Affine,
    enc: &Encoding<'_, '_>,
    sb: &mut SceneBuilder<'_>,
) -> Result<(), (usize, EncodeError)> {
    let mut clips = 0;
    for (index, step) in steps.iter().enumerate() {
        if encode_step(step, outer, enc, sb).map_err(|e| (index, e))? {
            sb.push_text_clip().map_err(|e| (index, e))?;
            clips += 1;
        }
    }
    for _ in 0..clips {
        sb.pop_layer().map_err(|e| (steps.len() - 1, e))?;
    }
    Ok(())
}

/// Encodes one step. True when what follows it is clipped to its text.
/// Groups are apart from the rest for the reason they are in
/// [`check_step`].
fn encode_step(
    step: &Step,
    outer: Affine,
    enc: &Encoding<'_, '_>,
    sb: &mut SceneBuilder<'_>,
) -> Result<bool, EncodeError> {
    match step {
        Step::Group { .. } => encode_group(step, outer, enc, sb).map(|()| false),
        _ => encode_leaf(step, outer, enc, sb),
    }
}

/// [`encode_step`] for a group.
#[inline(never)]
fn encode_group(
    step: &Step,
    outer: Affine,
    enc: &Encoding<'_, '_>,
    sb: &mut SceneBuilder<'_>,
) -> Result<(), EncodeError> {
    let Step::Group {
        steps,
        transform,
        opacity,
        tag,
        ..
    } = step
    else {
        return Ok(());
    };
    if *opacity <= 0.0 {
        // Faded to nothing: nothing inside can show.
        return Ok(());
    }
    let inner = transform.then(outer);
    // The tag wraps the layer, so a writer sees the whole group, clip and
    // fade included, as one structure element.
    if let Some(tag) = tag {
        push_tag(sb, tag)?;
    }
    let layered = open_group(step, inner, sb)?;
    encode_steps(steps, inner, enc, sb).map_err(|(_, e)| e)?;
    if layered {
        sb.pop_layer()?;
    }
    if tag.is_some() {
        sb.pop_tag()?;
    }
    Ok(())
}

/// Opens the layer a group needs, if it needs one: at full opacity,
/// source-over, unclipped, plain and without shadows, a group is only a
/// transform (D-86).
#[inline(never)]
fn open_group(
    step: &Step,
    transform: Affine,
    sb: &mut SceneBuilder<'_>,
) -> Result<bool, EncodeError> {
    let Step::Group {
        opacity,
        blend,
        isolated,
        knockout,
        shadows,
        clip,
        ..
    } = step
    else {
        return Ok(false);
    };
    let clip = clip.as_ref().map(clip_path);
    let options = LayerOptions {
        blend: *blend,
        alpha: *opacity,
        isolated: *isolated,
        knockout: *knockout,
    };
    let layered = options != LayerOptions::default() || clip.is_some() || !shadows.is_empty();
    if layered {
        let shadows = drop_shadows(sb, shadows)?;
        sb.push_layer_with_shadows(&options, &shadows, transform, clip.as_ref())?;
    }
    Ok(layered)
}

/// Drop shadows as the scene takes them, in the same order.
pub(crate) fn drop_shadows(
    sb: &mut SceneBuilder<'_>,
    shadows: &[DropShadow],
) -> Result<Vec<otf_2d_engine_scene::DropShadow>, EncodeError> {
    shadows
        .iter()
        .map(|shadow| {
            Ok(otf_2d_engine_scene::DropShadow {
                offset: Vec2::new(shadow.offset_x as f64, shadow.offset_y as f64),
                sigma: shadow.blur as f64 / 2.0,
                color: paint_color(sb, &shadow.color)?,
            })
        })
        .collect()
}

/// [`encode_step`] for a step that holds no others.
#[inline(never)]
fn encode_leaf(
    step: &Step,
    outer: Affine,
    enc: &Encoding<'_, '_>,
    sb: &mut SceneBuilder<'_>,
) -> Result<bool, EncodeError> {
    match step {
        Step::Rect {
            x,
            y,
            width,
            height,
            radius,
            style,
        } => shape(
            sb,
            &rect_path(*x, *y, *width, *height, radius),
            Some(rect_box(*x, *y, *width, *height, radius)),
            style,
            outer,
            enc,
        ),
        Step::Ellipse {
            cx,
            cy,
            rx,
            ry,
            style,
        } => shape(
            sb,
            &ellipse_path(*cx, *cy, *rx, *ry),
            None,
            style,
            outer,
            enc,
        ),
        Step::Line { points, style } => {
            let mut builder = PathBuilder::with_capacity(points.len(), points.len());
            for (index, &p) in points.iter().enumerate() {
                if index == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            shape(sb, &builder.build(), None, style, outer, enc)
        }
        Step::Path { data, style } => shape(sb, &path_of(data), None, style, outer, enc),
        // Checked, so laid out; a box missing here would be a bug, and
        // draws nothing rather than panic.
        Step::Text(text) => match enc.laid.get(&core::ptr::from_ref(text)) {
            Some(laid) => return encode_text(sb, text, laid, outer, enc),
            None => Ok(()),
        },
        Step::Image {
            image,
            x,
            y,
            width,
            height,
            fit,
            radius,
            opacity,
            sampling,
            tag,
        } => {
            // Checked: the image is there and has pixels.
            let Some(size) = enc.resources.image_size(*image) else {
                return Ok(false);
            };
            if *opacity <= 0.0 || *width <= 0.0 || *height <= 0.0 {
                return Ok(false);
            }
            let placed = place(size, (*x, *y, *width, *height), *fit);
            let clipped = placed.overflows || *radius != Radius::None;
            if let Some(tag) = tag {
                push_tag(sb, tag)?;
            }
            if clipped {
                let clip = rect_path(*x, *y, *width, *height, radius);
                sb.push_layer(BlendMode::SrcOver, 1.0, outer, Some(&clip))?;
            }
            sb.draw_image(*image, placed.transform.then(outer), *sampling, *opacity)?;
            if clipped {
                sb.pop_layer()?;
            }
            if tag.is_some() {
                sb.pop_tag()?;
            }
            Ok(())
        }
        Step::Group { .. } => Ok(()),
    }
    .map(|()| false)
}

pub(crate) fn push_tag(sb: &mut SceneBuilder<'_>, tag: &Tag) -> Result<(), EncodeError> {
    sb.push_tag(&ContentTag {
        role: tag.role.as_deref(),
        id: tag.id.as_deref(),
        alt: tag.alt.as_deref(),
        lang: tag.lang.as_deref(),
    })
}

/// Where an image lands in its box.
struct Placed {
    /// Image pixels to the box's space.
    transform: Affine,
    /// Whether it reaches past the box, so must be clipped to it.
    overflows: bool,
}

/// Fits an image of `size` pixels into `area` as CSS `object-fit` does,
/// centred (`object-position: 50% 50%`).
fn place(size: (u32, u32), area: (f32, f32, f32, f32), fit: Fit) -> Placed {
    let (image_width, image_height) = (size.0 as f64, size.1 as f64);
    let (x, y, width, height) = (area.0 as f64, area.1 as f64, area.2 as f64, area.3 as f64);
    let (across, down) = (width / image_width, height / image_height);
    let (sx, sy) = match fit {
        Fit::Fill => (across, down),
        Fit::Contain => (across.min(down), across.min(down)),
        Fit::Cover => (across.max(down), across.max(down)),
        Fit::None => (1.0, 1.0),
    };
    let (placed_width, placed_height) = (image_width * sx, image_height * sy);
    // A placement that reaches past the box by less than this is rounding,
    // not overflow: a cover fit of an image with the box's own shape.
    let slack = 1e-9 * width.max(height).max(1.0);
    Placed {
        transform: Affine::scale_non_uniform(sx, sy).then(Affine::translate(Vec2::new(
            x + (width - placed_width) / 2.0,
            y + (height - placed_height) / 2.0,
        ))),
        overflows: placed_width > width + slack || placed_height > height + slack,
    }
}

/// Draws the shadows of `boxed` that are `inset`, or those that are not,
/// in CSS's order: the first in the list on top, so the last first.
pub(crate) fn shadows(
    sb: &mut SceneBuilder<'_>,
    shadows: &[Shadow],
    inset: bool,
    (rect, radii): (Rect, RectRadii),
    transform: Affine,
) -> Result<(), EncodeError> {
    for shadow in shadows.iter().rev().filter(|shadow| shadow.inset == inset) {
        let item = BoxShadow {
            offset: Vec2::new(shadow.offset_x as f64, shadow.offset_y as f64),
            blur: shadow.blur as f64,
            spread: shadow.spread as f64,
            inset,
            ..BoxShadow::new(rect, radii)
        };
        let color = paint_color(sb, &shadow.color)?;
        sb.box_shadow(&item, transform, color)?;
    }
    Ok(())
}

/// Whether a step is drawn in a layer of its own.
pub(crate) fn layered(style: &Style) -> bool {
    style.opacity < 1.0 || style.blend != BlendMode::SrcOver
}

/// Fills then strokes `path`, faded as one when the style has opacity, with
/// the shadows of `boxed` when the shape is a box.
fn shape(
    sb: &mut SceneBuilder<'_>,
    path: &Path,
    boxed: Option<(Rect, RectRadii)>,
    style: &Style,
    outer: Affine,
    enc: &Encoding<'_, '_>,
) -> Result<(), EncodeError> {
    let empty = style.fill.is_none() && style.stroke.is_none() && style.shadows.is_empty();
    if style.opacity <= 0.0 || empty {
        return Ok(());
    }
    let transform = style.transform.then(outer);
    let layered = layered(style);
    if layered {
        sb.push_layer(style.blend, style.opacity, Affine::IDENTITY, None)?;
    }
    let options = style
        .overprint
        .map_or_else(DrawOptions::default, DrawOptions::overprint);
    if let Some(boxed) = boxed {
        shadows(sb, &style.shadows, false, boxed, transform)?;
    }
    if let Some(fill) = &style.fill {
        let paint = paint(sb, fill, enc)?;
        sb.fill_with(FillRule::NonZero, transform, &paint, path, &options)?;
    }
    if let Some(boxed) = boxed {
        shadows(sb, &style.shadows, true, boxed, transform)?;
    }
    if let Some(stroke) = &style.stroke {
        let paint = paint(sb, &stroke.fill, enc)?;
        let stroke_style = StrokeStyle {
            width: stroke.width,
            join: stroke.join,
            start_cap: stroke.cap,
            end_cap: stroke.cap,
            dash: stroke.dash.clone(),
        };
        sb.stroke_with(&stroke_style, transform, &paint, path, &options)?;
    }
    if layered {
        sb.pop_layer()?;
    }
    Ok(())
}

pub(crate) fn paint(
    sb: &mut SceneBuilder<'_>,
    fill: &Fill,
    enc: &Encoding<'_, '_>,
) -> Result<Paint, EncodeError> {
    Ok(match fill {
        Fill::Pattern {
            pattern,
            transform,
            color,
        } => {
            let key = Arc::as_ptr(pattern);
            let held = enc.patterns.borrow().get(&key).copied();
            let pattern = match held {
                Some(held) => held,
                None => {
                    sb.push_pattern(&tiling(pattern))?;
                    encode_steps(&pattern.steps, Affine::IDENTITY, enc, sb).map_err(|(_, e)| e)?;
                    let made = sb.pop_pattern()?;
                    enc.patterns.borrow_mut().insert(key, made);
                    made
                }
            };
            Paint::Pattern {
                pattern,
                transform: match transform.is_identity() {
                    true => TransformRef::NONE,
                    false => sb.intern_transform(*transform)?,
                },
                color: match color {
                    Some(color) => Some(paint_color(sb, color)?),
                    None => None,
                },
            }
        }
        Fill::Color(color) => Paint::Solid(paint_color(sb, color)?),
        Fill::Linear {
            from,
            to,
            stops,
            extend,
        } => Paint::LinearGradient {
            start: *from,
            end: *to,
            stops: intern(sb, stops)?,
            extend: *extend,
        },
        Fill::Radial {
            center,
            radius,
            stops,
            extend,
        } => Paint::RadialGradient {
            center: *center,
            radius: *radius as f64,
            focal: None,
            stops: intern(sb, stops)?,
            extend: *extend,
        },
        Fill::Conic {
            center,
            start_angle,
            turns: (first, last),
            stops,
            extend,
        } => Paint::ConicGradient {
            center: *center,
            start_angle: f64::from(*start_angle),
            turns: (f64::from(*first), f64::from(*last)),
            stops: intern(sb, stops)?,
            extend: *extend,
        },
    })
}

fn paint_color(sb: &mut SceneBuilder<'_>, color: &Ink) -> Result<PaintColor, EncodeError> {
    Ok(match color {
        Ink::Rgb(color) => PaintColor::Process(ProcessColor::Rgb(*color)),
        Ink::Cmyk(color) => PaintColor::Process(ProcessColor::Cmyk(*color)),
        Ink::Spot {
            name,
            tint,
            alternate,
        } => PaintColor::Spot {
            spot: sb.spot(name)?,
            tint: *tint,
            alternate: *alternate,
        },
    })
}

fn intern(sb: &mut SceneBuilder<'_>, stops: &[Stop]) -> Result<StopsRef, EncodeError> {
    let mut colors = Vec::with_capacity(stops.len());
    for stop in stops {
        colors.push(ColorStop::new(stop.offset, paint_color(sb, &stop.color)?));
    }
    sb.intern_stops(&colors)
}

fn rect_box(x: f32, y: f32, width: f32, height: f32, radius: &Radius) -> (Rect, RectRadii) {
    let (x, y) = (x as f64, y as f64);
    let rect = Rect::new(x, y, x + width as f64, y + height as f64);
    let radii = match *radius {
        Radius::None => RectRadii::ZERO,
        Radius::All(r) => RectRadii::uniform(r as f64),
        Radius::Each { tl, tr, br, bl } => {
            RectRadii::new(tl as f64, tr as f64, br as f64, bl as f64)
        }
    };
    (rect, radii)
}

fn rect_path(x: f32, y: f32, width: f32, height: f32, radius: &Radius) -> Path {
    let (rect, radii) = rect_box(x, y, width, height, radius);
    let mut builder = PathBuilder::new();
    if radii == RectRadii::ZERO {
        builder.rect(rect);
    } else {
        builder.rounded_rect(rect, radii);
    }
    builder.build()
}

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
    PathBuilder::new()
        .ellipse(
            Point::new(cx as f64, cy as f64),
            Vec2::new(rx as f64, ry as f64),
        )
        .build()
}

fn clip_path(clip: &ClipShape) -> Path {
    match clip {
        ClipShape::Rect {
            x,
            y,
            width,
            height,
            radius,
        } => rect_path(*x, *y, *width, *height, radius),
        ClipShape::Ellipse { cx, cy, rx, ry } => ellipse_path(*cx, *cy, *rx, *ry),
        ClipShape::Path(data) => path_of(data).into_owned(),
    }
}
