//! The writer: one pass over the resolved scene's items, in paint order.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use otf_2d_engine_color::{BlendMode, BlendSpace};
use otf_2d_engine_geom::{Affine, CornerRadii, PathEl, Point, Rect, Size, Vec2};
use otf_2d_engine_scene::{
    BoxShadow, Cap, ClipElement, ClipView, DrawItem, Extend, FillRule, FontIdentity, FontRef,
    Items, Join, LayerIndex, LayerShadows, MaskKind, Paint, PaintColor, PathView, PatternRef,
    ResolveParams, ResolvedScene, Resolver, Sampling, Scene, SceneUnit, StrokeView, Tiling,
    TransformRef, VectorBackend, VectorParams,
};

use crate::error::{SvgError, Unsupported};
use crate::format::{
    COORD_PLACES, MATRIX_PLACES, base64, escape, is_name, is_xml_char, num, number,
};
use crate::glyphs::Outlines;
use crate::sources::{EncodedImages, FontSource};

/// Extra stops written between two stops of different alpha, so SVG's
/// straight-alpha interpolation follows the scene's premultiplied one
/// (D-71) to within a code.
const PREMULTIPLIED_STEPS: usize = 16;

/// How the SVG is written, and what the caller lends for it.
#[derive(Clone, Copy, Default)]
#[non_exhaustive]
pub struct SvgOptions<'a> {
    /// The fonts behind the scene's glyph runs. A scene that draws glyphs
    /// needs them; others do not.
    pub fonts: Option<&'a dyn FontSource>,
    /// The image files behind the scene's image draws.
    pub images: Option<&'a dyn EncodedImages>,
    /// Put before every ID the writer makes up (gradients and clips), so
    /// several SVGs can share one HTML page. Empty, or an XML name.
    pub id_prefix: &'a str,
    /// Write content tags that carry a structure role without the role,
    /// instead of refusing them. A role is a PDF structure type, which
    /// SVG 1.1 has no attribute for.
    pub omit_tag_roles: bool,
}

impl<'a> SvgOptions<'a> {
    /// No fonts, no images, no ID prefix.
    pub fn new() -> SvgOptions<'a> {
        SvgOptions::default()
    }

    /// The same, with fonts.
    pub fn with_fonts(mut self, fonts: &'a dyn FontSource) -> SvgOptions<'a> {
        self.fonts = Some(fonts);
        self
    }

    /// The same, with image files.
    pub fn with_images(mut self, images: &'a dyn EncodedImages) -> SvgOptions<'a> {
        self.images = Some(images);
        self
    }

    /// The same, with an ID prefix.
    pub fn with_id_prefix(mut self, prefix: &'a str) -> SvgOptions<'a> {
        self.id_prefix = prefix;
        self
    }

    /// The same, writing tags without their roles.
    pub fn omitting_tag_roles(mut self) -> SvgOptions<'a> {
        self.omit_tag_roles = true;
        self
    }
}

impl core::fmt::Debug for SvgOptions<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SvgOptions")
            .field("fonts", &self.fonts.is_some())
            .field("images", &self.images.is_some())
            .field("id_prefix", &self.id_prefix)
            .field("omit_tag_roles", &self.omit_tag_roles)
            .finish()
    }
}

/// Writes `scene` as an SVG 1.1 document of `extent`, in the scene's unit.
///
/// The scene is resolved with nothing culled, so a draw outside the extent
/// is still written. On error nothing is returned: there is no partial
/// document.
pub fn render_svg(
    scene: &Scene,
    extent: Size,
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if !(extent.width.is_finite() && extent.height.is_finite())
        || extent.width <= 0.0
        || extent.height <= 0.0
    {
        return Err(SvgError::InvalidExtent);
    }
    let mut resolver = Resolver::new();
    let params =
        ResolveParams::new(Rect::new(0.0, 0.0, extent.width, extent.height)).without_culling();
    let resolved = resolver.resolve(scene, &params);
    let mut out = String::new();
    SvgWriter::new(*options).emit(&resolved, &mut out, &VectorParams::new(extent))?;
    Ok(out)
}

/// The SVG writer as a [`VectorBackend`]: appends one whole document to a
/// `String`, or nothing on error.
#[derive(Debug, Clone, Copy, Default)]
pub struct SvgWriter<'a> {
    options: SvgOptions<'a>,
}

impl<'a> SvgWriter<'a> {
    /// A writer with `options`.
    pub fn new(options: SvgOptions<'a>) -> SvgWriter<'a> {
        SvgWriter { options }
    }
}

impl VectorBackend for SvgWriter<'_> {
    type Sink = String;
    type Error = SvgError;

    fn emit(
        &mut self,
        resolved: &ResolvedScene<'_>,
        sink: &mut String,
        params: &VectorParams,
    ) -> Result<(), SvgError> {
        let extent = params.extent;
        if !(extent.width.is_finite() && extent.height.is_finite())
            || extent.width <= 0.0
            || extent.height <= 0.0
        {
            return Err(SvgError::InvalidExtent);
        }
        let unit = resolved.physical_unit()?;
        let prefix = self.options.id_prefix;
        if !prefix.is_empty() && !is_name(prefix) {
            return Err(SvgError::InvalidIdPrefix);
        }
        let mut doc = Document {
            resolved,
            options: &self.options,
            taken: tag_ids(resolved)?,
            next_id: 0,
            defs: String::new(),
            body: String::new(),
            gradients: HashMap::new(),
            patterns: Vec::new(),
            masks: Vec::new(),
            stencil: None,
            faces: Vec::new(),
            item: 0,
        };
        let mut items = resolved.items();
        while let Some(item) = items.next() {
            doc.item(item, &items)?;
            doc.item += 1;
        }

        let suffix = match unit {
            SceneUnit::Point => "pt",
            SceneUnit::Millimeter => "mm",
            // Pixels are SVG's own unit; `Logical` was refused above.
            _ => "",
        };
        let (width, height) = (
            num(extent.width, COORD_PLACES),
            num(extent.height, COORD_PLACES),
        );
        sink.reserve(doc.defs.len() + doc.body.len() + 400);
        sink.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(
            sink,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" \
             width=\"{width}{suffix}\" height=\"{height}{suffix}\" viewBox=\"0 0 {width} {height}\">"
        );
        if !doc.defs.is_empty() {
            sink.push_str("<defs>\n");
            sink.push_str(&doc.defs);
            sink.push_str("</defs>\n");
        }
        sink.push_str(&doc.body);
        sink.push_str("</svg>\n");
        Ok(())
    }
}

