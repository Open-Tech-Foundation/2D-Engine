//! Glyph runs (T4.2, D-92): coverage rasterized once per glyph, kept in the
//! glyph cache, and painted like any filled path.
//!
//! A run's glyphs are laid into one coverage buffer over the run's pixels,
//! overlapping glyphs adding up as a fill's overlapping contours do, and the
//! buffer becomes strips for stage 6. So every paint — solid, gradient,
//! image — clips, layers and both pipelines draw text exactly as they draw
//! paths, and a cached glyph serves every colour it is drawn in.

use alloc::vec::Vec;
use std::sync::Arc;

use otf_2d_engine_cache::{CacheStats, GlyphCache, GlyphKey, GlyphPlacement};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_raster::otf_fonts_core::Font;
use otf_2d_engine_raster::{
    Binner, Flattener, GlyphOutlines, RawPath, RenderError, RenderParams, RenderStats, Segment,
    Striper, SurfaceSize, clip_segments,
};
use otf_2d_engine_scene::{FillRule, FontRef, GlyphRunDesc, Scene};

/// Glyphs whose bitmap would be wider or taller than this many pixels are
/// rasterized straight into the run, clipped to it, and never cached: one
/// would cost more atlas than it saves (Doc 03 §5).
pub(crate) const LARGE_GLYPH: u32 = 128;

/// One font at one variation location, resolved once and kept across frames.
#[derive(Debug)]
struct Face {
    /// Holds the font's bytes alive, so the address that identifies them
    /// cannot be reused by another font while this face exists.
    font: Font,
    coords: Vec<u32>,
    outlines: GlyphOutlines,
}

impl Face {
    fn is(&self, font: &Font, coords: &[f32]) -> bool {
        Arc::ptr_eq(self.font.data(), font.data())
            && self.font.index() == font.index()
            && self.coords.len() == coords.len()
            && self
                .coords
                .iter()
                .zip(coords)
                .all(|(a, b)| *a == b.to_bits())
    }
}

/// Where one glyph's coverage is, for the run being drawn.
#[derive(Debug, Clone, Copy)]
struct Placed {
    /// Top-left pixel on the target.
    x: i64,
    y: i64,
    width: u32,
    height: u32,
    /// Where the bytes are.
    source: Source,
}

#[derive(Debug, Clone, Copy)]
enum Source {
    /// In the glyph cache, under this key.
    Cache(GlyphKey),
    /// In `scratch`, from this offset: rasterized for this run only.
    Scratch(usize),
}

/// Text state, kept across frames.
#[derive(Debug, Default)]
pub(crate) struct Text {
    cache: GlyphCache,
    faces: Vec<Face>,
    /// This render's face for each of the scene's glyph runs.
    run_faces: Vec<u32>,
    outline: RawPath,
    bitmap: Vec<u8>,
    scratch: Vec<u8>,
    placed: Vec<Placed>,
    /// The run's coverage, before it becomes strips.
    run: Vec<u8>,
    pub(crate) striper: Striper,
}

/// The stage 3–5 workspaces a glyph is rasterized with.
pub(crate) struct Raster<'a> {
    pub flattener: &'a mut Flattener,
    pub clipped: &'a mut Vec<Segment>,
    pub binner: &'a mut Binner,
    pub striper: &'a mut Striper,
}

/// The coverage of one run, ready to become strips.
pub(crate) struct RunCoverage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Text {
    pub(crate) fn memory_usage(&self) -> usize {
        self.cache.memory_usage()
            + self.run_faces.capacity() * 4
            + self.outline.verbs.capacity()
            + self.outline.points.capacity() * 8
            + self.bitmap.capacity()
            + self.scratch.capacity()
            + self.placed.capacity() * core::mem::size_of::<Placed>()
            + self.run.capacity()
            + self.striper.memory_usage()
    }

