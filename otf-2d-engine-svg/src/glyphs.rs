//! Glyph runs as outline paths, so the SVG shows the same shapes without
//! embedding a font.

use otf_2d_engine_geom::{Affine, Point};
use otf_2d_engine_scene::{FontRef, GlyphRunView};
use otf_fonts_core::{Error as FontError, Font, GlyphId, Instance, Pen, Variations};

use crate::error::{SvgError, Unsupported};
use crate::format::{COORD_PLACES, number};

/// One font at one point in its variation space, in design units.
pub(crate) struct Outlines {
    instance: Instance,
    units_per_em: f64,
    glyph_count: u32,
    /// Whether the CPU renderer would paint this font's colour glyphs: only
    /// with a usable palette 0 (D-95). Without one it draws their outlines.
    colored: bool,
}

impl Outlines {
    pub(crate) fn new(
        font: &Font,
        variations: &[f32],
        handle: FontRef,
    ) -> Result<Outlines, SvgError> {
        let invalid = |message: String| SvgError::InvalidFont {
            font: handle,
            message,
        };
        if variations.iter().any(|v| !v.is_finite()) {
            return Err(invalid("a variation value is not finite".into()));
        }
        let info = font.info();
        if info.units_per_em == 0 {
            return Err(invalid("no usable units per em".into()));
        }
        if variations.len() > info.axes.len() {
            return Err(invalid(format!(
                "{} variation values for a font with {} axes",
                variations.len(),
                info.axes.len()
            )));
        }
        let settings: Variations = info
            .axes
            .iter()
            .zip(variations)
            .map(|(axis, &value)| (axis.tag, value))
            .collect();
        // Drawn at the font's own units per em the points are exact design
        // units, as the CPU renderer reads them.
        let instance = font
            .instance(f32::from(info.units_per_em), &settings)
            .map_err(|e| invalid(e.to_string()))?;
        let colored = matches!(font.palette_count(), Ok(count) if count > 0)
            && matches!(font.palette(0), Ok(Some(_)));
        Ok(Outlines {
            colored,
            instance,
            units_per_em: f64::from(info.units_per_em),
            glyph_count: info.glyph_count,
        })
    }

    /// Appends every glyph of `run` to `d` as path data in run space.
    ///
    /// Each glyph is placed as the CPU renderer places it: scaled by
    /// `size / units_per_em`, y flipped, sheared by the synthetic slant, at
    /// its origin. A glyph the font has no outline for draws nothing there
    /// either. A colour glyph is refused: only outlines are written.
    pub(crate) fn write_run(
        &self,
        run: &GlyphRunView<'_>,
        item: usize,
        d: &mut String,
    ) -> Result<(), SvgError> {
        let scale = f64::from(run.size()) / self.units_per_em;
        let skew = f64::from(run.options().synthetic_skew);
        for glyph in run.glyphs() {
            if glyph.id >= self.glyph_count {
                continue;
            }
            match self
                .colored
                .then(|| self.instance.color_format(GlyphId(glyph.id)))
            {
                None | Some(Ok(None)) => {}
                Some(Ok(Some(_)) | Err(_)) => {
                    return Err(SvgError::Unsupported {
                        item,
                        feature: Unsupported::ColorGlyph {
                            font: run.font(),
                            glyph: glyph.id,
                        },
                    });
                }
            }
            let place = Affine::new([
                scale,
                0.0,
                scale * skew,
                -scale,
                f64::from(glyph.x),
                f64::from(glyph.y),
            ]);
            let mut pen = PathPen {
                d,
                place,
                finite: true,
            };
            match self.instance.outline(GlyphId(glyph.id), &mut pen) {
                Ok(()) | Err(FontError::NoOutline(_)) => {}
                Err(error) => {
                    return Err(SvgError::InvalidFont {
                        font: run.font(),
                        message: error.to_string(),
                    });
                }
            }
            if !pen.finite {
                return Err(SvgError::Unsupported {
                    item,
                    feature: Unsupported::NonFinite,
                });
            }
        }
        Ok(())
    }
}

/// Writes outline commands as SVG path data, mapped through `place`.
struct PathPen<'a> {
    d: &'a mut String,
    place: Affine,
    finite: bool,
}

impl PathPen<'_> {
    fn command(&mut self, letter: char, points: &[(f32, f32)]) {
        if !self.d.is_empty() {
            self.d.push(' ');
        }
        self.d.push(letter);
        for &(x, y) in points {
            let p = self.place * Point::new(f64::from(x), f64::from(y));
            self.finite &= p.x.is_finite() && p.y.is_finite();
            self.d.push(' ');
            number(self.d, p.x, COORD_PLACES);
            self.d.push(' ');
            number(self.d, p.y, COORD_PLACES);
        }
    }
}

impl Pen for PathPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.command('M', &[(x, y)]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.command('L', &[(x, y)]);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.command('Q', &[(cx, cy), (x, y)]);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.command('C', &[(cx0, cy0), (cx1, cy1), (x, y)]);
    }

    fn close(&mut self) {
        self.command('Z', &[]);
    }
}