/// Whether a knockout layer, whose content is what `items` gives next,
/// looks the same as an ordinary one: when every element after the first is
/// opaque wherever it lies, painting over is replacing. Elements that are
/// layers, and images, whose alpha the scene does not know, are only ever
/// first.
fn paints_over_exactly(resolved: &ResolvedScene<'_>, items: Items<'_>) -> bool {
    let opaque = |paint: &Paint| match *paint {
        Paint::Solid(_) => paint.is_opaque(),
        Paint::LinearGradient { stops, .. }
        | Paint::RadialGradient { stops, .. }
        | Paint::ConicGradient { stops, .. } => resolved
            .stops(stops)
            .all(|stop| Paint::Solid(stop.color).is_opaque()),
        _ => false,
    };
    let (mut depth, mut elements) = (0usize, 0usize);
    for item in items {
        let layer = matches!(item, DrawItem::BeginLayer { .. });
        match &item {
            DrawItem::EndLayer { .. } if depth == 0 => return true,
            DrawItem::EndLayer { .. } => depth -= 1,
            DrawItem::BeginTag { .. } | DrawItem::EndTag => {}
            DrawItem::Glyphs { run, .. } if !run.mode().fills() && !run.mode().strokes() => {}
            // The layer's own mask is no element of it.
            DrawItem::BeginLayer { mask: Some(_), .. } => depth += 1,
            _ => {
                if depth == 0 {
                    elements += 1;
                    let plain = match &item {
                        DrawItem::Glyphs { run, paint, .. } => {
                            (!run.mode().fills() || opaque(paint))
                                && run.stroke().is_none_or(|(_, paint)| opaque(&paint))
                        }
                        DrawItem::Fill { paint, .. }
                        | DrawItem::Stroke { paint, .. }
                        | DrawItem::Shadow { paint, .. } => opaque(paint),
                        _ => false,
                    };
                    if elements > 1 && !plain {
                        return false;
                    }
                }
                depth += usize::from(layer);
            }
        }
    }
    true
}

/// Every content tag's ID, checked: an XML name, and used once.
fn tag_ids(resolved: &ResolvedScene<'_>) -> Result<HashSet<String>, SvgError> {
    let mut ids = HashSet::new();
    for item in resolved.items() {
        if let DrawItem::BeginTag { id: Some(id), .. } = item {
            if !is_name(id) {
                return Err(SvgError::InvalidId(id.into()));
            }
            if !ids.insert(id.to_owned()) {
                return Err(SvgError::DuplicateId(id.into()));
            }
        }
    }
    Ok(ids)
}

/// The mask of an open layer (D-109). Its layer names it before its content
/// is known, so the ID is made up first and the definition written last.
struct OpenMask {
    id: String,
    kind: Option<MaskKind>,
    /// What the document held when the mask opened; its content is written
    /// in the body's place meanwhile.
    body: String,
}

struct Document<'r, 'o> {
    resolved: &'r ResolvedScene<'r>,
    options: &'o SvgOptions<'o>,
    /// IDs already in use: the tags' own, then every one made up.
    taken: HashSet<String>,
    next_id: u32,
    defs: String,
    body: String,
    /// Each gradient written, by its definition, so a repeat shares it.
    gradients: HashMap<String, String>,
    /// Each pattern written, with its placing and colour, and its ID.
    patterns: Vec<(Paint, String)>,
    /// The masks of the open layers that have one, innermost last.
    masks: Vec<OpenMask>,
    /// The colour every solid paint takes, inside an uncoloured pattern
    /// (D-105): its hex, and the alpha the paint's own scales.
    stencil: Option<(String, f32)>,
    /// Fonts at a variation point, resolved once per write.
    faces: Vec<(FontRef, Vec<u32>, Outlines)>,
    /// Which item is being written, for errors.
    item: usize,
}

impl Document<'_, '_> {
    fn refuse(&self, feature: Unsupported) -> SvgError {
        SvgError::Unsupported {
            item: self.item,
            feature,
        }
    }

    /// A new ID no tag uses.
    fn fresh(&mut self, kind: &str) -> String {
        loop {
            let id = format!("{}{kind}{}", self.options.id_prefix, self.next_id);
            self.next_id += 1;
            if self.taken.insert(id.clone()) {
                return id;
            }
        }
    }