    pub(crate) fn stats(&self) -> CacheStats {
        CacheStats {
            glyph_hits: self.cache.hits(),
            glyph_misses: self.cache.misses(),
            glyph_coverage_bytes: self.cache.bytes(),
            ..CacheStats::default()
        }
    }

    pub(crate) fn clear_cache(&mut self) {
        self.cache.clear();
        self.faces.clear();
    }

    /// Resolves the font of every glyph run in the scene before anything is
    /// drawn (I-8, D-91): a missing font, or one that cannot be drawn at the
    /// run's variation values, fails the render whole. Read from the scene
    /// rather than the resolved draws, so whether a render fails never
    /// depends on what the damage culled.
    pub(crate) fn prepare(
        &mut self,
        scene: &Scene,
        params: &RenderParams<'_>,
    ) -> Result<(), RenderError> {
        self.run_faces.clear();
        for desc in scene.glyph_runs() {
            let font_ref = FontRef::new(desc.font);
            let font = params
                .fonts
                .and_then(|fonts| fonts.font(font_ref))
                .ok_or(RenderError::MissingFont(font_ref))?;
            let coords = run_variations(scene, desc);
            let face = match self.faces.iter().position(|f| f.is(font, coords)) {
                Some(face) => face,
                None => {
                    let outlines = GlyphOutlines::new(font, coords).map_err(|error| {
                        RenderError::InvalidFont {
                            font: font_ref,
                            error,
                        }
                    })?;
                    self.faces.push(Face {
                        font: font.clone(),
                        coords: coords.iter().map(|c| c.to_bits()).collect(),
                        outlines,
                    });
                    self.faces.len() - 1
                }
            };
            self.run_faces.push(face as u32);
        }
        Ok(())
    }

    /// Lays the coverage of run `run`, drawn through `transform` (scene to
    /// target pixels), into the run buffer, cut to `cut`. `None` when no
    /// glyph covers anything there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn coverage(
        &mut self,
        scene: &Scene,
        run: usize,
        transform: Affine,
        cut: Rect,
        params: &RenderParams<'_>,
        raster: &mut Raster<'_>,
        stats: &mut RenderStats,
    ) -> Option<RunCoverage> {
        let desc = scene.glyph_runs().get(run)?;
        let face = *self.run_faces.get(run)? as usize;
        let glyphs = scene
            .glyphs()
            .get(desc.glyph_offset as usize..)?
            .get(..desc.glyph_len as usize)?;
        let outlines = &self.faces.get(face)?.outlines;

        // Design units to target pixels, without the translation: the part
        // that decides a glyph's shape.
        let [a, b, c, d, _, _] = transform.as_coefficients();
        let scale = f64::from(desc.size) / f64::from(outlines.units_per_em());
        let linear = [a * scale, b * scale, -c * scale, -d * scale];
        if !linear.iter().all(|v| v.is_finite()) {
            return None;
        }
        let window = Rect::new(cut.x0.floor(), cut.y0.floor(), cut.x1.ceil(), cut.y1.ceil());

        self.placed.clear();
        self.scratch.clear();
        let mut bounds: Option<(i64, i64, i64, i64)> = None;
        for glyph in glyphs {
            let origin = transform * Point::new(f64::from(glyph.x), f64::from(glyph.y));
            if !(origin.x.is_finite() && origin.y.is_finite()) {
                stats.glyphs_skipped += 1;
                continue;
            }
            let (ix, iy) = (origin.x.floor(), origin.y.floor());
            let (fx, fy) = (origin.x - ix, origin.y - iy);
            let (ix, iy) = (ix as i64, iy as i64);
            let key = GlyphKey {
                face: face as u32,
                glyph: glyph.id,
                matrix: linear.map(f64::to_bits),
                offset: [fx.to_bits(), fy.to_bits()],
            };
            let shape = Affine::new([linear[0], linear[1], linear[2], linear[3], fx, fy]);

            let cached = if params.bypass_caches {
                None
            } else {
                self.cache.get(&key).map(|(placement, _)| placement)
            };
            let placed = match cached {
                Some(placement) => {
                    stats.glyphs_cached += 1;
                    Some((placement, Source::Cache(key)))
                }
                None => {
                    // Rasterize: the whole glyph when it is cacheable, else
                    // only what falls inside the window.
                    self.outline.clear();
                    match outlines.outline(glyph.id, shape, &mut self.outline) {
                        Ok(true) => {}
                        Ok(false) | Err(_) => {
                            stats.glyphs_skipped += 1;
                            if !params.bypass_caches {
                                self.cache.insert(key, GlyphPlacement::default(), &[]);
                            }
                            continue;
                        }
                    }
                    stats.glyphs_rasterized += 1;
                    let Some(extent) = self.outline.control_bounds() else {
                        if !params.bypass_caches {
                            self.cache.insert(key, GlyphPlacement::default(), &[]);
                        }
                        continue;
                    };
                    let full = Rect::new(
                        extent.x0.floor(),
                        extent.y0.floor(),
                        extent.x1.ceil(),
                        extent.y1.ceil(),
                    );
                    let large = full.width() > f64::from(LARGE_GLYPH)
                        || full.height() > f64::from(LARGE_GLYPH);
                    let area =
                        if large {
                            full.intersect(window.translate(otf_2d_engine_geom::Vec2::new(
                                -(ix as f64),
                                -(iy as f64),
                            )))
                        } else {
                            full
                        };
                    let placement = rasterize(
                        &self.outline,
                        area,
                        params.tolerance,
                        params.tile,
                        raster,
                        &mut self.bitmap,
                    );
                    if large || params.bypass_caches {
                        let offset = self.scratch.len();
                        self.scratch.extend_from_slice(&self.bitmap);
                        Some((placement, Source::Scratch(offset)))
                    } else {
                        self.cache.insert(key, placement, &self.bitmap);
                        Some((placement, Source::Cache(key)))
                    }
                }
            };
            let Some((placement, source)) = placed else {
                continue;
            };
            if placement.width == 0 || placement.height == 0 {
                continue;
            }
            let x = ix + i64::from(placement.left);
            let y = iy + i64::from(placement.top);
            let (x1, y1) = (
                x + i64::from(placement.width),
                y + i64::from(placement.height),
            );
            bounds = Some(match bounds {
                None => (x, y, x1, y1),
                Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x1), d.max(y1)),
            });
            self.placed.push(Placed {
                x,
                y,
                width: placement.width,
                height: placement.height,
                source,
            });
        }

        // The run's pixels, inside the window.
        let (bx0, by0, bx1, by1) = bounds?;
        let rx0 = bx0.max(window.x0 as i64);
        let ry0 = by0.max(window.y0 as i64);
        let rx1 = bx1.min(window.x1 as i64);
        let ry1 = by1.min(window.y1 as i64);
        if rx0 >= rx1 || ry0 >= ry1 {
            return None;
        }
        let (width, height) = ((rx1 - rx0) as usize, (ry1 - ry0) as usize);
        self.run.clear();
        self.run.resize(width * height, 0);

        for placed in &self.placed {
            let bytes: &[u8] = match placed.source {
                Source::Cache(key) => match self.cache.peek(&key) {
                    Some((_, bytes)) => bytes,
                    None => continue,
                },
                Source::Scratch(offset) => self
                    .scratch
                    .get(offset..offset + placed.width as usize * placed.height as usize)
                    .unwrap_or(&[]),
            };
            let gx0 = placed.x.max(rx0);
            let gx1 = (placed.x + i64::from(placed.width)).min(rx1);
            let gy0 = placed.y.max(ry0);
            let gy1 = (placed.y + i64::from(placed.height)).min(ry1);
            if gx0 >= gx1 || gy0 >= gy1 {
                continue;
            }
            for y in gy0..gy1 {
                let src = (y - placed.y) as usize * placed.width as usize;
                let dst = (y - ry0) as usize * width;
                let (sx, dx) = ((gx0 - placed.x) as usize, (gx0 - rx0) as usize);
                let len = (gx1 - gx0) as usize;
                let (Some(from), Some(to)) = (
                    bytes.get(src + sx..src + sx + len),
                    self.run.get_mut(dst + dx..dst + dx + len),
                ) else {
                    continue;
                };
                // Overlapping glyphs add, as a fill's overlapping contours
                // do under non-zero.
                for (to, &from) in to.iter_mut().zip(from) {
                    *to = to.saturating_add(from);
                }
            }
        }

        // A rect clip with a fractional edge cuts the pixels along it, as
        // it cuts a path's (D-92).
        let fraction = |p: f64, lo: f64, hi: f64| ((p + 1.0).min(hi) - p.max(lo)).clamp(0.0, 1.0);
        let edges = [
            cut.x0.fract() != 0.0,
            cut.x1.fract() != 0.0,
            cut.y0.fract() != 0.0,
            cut.y1.fract() != 0.0,
        ];
        if edges.iter().any(|&e| e) {
            for row in 0..height {
                let fy = fraction((ry0 as usize + row) as f64, cut.y0, cut.y1);
                for column in 0..width {
                    let fx = fraction((rx0 as usize + column) as f64, cut.x0, cut.x1);
                    let factor = fx * fy;
                    if factor < 1.0 {
                        let slot = &mut self.run[row * width + column];
                        *slot = (f64::from(*slot) * factor).round() as u8;
                    }
                }
            }
        }

        Some(RunCoverage {
            x: rx0 as u32,
            y: ry0 as u32,
            width: width as u32,
            height: height as u32,
        })
    }

    /// The run buffer and the striper that turns it into strips, borrowed
    /// together.
    pub(crate) fn run_and_striper(&mut self) -> (&[u8], &mut Striper) {
        (&self.run, &mut self.striper)
    }
}