    /// Writes `item`; `rest` gives the items after it.
    fn item(&mut self, item: DrawItem<'_>, rest: &Items<'_>) -> Result<(), SvgError> {
        match item {
            DrawItem::Fill {
                rule,
                path,
                transform,
                paint,
                overprint,
                ..
            } => {
                if overprint.is_some() {
                    return Err(self.refuse(Unsupported::Overprint));
                }
                if path.is_empty() {
                    return Ok(());
                }
                let mut attrs = String::new();
                self.transform(&mut attrs, transform)?;
                self.paint(&mut attrs, "fill", &paint)?;
                if rule == FillRule::EvenOdd {
                    attrs.push_str(" fill-rule=\"evenodd\"");
                }
                let d = self.path_data(&path)?;
                let _ = writeln!(self.body, "<path d=\"{d}\"{attrs}/>");
            }
            DrawItem::Stroke {
                style,
                path,
                transform,
                paint,
                overprint,
                ..
            } => {
                if overprint.is_some() {
                    return Err(self.refuse(Unsupported::Overprint));
                }
                if !style.width().is_finite() {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                // Zero or less draws nothing, here as in the renderer.
                if path.is_empty() || style.width() <= 0.0 {
                    return Ok(());
                }
                let mut attrs = String::new();
                self.transform(&mut attrs, transform)?;
                attrs.push_str(" fill=\"none\"");
                self.paint(&mut attrs, "stroke", &paint)?;
                self.stroke_style(&mut attrs, &style)?;
                let d = self.path_data(&path)?;
                let _ = writeln!(self.body, "<path d=\"{d}\"{attrs}/>");
            }
            DrawItem::Glyphs {
                run,
                transform,
                paint,
                overprint,
                ..
            } => {
                // A run that only clips, or stands for its text, draws
                // nothing (D-106); the clip is written with its layer.
                let mode = run.mode();
                if !mode.fills() && !mode.strokes() {
                    return Ok(());
                }
                if overprint.is_some() {
                    return Err(self.refuse(Unsupported::Overprint));
                }
                let stroke = run.stroke().filter(|(style, _)| style.width() > 0.0);
                if let Some((style, _)) = &stroke
                    && !style.width().is_finite()
                {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                let face = self.face(run.font(), run.variations())?;
                let mut d = String::new();
                self.faces[face].2.write_run(&run, self.item, &mut d)?;
                if d.is_empty() {
                    return Ok(());
                }
                let mut place = String::new();
                self.transform(&mut place, transform)?;
                if mode.fills() {
                    let mut attrs = place.clone();
                    self.paint(&mut attrs, "fill", &paint)?;
                    // Synthetic bold widens every stem by a stroke of the run's
                    // paint, round-joined, as the renderer does (D-94).
                    let bold = run.options().synthetic_bold;
                    if !bold.is_finite() {
                        return Err(self.refuse(Unsupported::NonFinite));
                    }
                    if bold > 0.0 {
                        let width = f64::from(bold.min(1.0)) * f64::from(run.size());
                        self.paint(&mut attrs, "stroke", &paint)?;
                        let _ = write!(
                            attrs,
                            " stroke-width=\"{}\" stroke-linejoin=\"round\"",
                            num(width, COORD_PLACES)
                        );
                    }
                    let _ = writeln!(self.body, "<path d=\"{d}\"{attrs}/>");
                }
                if let Some((style, paint)) = &stroke {
                    let mut attrs = place;
                    attrs.push_str(" fill=\"none\"");
                    self.paint(&mut attrs, "stroke", paint)?;
                    self.stroke_style(&mut attrs, style)?;
                    let _ = writeln!(self.body, "<path d=\"{d}\"{attrs}/>");
                }
            }
            DrawItem::Image {
                image,
                transform,
                sampling,
                alpha,
                ..
            } => {
                let file = self
                    .options
                    .images
                    .and_then(|images| images.image(image))
                    .ok_or(SvgError::MissingImage(image))?;
                let media = file.media_type().ok_or(SvgError::InvalidImage(image))?;
                if !alpha.is_finite() {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                let mut attrs = String::new();
                self.transform(&mut attrs, transform)?;
                if alpha < 1.0 {
                    let _ = write!(attrs, " opacity=\"{}\"", num(f64::from(alpha.max(0.0)), 4));
                }
                if sampling == Sampling::Nearest {
                    attrs.push_str(" image-rendering=\"optimizeSpeed\"");
                }
                let _ = write!(
                    self.body,
                    "<image width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\"{attrs} xlink:href=\"data:{media};base64,",
                    file.width, file.height
                );
                base64(&mut self.body, file.bytes);
                self.body.push_str("\"/>\n");
            }
            DrawItem::BeginLayer {
                blend,
                alpha,
                clip,
                mixes,
                isolated,
                knockout,
                masked,
                mask,
                shadows,
                layer,
                ..
            } => {
                if let Some(kind) = mask {
                    // Its layer is open, so it is on the stack.
                    if let Some(open) = self.masks.last_mut() {
                        open.kind = Some(kind);
                        open.body = core::mem::take(&mut self.body);
                    }
                    return Ok(());
                }
                if knockout && !paints_over_exactly(self.resolved, rest.clone()) {
                    return Err(self.refuse(Unsupported::Knockout));
                }
                if !alpha.is_finite() {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                let mut attrs = String::new();
                if let Some(id) = self.clip(&clip)? {
                    let _ = write!(attrs, " clip-path=\"url(#{id})\"");
                }
                if masked {
                    let id = self.fresh("m");
                    let _ = write!(attrs, " mask=\"url(#{id})\"");
                    self.masks.push(OpenMask {
                        id,
                        kind: None,
                        body: String::new(),
                    });
                }
                // Filters come before an element's own clip and mask, and
                // these shadows are cast by what is left after both.
                let mut inside = None;
                if !shadows.is_empty() {
                    let filter = self.drop_shadows(layer, &shadows)?;
                    inside = Some(attrs);
                    attrs = format!(" filter=\"url(#{filter})\"");
                }
                if alpha < 1.0 {
                    let _ = write!(attrs, " opacity=\"{}\"", num(f64::from(alpha.max(0.0)), 4));
                }
                // SVG isolates a group with any of these from what is
                // beneath it, so a blend inside would stop at the group.
                let closes = !attrs.is_empty() || blend != BlendMode::SrcOver;
                if mixes && !isolated && closes {
                    return Err(self.refuse(Unsupported::BlendThroughGroup));
                }
                let mut style = String::new();
                if blend != BlendMode::SrcOver {
                    let _ = write!(style, "mix-blend-mode:{}", blend.css_name());
                }
                if isolated {
                    if !style.is_empty() {
                        style.push(';');
                    }
                    style.push_str("isolation:isolate");
                }
                if !style.is_empty() {
                    let _ = write!(attrs, " style=\"{style}\"");
                }
                let _ = write!(self.body, "<g{attrs}>");
                if let Some(attrs) = inside {
                    let _ = write!(self.body, "<g{attrs}>");
                }
                self.body.push('\n');
            }
            DrawItem::Shadow {
                shadow,
                transform,
                paint,
                ..
            } => self.shadow(&shadow, transform, &paint)?,
            DrawItem::EndLayer { layer } => {
                let layer = self.resolved.layers().get(layer as usize);
                if layer.is_none_or(|layer| layer.mask.is_none()) {
                    let casts = layer.is_some_and(|layer| layer.drop_shadows_len > 0);
                    self.body
                        .push_str(if casts { "</g></g>\n" } else { "</g>\n" });
                } else if let Some(open) = self.masks.pop() {
                    self.mask(open);
                }
            }
            DrawItem::EndTag => self.body.push_str("</g>\n"),
            DrawItem::BeginTag {
                role,
                id,
                alt,
                lang,
            } => {
                if role.is_some() && !self.options.omit_tag_roles {
                    return Err(self.refuse(Unsupported::TagRole));
                }
                for text in [alt, lang].into_iter().flatten() {
                    if !text.chars().all(is_xml_char) {
                        return Err(SvgError::InvalidText);
                    }
                }
                self.body.push_str("<g");
                if let Some(id) = id {
                    self.body.push_str(" id=\"");
                    escape(&mut self.body, id);
                    self.body.push('"');
                }
                if let Some(lang) = lang {
                    self.body.push_str(" xml:lang=\"");
                    escape(&mut self.body, lang);
                    self.body.push('"');
                }
                self.body.push('>');
                if let Some(alt) = alt {
                    self.body.push_str("<title>");
                    escape(&mut self.body, alt);
                    self.body.push_str("</title>");
                }
                self.body.push('\n');
            }
            // A kind of item added after this writer: refused, never dropped.
            _ => return Err(self.refuse(Unsupported::UnknownItem)),
        }
        Ok(())
    }

    /// Defines the mask that just closed, whose content is the body, and
    /// goes back to what the body was.
    fn mask(&mut self, open: OpenMask) {
        let content = core::mem::replace(&mut self.body, open.body);
        // The whole of what is written: past it nothing shows anyway.
        let region = self
            .resolved
            .clips()
            .first()
            .map_or(Rect::NOTHING, |c| c.rect);
        let _ = write!(
            self.defs,
            "<mask id=\"{}\" maskUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" \
             width=\"{}\" height=\"{}\"",
            open.id,
            num(region.x0, COORD_PLACES),
            num(region.y0, COORD_PLACES),
            num(region.width(), COORD_PLACES),
            num(region.height(), COORD_PLACES),
        );
        match open.kind {
            // CSS Masking's property; SVG 1.1 has luminance masks alone.
            Some(MaskKind::Alpha) => self.defs.push_str(" style=\"mask-type:alpha\""),
            // Light is measured in the space the scene blends in (D-100).
            _ if self.resolved.blend_space() == BlendSpace::LinearLight => {
                self.defs.push_str(" color-interpolation=\"linearRGB\"");
            }
            _ => {}
        }
        let _ = write!(self.defs, ">\n{content}</mask>\n");
    }

    /// The font behind `font` at `variations`, resolved once per write.
    fn face(&mut self, font: FontRef, variations: &[f32]) -> Result<usize, SvgError> {
        let bits: Vec<u32> = variations.iter().map(|v| v.to_bits()).collect();
        if let Some(index) = self
            .faces
            .iter()
            .position(|(f, coords, _)| *f == font && *coords == bits)
        {
            return Ok(index);
        }
        let source = self
            .options
            .fonts
            .and_then(|fonts| fonts.font(font))
            .ok_or(SvgError::MissingFont(font))?;
        // The face the scene was built with, or no document (D-97).
        let found = FontIdentity::new(source.fingerprint(), source.index());
        let expected = self.resolved.scene().font_identity(font);
        if expected != Some(found) {
            return Err(SvgError::FontMismatch {
                font,
                expected,
                found,
            });
        }
        let outlines = Outlines::new(&source, variations, font)?;
        self.faces.push((font, bits, outlines));
        Ok(self.faces.len() - 1)
    }

    /// ` transform="matrix(…)"`, or nothing for the identity.
    fn transform(&self, attrs: &mut String, transform: Affine) -> Result<(), SvgError> {
        let c = transform.as_coefficients();
        if !c.iter().all(|v| v.is_finite()) {
            return Err(self.refuse(Unsupported::NonFinite));
        }
        if transform.is_identity() {
            return Ok(());
        }
        attrs.push_str(" transform=\"matrix(");
        for (i, v) in c.iter().enumerate() {
            if i > 0 {
                attrs.push(' ');
            }
            number(attrs, *v, MATRIX_PLACES);
        }
        attrs.push_str(")\"");
        Ok(())
    }

    /// The path's elements as SVG path data, curves kept as curves.
    fn path_data(&self, path: &PathView<'_>) -> Result<String, SvgError> {
        let mut d = String::new();
        let mut finite = true;
        let mut put = |d: &mut String, letter: char, points: &[Point]| {
            if !d.is_empty() {
                d.push(' ');
            }
            d.push(letter);
            for p in points {
                finite &= p.x.is_finite() && p.y.is_finite();
                d.push(' ');
                number(d, p.x, COORD_PLACES);
                d.push(' ');
                number(d, p.y, COORD_PLACES);
            }
        };
        for element in path.elements() {
            match element {
                PathEl::MoveTo(p) => put(&mut d, 'M', &[p]),
                PathEl::LineTo(p) => put(&mut d, 'L', &[p]),
                PathEl::QuadTo(c, p) => put(&mut d, 'Q', &[c, p]),
                PathEl::CurveTo(a, b, p) => put(&mut d, 'C', &[a, b, p]),
                PathEl::ClosePath => put(&mut d, 'Z', &[]),
            }
        }
        if !finite {
            return Err(self.refuse(Unsupported::NonFinite));
        }
        Ok(d)
    }

    /// ` fill="…"` (or `stroke`) and its opacity, defining a gradient when
    /// the paint is one.
    fn paint(&mut self, attrs: &mut String, property: &str, paint: &Paint) -> Result<(), SvgError> {
        match *paint {
            Paint::Solid(color) => {
                let (mut hex, mut alpha) = color_of(color);
                if let Some((color, scale)) = &self.stencil {
                    hex.clone_from(color);
                    alpha *= scale;
                }
                let _ = write!(attrs, " {property}=\"{hex}\"");
                if alpha < 1.0 {
                    let _ = write!(
                        attrs,
                        " {property}-opacity=\"{}\"",
                        num(f64::from(alpha), 4)
                    );
                }
            }
            Paint::LinearGradient {
                start,
                end,
                stops,
                extend,
            } => {
                if !finite_points(&[start, end]) {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                if start == end {
                    return Err(self.refuse(Unsupported::DegenerateGradient));
                }
                let mut def = format!(
                    "<linearGradient id=\"{{id}}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"",
                    num(start.x, COORD_PLACES),
                    num(start.y, COORD_PLACES),
                    num(end.x, COORD_PLACES),
                    num(end.y, COORD_PLACES),
                );
                spread(&mut def, extend);
                def.push_str(">\n");
                self.stops(&mut def, stops)?;
                def.push_str("</linearGradient>\n");
                let id = self.gradient(def);
                let _ = write!(attrs, " {property}=\"url(#{id})\"");
            }
            Paint::RadialGradient {
                center,
                radius,
                focal,
                stops,
                extend,
            } => {
                let focal_points: &[Point] = match &focal {
                    Some(f) => core::slice::from_ref(f),
                    None => &[],
                };
                if !finite_points(&[center]) || !finite_points(focal_points) || !radius.is_finite()
                {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                if radius <= 0.0 {
                    return Err(self.refuse(Unsupported::DegenerateGradient));
                }
                let mut def = format!(
                    "<radialGradient id=\"{{id}}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\"",
                    num(center.x, COORD_PLACES),
                    num(center.y, COORD_PLACES),
                    num(radius, COORD_PLACES),
                );
                if let Some(f) = focal
                    && f != center
                {
                    if (f.x - center.x).hypot(f.y - center.y) >= radius {
                        return Err(self.refuse(Unsupported::FocalOutsideCircle));
                    }
                    let _ = write!(
                        def,
                        " fx=\"{}\" fy=\"{}\"",
                        num(f.x, COORD_PLACES),
                        num(f.y, COORD_PLACES)
                    );
                }
                spread(&mut def, extend);
                def.push_str(">\n");
                self.stops(&mut def, stops)?;
                def.push_str("</radialGradient>\n");
                let id = self.gradient(def);
                let _ = write!(attrs, " {property}=\"url(#{id})\"");
            }
            Paint::ConicGradient { .. } => {
                return Err(self.refuse(Unsupported::ConicGradient));
            }
            Paint::Pattern {
                pattern,
                transform,
                color,
            } => {
                let id = self.pattern(paint, pattern, transform, color)?;
                let _ = write!(attrs, " {property}=\"url(#{id})\"");
            }
            Paint::Image { .. } => return Err(self.refuse(Unsupported::ImagePaint)),
        }
        Ok(())
    }

    /// The stops, with extra ones between two of different alpha so the ramp
    /// follows premultiplied interpolation (D-71).
    fn stops(
        &self,
        def: &mut String,
        stops: otf_2d_engine_scene::StopsRef,
    ) -> Result<(), SvgError> {
        let stops: Vec<(f32, [u8; 4])> = self
            .resolved
            .stops(stops)
            .map(|stop| (stop.offset, srgb8(stop.color)))
            .collect();
        let ordered = stops.windows(2).all(|pair| pair[0].0 <= pair[1].0);
        if stops.is_empty()
            || !ordered
            || stops
                .iter()
                .any(|(offset, _)| !(0.0..=1.0).contains(offset))
        {
            return Err(self.refuse(Unsupported::DegenerateGradient));
        }
        let mut put = |offset: f32, [r, g, b, a]: [u8; 4]| {
            let _ = write!(
                def,
                "<stop offset=\"{}\" stop-color=\"#{r:02x}{g:02x}{b:02x}\"",
                num(f64::from(offset), 6)
            );
            if a < 255 {
                let _ = write!(def, " stop-opacity=\"{}\"", num(f64::from(a) / 255.0, 4));
            }
            def.push_str("/>\n");
        };
        for (i, &(offset, color)) in stops.iter().enumerate() {
            put(offset, color);
            let Some(&(next_offset, next)) = stops.get(i + 1) else {
                continue;
            };
            if color[3] == next[3] || next_offset <= offset {
                continue;
            }
            for step in 1..PREMULTIPLIED_STEPS {
                let t = step as f32 / PREMULTIPLIED_STEPS as f32;
                put(
                    offset + (next_offset - offset) * t,
                    premultiplied_lerp(color, next, t),
                );
            }
        }
        Ok(())
    }

    /// The ID of a tiling pattern as `paint` places it (D-105), defining it
    /// on first use.
    ///
    /// SVG shows a `<pattern>`'s box alone, one step wide, so tiles that
    /// overlap are written once for each step they reach over, and a tile
    /// narrower than its step under a clip.
    ///
    /// A `<pattern>`'s content is measured from its `x` and `y`, the scene's
    /// from the origin of pattern space. Where those differ a `viewBox` that
    /// is the tile puts the content back where it is, at its own size.
    fn pattern(
        &mut self,
        paint: &Paint,
        pattern: PatternRef,
        transform: TransformRef,
        color: Option<PaintColor>,
    ) -> Result<String, SvgError> {
        if let Some((_, id)) = self.patterns.iter().find(|(held, _)| held == paint) {
            return Ok(id.clone());
        }
        let scene = self.resolved.scene();
        let Some(tiling) = scene.pattern(pattern).filter(Tiling::is_valid) else {
            return Err(self.refuse(Unsupported::NonFinite));
        };
        let rect = tiling.rect;
        let [x, y, width, height] =
            [rect.x0, rect.y0, tiling.x_step, tiling.y_step].map(|v| num(v, COORD_PLACES));
        let mut open = String::new();
        let _ = write!(
            open,
            "<pattern id=\"{{id}}\" patternUnits=\"userSpaceOnUse\" x=\"{x}\" y=\"{y}\" \
             width=\"{width}\" height=\"{height}\"",
        );
        if (x.as_str(), y.as_str()) != ("0", "0") {
            let _ = write!(open, " viewBox=\"{x} {y} {width} {height}\"");
        }
        let mut placed = String::new();
        self.transform(&mut placed, scene.transform(transform))?;
        open.push_str(&placed.replacen(" transform=", " patternTransform=", 1));

        let mut resolver = Resolver::new();
        let params = ResolveParams::new(rect).without_culling();
        let content = resolver.resolve_pattern(scene, pattern, &params);
        let mut inside = Document {
            resolved: &content,
            options: self.options,
            taken: core::mem::take(&mut self.taken),
            next_id: self.next_id,
            defs: core::mem::take(&mut self.defs),
            body: String::new(),
            gradients: core::mem::take(&mut self.gradients),
            patterns: core::mem::take(&mut self.patterns),
            masks: Vec::new(),
            stencil: color.map(color_of),
            faces: core::mem::take(&mut self.faces),
            item: self.item,
        };
        let written = inside.content(content.items());
        let Document {
            taken,
            next_id,
            defs,
            body,
            gradients,
            patterns,
            faces,
            ..
        } = inside;
        self.taken = taken;
        self.next_id = next_id;
        self.defs = defs;
        self.gradients = gradients;
        self.patterns = patterns;
        self.faces = faces;
        written?;

        let clip = if rect.width() == tiling.x_step && rect.height() == tiling.y_step {
            None
        } else {
            let id = self.fresh("c");
            let _ = writeln!(
                self.defs,
                "<clipPath id=\"{id}\" clipPathUnits=\"userSpaceOnUse\">\
                 <path d=\"{}\"/></clipPath>",
                rect_data(rect)
            );
            Some(id)
        };
        let id = self.fresh("p");
        self.defs.push_str(&open.replacen("{id}", &id, 1));
        self.defs.push_str(">\n");
        let (across, down) = tiling.overlap();
        for row in (0..down).rev() {
            for column in (0..across).rev() {
                let Some(clip) = &clip else {
                    self.defs.push_str(&body);
                    continue;
                };
                self.defs.push_str("<g");
                if (row, column) != (0, 0) {
                    let _ = write!(
                        self.defs,
                        " transform=\"translate({} {})\"",
                        num(-f64::from(column) * tiling.x_step, COORD_PLACES),
                        num(-f64::from(row) * tiling.y_step, COORD_PLACES),
                    );
                }
                let _ = writeln!(self.defs, " clip-path=\"url(#{clip})\">");
                self.defs.push_str(&body);
                self.defs.push_str("</g>\n");
            }
        }
        self.defs.push_str("</pattern>\n");
        self.patterns.push((*paint, id.clone()));
        Ok(id)
    }

    /// Writes the items of a pattern, for errors all counted as the item
    /// that paints with it.
    fn content(&mut self, mut items: Items<'_>) -> Result<(), SvgError> {
        while let Some(item) = items.next() {
            self.item(item, &items)?;
        }
        Ok(())
    }

    /// The ID of a gradient defined as `def` (with `{id}` where the ID
    /// goes), writing it on first use.
    fn gradient(&mut self, def: String) -> String {
        if let Some(id) = self.gradients.get(&def) {
            return id.clone();
        }
        let id = self.fresh("g");
        self.defs.push_str(&def.replacen("{id}", &id, 1));
        self.gradients.insert(def, id.clone());
        id
    }

    /// Defines the clip a layer adds itself, if any, and returns its ID.
    /// Clips in a clip path are in the root's space: the writer never puts a
    /// transform on a group.
    /// A box shadow (D-99): its shape, blurred by `feGaussianBlur` at CSS's
    /// σ, under a clip to outside the box (outer) or inside it (inset).
    ///
    /// An inset shadow blurs a frame around its hole, a rectangle 4σ past
    /// the box less the hole: inside the box, that blur is one less the
    /// blurred hole, which is what the shadow is.
    fn shadow(
        &mut self,
        shadow: &BoxShadow,
        transform: Affine,
        paint: &Paint,
    ) -> Result<(), SvgError> {
        if !shadow.is_valid() {
            return Err(self.refuse(Unsupported::NonFinite));
        }
        let sigma = shadow.sigma();
        let (rect, radii) = shadow.box_shape();
        let boxed = rect.width() > 0.0 && rect.height() > 0.0;
        let (region, shape, clip) = if shadow.inset {
            if !boxed {
                return Ok(());
            }
            let hole = shadow.shadow_shape();
            let around = hole.map_or(rect, |(hole, _)| rect.union(hole));
            let region = around.inflate(4.0 * sigma + 1.0);
            let mut shape = rect_data(region);
            if let Some((hole, radii)) = hole {
                shape.push_str(&rounded_rect_data(hole, radii));
            }
            (region, shape, rounded_rect_data(rect, radii))
        } else {
            let Some((spread, spread_radii)) = shadow.shadow_shape() else {
                return Ok(());
            };
            let region = shadow.extent(sigma);
            let mut clip = rect_data(region);
            if boxed {
                clip.push_str(&rounded_rect_data(rect, radii));
            }
            (region, rounded_rect_data(spread, spread_radii), clip)
        };

        let clip_id = self.fresh("c");
        let _ = writeln!(
            self.defs,
            "<clipPath id=\"{clip_id}\" clipPathUnits=\"userSpaceOnUse\">\
             <path d=\"{clip}\" clip-rule=\"evenodd\"/></clipPath>"
        );
        let mut attrs = String::new();
        self.paint(&mut attrs, "fill", paint)?;
        if shadow.inset {
            attrs.push_str(" fill-rule=\"evenodd\"");
        }
        if sigma > 0.0 {
            let filter = self.fresh("f");
            let _ = writeln!(
                self.defs,
                "<filter id=\"{filter}\" filterUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" \
                 width=\"{}\" height=\"{}\" color-interpolation-filters=\"sRGB\">\
                 <feGaussianBlur stdDeviation=\"{}\"/></filter>",
                num(region.x0, COORD_PLACES),
                num(region.y0, COORD_PLACES),
                num(region.width(), COORD_PLACES),
                num(region.height(), COORD_PLACES),
                num(sigma, COORD_PLACES),
            );
            let _ = write!(attrs, " filter=\"url(#{filter})\"");
        }
        let mut group = String::new();
        self.transform(&mut group, transform)?;
        let _ = writeln!(
            self.body,
            "<g{group} clip-path=\"url(#{clip_id})\"><path d=\"{shape}\"{attrs}/></g>"
        );
        Ok(())
    }

    /// Defines the filter that gives a group its drop shadows (D-110), as a
    /// browser builds `drop-shadow()`: each the group's alpha moved, blurred
    /// and filled, merged beneath the group.
    fn drop_shadows(
        &mut self,
        layer: LayerIndex,
        shadows: &LayerShadows<'_>,
    ) -> Result<String, SvgError> {
        let id = self.fresh("f");
        // Room for every step: the region cuts what each reads and leaves,
        // the blurs before they are moved too.
        let content = self
            .resolved
            .layers()
            .get(layer as usize)
            .map_or(Rect::NOTHING, |layer| layer.content);
        let region = if content.is_empty() {
            Rect::new(0.0, 0.0, 1.0, 1.0)
        } else {
            shadows.iter().fold(content, |region, shadow| {
                let mut device = shadow.on_device(shadows.transform());
                let moved = device.of(content);
                device.offset = Vec2::ZERO;
                region.union(moved).union(device.of(content))
            })
        }
        .inflate(1.0);
        // The shadows mix with each other and the group in the space the
        // scene blends in (D-100).
        let space = match self.resolved.blend_space() {
            BlendSpace::LinearLight => "linearRGB",
            _ => "sRGB",
        };
        let _ = write!(
            self.defs,
            "<filter id=\"{id}\" filterUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" \
             width=\"{}\" height=\"{}\" color-interpolation-filters=\"{space}\">",
            num(region.x0, COORD_PLACES),
            num(region.y0, COORD_PLACES),
            num(region.width(), COORD_PLACES),
            num(region.height(), COORD_PLACES),
        );
        for (i, shadow) in shadows.iter().enumerate() {
            let device = shadow.on_device(shadows.transform());
            let numbers = [
                device.offset.x,
                device.offset.y,
                device.sigma.x,
                device.sigma.y,
            ];
            if !numbers.iter().all(|v| v.is_finite()) {
                return Err(self.refuse(Unsupported::NonFinite));
            }
            let (mut hex, mut alpha) = color_of(shadow.color);
            if let Some((color, scale)) = &self.stencil {
                hex.clone_from(color);
                alpha *= scale;
            }
            let mut from = "SourceAlpha".to_owned();
            if device.sigma.x > 0.0 || device.sigma.y > 0.0 {
                let _ = write!(
                    self.defs,
                    "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{} {}\" result=\"b{i}\"/>",
                    num(device.sigma.x, COORD_PLACES),
                    num(device.sigma.y, COORD_PLACES),
                );
                from = format!("b{i}");
            }
            let _ = write!(
                self.defs,
                "<feOffset in=\"{from}\" dx=\"{}\" dy=\"{}\" result=\"a{i}\"/>",
                num(device.offset.x, COORD_PLACES),
                num(device.offset.y, COORD_PLACES),
            );
            let _ = write!(
                self.defs,
                "<feFlood flood-color=\"{hex}\" flood-opacity=\"{}\"/>\
                 <feComposite in2=\"a{i}\" operator=\"in\" result=\"s{i}\"/>",
                num(f64::from(alpha), 4),
            );
        }
        self.defs.push_str("<feMerge>");
        for i in (0..shadows.len()).rev() {
            let _ = write!(self.defs, "<feMergeNode in=\"s{i}\"/>");
        }
        self.defs
            .push_str("<feMergeNode in=\"SourceGraphic\"/></feMerge></filter>\n");
        Ok(id)
    }

    fn clip(&mut self, clip: &ClipView<'_>) -> Result<Option<String>, SvgError> {
        let Some(own) = clip.own() else {
            return Ok(None);
        };
        let shape = match own {
            ClipElement::Rect(rect) => {
                if ![rect.x0, rect.y0, rect.x1, rect.y1]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                format!(
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/>",
                    num(rect.x0, COORD_PLACES),
                    num(rect.y0, COORD_PLACES),
                    num(rect.width(), COORD_PLACES),
                    num(rect.height(), COORD_PLACES),
                )
            }
            ClipElement::Path { path, transform } => {
                let mut attrs = String::new();
                self.transform(&mut attrs, transform)?;
                format!("<path d=\"{}\"{attrs}/>", self.path_data(&path)?)
            }
            ClipElement::Text(text) => {
                let mut shapes = String::new();
                for (run, transform) in text.runs() {
                    if run.options().synthetic_bold > 0.0 {
                        return Err(self.refuse(Unsupported::BoldTextClip));
                    }
                    let face = self.face(run.font(), run.variations())?;
                    let mut d = String::new();
                    self.faces[face].2.write_run(&run, self.item, &mut d)?;
                    if d.is_empty() {
                        continue;
                    }
                    let mut attrs = String::new();
                    self.transform(&mut attrs, transform)?;
                    let _ = write!(shapes, "<path d=\"{d}\"{attrs}/>");
                }
                shapes
            }
        };
        let id = self.fresh("c");
        let _ = writeln!(
            self.defs,
            "<clipPath id=\"{id}\" clipPathUnits=\"userSpaceOnUse\">{shape}</clipPath>"
        );
        Ok(Some(id))
    }

    fn stroke_style(&self, attrs: &mut String, style: &StrokeView<'_>) -> Result<(), SvgError> {
        let _ = write!(
            attrs,
            " stroke-width=\"{}\"",
            num(f64::from(style.width()), COORD_PLACES)
        );
        match style.join() {
            Join::Miter { limit } => {
                if !limit.is_finite() {
                    return Err(self.refuse(Unsupported::NonFinite));
                }
                // SVG wants at least 1; below that the renderer never
                // miters, and at 1 neither does SVG.
                let _ = write!(
                    attrs,
                    " stroke-miterlimit=\"{}\"",
                    num(f64::from(limit.max(1.0)), 4)
                );
            }
            Join::Round => attrs.push_str(" stroke-linejoin=\"round\""),
            Join::Bevel => attrs.push_str(" stroke-linejoin=\"bevel\""),
        }
        if style.start_cap() != style.end_cap() {
            return Err(self.refuse(Unsupported::MixedCaps));
        }
        match style.start_cap() {
            Cap::Butt => {}
            Cap::Round => attrs.push_str(" stroke-linecap=\"round\""),
            Cap::Square => attrs.push_str(" stroke-linecap=\"square\""),
        }
        if let Some((pattern, offset)) = style.dash() {
            if !pattern.iter().chain([&offset]).all(|v| v.is_finite()) {
                return Err(self.refuse(Unsupported::NonFinite));
            }
            attrs.push_str(" stroke-dasharray=\"");
            for (i, v) in pattern.iter().enumerate() {
                if i > 0 {
                    attrs.push(',');
                }
                number(attrs, f64::from(*v), COORD_PLACES);
            }
            attrs.push('"');
            if offset != 0.0 {
                let _ = write!(
                    attrs,
                    " stroke-dashoffset=\"{}\"",
                    num(f64::from(offset), COORD_PLACES)
                );
            }
        }
        Ok(())
    }
}

fn finite_points(points: &[Point]) -> bool {
    points.iter().all(|p| p.x.is_finite() && p.y.is_finite())
}

fn spread(def: &mut String, extend: Extend) {
    match extend {
        Extend::Pad => {}
        Extend::Repeat => def.push_str(" spreadMethod=\"repeat\""),
        Extend::Reflect => def.push_str(" spreadMethod=\"reflect\""),
    }
}

/// A paint colour as straight 8-bit sRGB: RGB as it is, CMYK by the naive
/// formula, a spot colour as its alternate.
fn srgb8(color: PaintColor) -> [u8; 4] {
    color.to_rgb(None).to_srgb8()
}

/// `#rrggbb` and the straight alpha.
fn color_of(color: PaintColor) -> (String, f32) {
    let [r, g, b, _] = srgb8(color);
    let alpha = color.to_rgb(None).a.clamp(0.0, 1.0);
    (format!("#{r:02x}{g:02x}{b:02x}"), alpha)
}

/// Straight sRGB bytes at `t` between `a` and `b`, interpolated
/// premultiplied in gamma-encoded sRGB as the renderer does (D-71).
fn premultiplied_lerp(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let premultiply = |c: [u8; 4]| {
        let alpha = f32::from(c[3]) / 255.0;
        [
            f32::from(c[0]) * alpha,
            f32::from(c[1]) * alpha,
            f32::from(c[2]) * alpha,
            f32::from(c[3]),
        ]
    };
    let (pa, pb) = (premultiply(a), premultiply(b));
    let mix: [f32; 4] = core::array::from_fn(|i| pa[i] + (pb[i] - pa[i]) * t);
    let alpha = mix[3] / 255.0;
    let channel = |v: f32| {
        if alpha <= 0.0 {
            0
        } else {
            (v / alpha).round().clamp(0.0, 255.0) as u8
        }
    };
    [
        channel(mix[0]),
        channel(mix[1]),
        channel(mix[2]),
        mix[3].round().clamp(0.0, 255.0) as u8,
    ]
}

/// A rectangle as path data.
fn rect_data(r: Rect) -> String {
    format!(
        "M{} {}H{}V{}H{}Z",
        num(r.x0, COORD_PLACES),
        num(r.y0, COORD_PLACES),
        num(r.x1, COORD_PLACES),
        num(r.y1, COORD_PLACES),
        num(r.x0, COORD_PLACES),
    )
}

/// A rounded rectangle as path data, its corners exact arcs, clockwise.
/// Nothing for an empty one.
fn rounded_rect_data(r: Rect, radii: CornerRadii) -> String {
    if !(r.width() > 0.0 && r.height() > 0.0) {
        return String::new();
    }
    let n = |v: f64| num(v, COORD_PLACES);
    let mut d = String::new();
    let arc = |d: &mut String, radii: Vec2, x: f64, y: f64| {
        if radii.y > 0.0 {
            let _ = write!(d, "A{} {} 0 0 1 {} {}", n(radii.x), n(radii.y), n(x), n(y));
        } else {
            let _ = write!(d, "L{} {}", n(x), n(y));
        }
    };
    let CornerRadii {
        top_left: tl,
        top_right: tr,
        bottom_right: br,
        bottom_left: bl,
    } = radii;
    let _ = write!(d, "M{} {}H{}", n(r.x0 + tl.x), n(r.y0), n(r.x1 - tr.x));
    arc(&mut d, tr, r.x1, r.y0 + tr.y);
    let _ = write!(d, "V{}", n(r.y1 - br.y));
    arc(&mut d, br, r.x1 - br.x, r.y1);
    let _ = write!(d, "H{}", n(r.x0 + bl.x));
    arc(&mut d, bl, r.x0, r.y1 - bl.y);
    let _ = write!(d, "V{}", n(r.y0 + tl.y));
    arc(&mut d, tl, r.x0 + tl.x, r.y0);
    d.push('Z');
    d
}

#[cfg(test)]
mod tests {
    use super::premultiplied_lerp;

    #[test]
    fn a_fade_to_transparent_keeps_its_colour() {
        // Straight interpolation would drift toward the transparent stop's
        // black; premultiplied keeps the red.
        let mid = premultiplied_lerp([255, 0, 0, 255], [0, 0, 0, 0], 0.5);
        assert_eq!(mid, [255, 0, 0, 128]);
        assert_eq!(
            premultiplied_lerp([10, 20, 30, 40], [50, 60, 70, 80], 0.0),
            [10, 20, 30, 40]
        );
        assert_eq!(
            premultiplied_lerp([10, 20, 30, 40], [50, 60, 70, 80], 1.0),
            [50, 60, 70, 80]
        );
    }
}