/// The run's variation values: one per axis in `fvar` order (D-90).
fn run_variations<'s>(scene: &'s Scene, desc: &GlyphRunDesc) -> &'s [f32] {
    let start = desc.variations_offset as usize;
    scene
        .variations()
        .get(start..start.saturating_add(desc.variations_len as usize))
        .unwrap_or(&[])
}

/// Rasterizes `outline` (pixels, relative to the glyph origin's pixel) over
/// the whole pixels of `area` into `bitmap`, through the same stages 3–5 as
/// a fill, so a glyph's edge is antialiased exactly as a path's is.
fn rasterize(
    outline: &RawPath,
    area: Rect,
    tolerance: f64,
    tile: otf_2d_engine_raster::TileGeometry,
    raster: &mut Raster<'_>,
    bitmap: &mut Vec<u8>,
) -> GlyphPlacement {
    bitmap.clear();
    let fits = |v: f64| v.is_finite() && v <= f64::from(u32::MAX);
    if area.is_empty() || !fits(area.width()) || !fits(area.height()) {
        return GlyphPlacement::default();
    }
    let (left, top) = (area.x0, area.y0);
    let (width, height) = (area.width() as u32, area.height() as u32);
    if width == 0 || height == 0 {
        return GlyphPlacement::default();
    }
    bitmap.resize(width as usize * height as usize, 0);

    raster.flattener.reset();
    raster.flattener.add_path(
        &outline.verbs,
        &outline.points,
        Affine::translate(otf_2d_engine_geom::Vec2::new(-left, -top)),
        tolerance,
    );
    clip_segments(
        raster.flattener.segments(),
        0.0,
        0.0,
        width as f32,
        height as f32,
        raster.clipped,
    );
    if !raster.clipped.is_empty() {
        let surface = SurfaceSize::new(width, height);
        let bins = raster.binner.bin(raster.clipped, tile, surface);
        let strips = raster.striper.generate(&bins, FillRule::NonZero);
        strips.write_coverage(0, 0, width, height, bitmap);
    }
    GlyphPlacement {
        left: left as i32,
        top: top as i32,
        width,
        height,
    }
}
