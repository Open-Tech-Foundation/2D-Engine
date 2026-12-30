//! Glyph runs (T4.2, D-92): coverage rasterized once per glyph, kept in the
//! glyph cache, and painted like any filled path.
//!
//! A run's glyphs are laid into one coverage buffer over the run's pixels,
//! overlapping glyphs adding up as a fill's overlapping contours do, and the
//! buffer becomes strips for stage 6. So every paint — solid, gradient,
//! image — clips, layers and both pipelines draw text exactly as they draw
//! paths, and a cached glyph serves every colour it is drawn in.
//!
//! Glyphs are keyed coarsely enough to share (D-93): the origin snaps to a
//! quarter pixel across and a whole pixel down, and the shape's 2×2 matrix to
//! a quarter pixel per em. Snapping happens before rasterizing, whether the
//! cache is used or bypassed, so the two draw the same bytes (I-6).

use alloc::vec::Vec;
use std::collections::HashMap;

use otf_2d_engine_cache::{CacheStats, Coverage, GlyphCache, GlyphKey, GlyphPlacement};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_raster::otf_fonts_core::{Font, GlyphId, Rgba};
use otf_2d_engine_raster::{
    Binner, Flattener, GlyphOutlines, ImageView, PixelFormat, RawPath, RenderError, RenderParams,
    RenderStats, Segment, Striper, Strips, StrokeSpec, SurfaceSize, TileGeometry, clip_segments,
};
use otf_2d_engine_scene::{
    Cap, ClipRunDesc, FillRule, FontIdentity, FontRef, GlyphRunDesc, Join, Scene, TextRenderMode,
    TransformRef,
};

/// Glyphs whose bitmap would be wider or taller than this many pixels are
/// rasterized straight into the run, clipped to it, and never cached: one
/// would cost more atlas than it saves (Doc 03 §5).
pub(crate) const LARGE_GLYPH: u32 = 128;

/// Resolved fonts kept across frames. Past this, the least recently used
/// one not drawn this render is dropped, with its glyphs.
const MAX_FACES: usize = 64;

/// Subpixel buckets across a pixel (D-93).
const SUBPIXELS: f64 = 4.0;

/// How far from the origin a glyph may be placed, in pixels: 2^53, past
/// which `f64` no longer holds whole pixels. A glyph's matrix saturates at
/// `i32` quarter pixels per em, so none reaches the surface from beyond
/// it, and placing one there could overflow `i64`.
const FAR: f64 = 9_007_199_254_740_992.0;

/// Synthetic emboldening is keyed in steps of 1/4096 em (D-94).
const EMBOLDEN_STEPS: f64 = 4096.0;

/// Synthetic emboldening, ready to stroke.
#[derive(Clone, Copy)]
struct Bold {
    /// Design units to pixels relative to the bitmap's corner.
    transform: Affine,
    /// The stroke's full width, in design units: the total widening.
    width: f64,
}

/// One font at one variation location, resolved once and kept across frames.
#[derive(Debug)]
struct Face {
    /// Holds the font's bytes alive, so the address that identifies them
    /// cannot be reused by another font while this face exists.
    font: Font,
    coords: Vec<u32>,
    outlines: GlyphOutlines,
    /// The render that last drew from it.
    last_used: u64,
    /// `CPAL` palette 0, for colour glyphs (T4.4). A font without one has
    /// no colour glyphs as far as the renderer is concerned.
    palette: Option<Vec<Rgba>>,
}

impl Face {
    fn is(&self, font: &Font, coords: &[f32]) -> bool {
        std::ptr::eq(self.font.data(), font.data())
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

/// A glyph of a font with a palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorKind {
    /// No colour data: coverage, painted in the run's paint.
    Outline,
    /// Colour data; `foreground` when it uses the text colour, which then
    /// belongs in its cache key.
    Color { foreground: bool },
}

/// The part of a run's transform that decides its glyphs' shapes, snapped as
/// the glyphs are keyed (D-93): design units to pixels, less the translation.
#[derive(Clone, Copy)]
struct RunShape {
    /// Quarter pixels per em.
    matrix: [i32; 4],
    /// Pixels per design unit.
    linear: [f64; 4],
    /// Synthetic bold, in steps of an em and as a width in design units.
    embolden: i32,
    bold_width: f64,
}

impl RunShape {
    /// `None` when the transform is past what a float holds: nothing is drawn.
    fn new(desc: &GlyphRunDesc, transform: Affine, upem: f64) -> Option<RunShape> {
        // Design units to target pixels, without the translation: the part
        // that decides a glyph's shape. Snapped to a quarter pixel per em
        // (D-93), so sizes and scales that differ by less share a bitmap.
        let [a, b, c, d, _, _] = transform.as_coefficients();
        let size = f64::from(desc.size);
        // Synthetic slant (T4.5): a horizontal shear of the em, x += skew·y
        // with y up, folded into the shape so it is keyed and snapped too.
        let skew = f64::from(desc.synthetic_skew);
        let (p0, p1) = (a * size, b * size);
        let per_em = [p0, p1, -c * size + skew * p0, -d * size + skew * p1];
        if !per_em.iter().all(|v| v.is_finite()) {
            return None;
        }
        // Synthetic bold: the total widening, snapped; zero or less draws
        // none, and more than one em draws one em (D-94).
        let embolden = (f64::from(desc.synthetic_bold) * EMBOLDEN_STEPS)
            .round()
            .clamp(0.0, EMBOLDEN_STEPS) as i32;
        let matrix = per_em.map(|v| (v * SUBPIXELS).round() as i32);
        Some(RunShape {
            matrix,
            linear: matrix.map(|q| f64::from(q) / SUBPIXELS / upem),
            embolden,
            bold_width: f64::from(embolden) / EMBOLDEN_STEPS * upem,
        })
    }

    /// How far synthetic bold reaches past an outline, in pixels: half its
    /// width, scaled by at most the sum of the shape's entries.
    fn bold_reach(&self) -> f64 {
        self.bold_width / 2.0 * self.linear.iter().map(|v| v.abs()).sum::<f64>()
    }
}

/// The most glyph extents kept: past it they are all dropped and asked for
/// again (I-10).
const MAX_EXTENTS: usize = 1 << 14;

/// The colour glyph cache: RGBA, under its own budget (T4.4).
#[derive(Debug)]
struct ColorCache(GlyphCache);

impl Default for ColorCache {
    fn default() -> Self {
        ColorCache(GlyphCache::color_with_budget(
            otf_2d_engine_cache::CacheBudgets::default().glyph_color_bytes,
        ))
    }
}

/// Text state, kept across frames.
#[derive(Debug, Default)]
pub(crate) struct Text {
    cache: GlyphCache,
    color_cache: ColorCache,
    /// Whether each (face, glyph) of a font with a palette is a colour
    /// glyph, asked once.
    is_color: HashMap<(u32, u32), ColorKind>,
    /// How far each (face, glyph)'s outline reaches, in design units, or as
    /// a colour glyph (the last of the key) its paint. `None` for nothing.
    extents: HashMap<(u32, u32, bool), Option<Rect>>,
    canvas: crate::color_glyph::ColorCanvas,
    /// One colour glyph's RGBA, and those of this run kept out of the cache.
    color_bitmap: Vec<u8>,
    color_scratch: Vec<u8>,
    /// This run's colour glyphs, drawn after its coverage.
    color_placed: Vec<Placed>,
    /// The window the run is drawn in, whole pixels.
    window: Rect,
    /// Full coverage, for a colour glyph's rectangle of strips.
    ones: Vec<u8>,
    /// A glyph's outline in design units, to stroke for synthetic bold.
    design: RawPath,
    /// The stroke's coverage, united with the fill's.
    stroke_bitmap: Vec<u8>,
    /// Renders so far.
    render: u64,
    faces: Vec<Face>,
    /// This render's face for each of the scene's glyph runs.
    run_faces: Vec<u32>,
    outline: RawPath,
    bitmap: Vec<u8>,
    scratch: Vec<u8>,
    placed: Vec<Placed>,
    /// The run's coverage, before it becomes strips.
    run: Vec<u8>,
    /// The coverage of a text clip's runs together (D-106).
    clip: Vec<u8>,
    /// A run's outlines in its own space, to stroke (D-106).
    pub(crate) stroke_path: RawPath,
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
            + self.color_cache.0.memory_usage()
            + self.is_color.capacity() * 12
            + self.extents.capacity() * core::mem::size_of::<((u32, u32, bool), Option<Rect>)>()
            + self.canvas.memory_usage()
            + self.color_bitmap.capacity()
            + self.color_scratch.capacity()
            + self.color_placed.capacity() * core::mem::size_of::<Placed>()
            + self.ones.capacity()
            + self.run_faces.capacity() * 4
            + self.outline.verbs.capacity()
            + self.outline.points.capacity() * 8
            + self.bitmap.capacity()
            + self.scratch.capacity()
            + self.placed.capacity() * core::mem::size_of::<Placed>()
            + self.run.capacity()
            + self.clip.capacity()
            + self.stroke_path.verbs.capacity()
            + self.stroke_path.points.capacity() * 8
            + self.striper.memory_usage()
    }

    /// The coverage cache's counters, with the colour cache's hits, misses,
    /// bypasses, evictions and compactions added in and its pages reported
    /// apart.
    pub(crate) fn stats(&self) -> CacheStats {
        let (a, c) = (self.cache.stats(), self.color_cache.0.stats());
        CacheStats {
            glyph_hits: a.glyph_hits + c.glyph_hits,
            glyph_misses: a.glyph_misses + c.glyph_misses,
            glyph_bypassed: a.glyph_bypassed + c.glyph_bypassed,
            glyph_color_bytes: c.glyph_coverage_bytes,
            evictions: a.evictions + c.evictions,
            compactions: a.compactions + c.compactions,
            ..a
        }
    }

    pub(crate) fn clear_cache(&mut self) {
        self.cache.clear();
        self.color_cache.0.clear();
        self.is_color.clear();
        self.extents.clear();
        self.faces.clear();
    }

    /// Starts over with glyph atlases of at most `coverage` and `color`
    /// bytes.
    pub(crate) fn set_budget(&mut self, coverage: usize, color: usize) {
        self.cache = GlyphCache::with_budget(coverage);
        self.color_cache = ColorCache(GlyphCache::color_with_budget(color));
    }

    /// Starts over with a colour atlas of `side`² pages within `bytes`.
    pub(crate) fn set_color_pages(&mut self, bytes: usize, side: u32) {
        self.color_cache = ColorCache(GlyphCache::with_format(bytes, side, 4));
    }

    /// Starts over with a glyph atlas of `side`² pages within `bytes`.
    pub(crate) fn set_pages(&mut self, bytes: usize, side: u32) {
        self.cache = GlyphCache::with_pages(bytes, side);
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
        self.render += 1;
        self.cache.begin_frame();
        self.color_cache.0.begin_frame();
        let render = self.render;
        for desc in scene.glyph_runs() {
            // Text that is never drawn needs no font: that of a scanned
            // page often has no outlines at all (D-106).
            if desc.mode == TextRenderMode::Invisible as u32 {
                self.run_faces.push(u32::MAX);
                continue;
            }
            let font_ref = FontRef::new(desc.font);
            let font = params
                .fonts
                .and_then(|fonts| fonts.font(font_ref))
                .ok_or(RenderError::MissingFont(font_ref))?;
            let font = &*font;
            // The face the scene was built with, or nothing is drawn (D-97).
            // The fingerprint is computed once per font file and kept with
            // its bytes, so this costs a load per run.
            let found = FontIdentity::new(font.fingerprint(), font.index());
            let expected = scene.font_identity(font_ref);
            if expected != Some(found) {
                return Err(RenderError::FontMismatch {
                    font: font_ref,
                    expected,
                    found,
                });
            }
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
                    // Palette 0 (T4.4, D-95). A damaged `CPAL` leaves the
                    // font without colour glyphs: its outlines still draw.
                    let palette = match font.palette_count() {
                        Ok(count) if count > 0 => font.palette(0).ok().flatten().map(|p| p.colors),
                        _ => None,
                    };
                    let face = Face {
                        font: font.clone(),
                        coords: coords.iter().map(|c| c.to_bits()).collect(),
                        outlines,
                        last_used: render,
                        palette,
                    };
                    // Past the limit, reuse the least recently used face
                    // this render has not drawn from, dropping its glyphs.
                    let stale = (self.faces.len() >= MAX_FACES)
                        .then(|| {
                            self.faces
                                .iter()
                                .enumerate()
                                .filter(|(_, f)| f.last_used < render)
                                .min_by_key(|(_, f)| f.last_used)
                                .map(|(i, _)| i)
                        })
                        .flatten();
                    match stale {
                        Some(index) => {
                            self.cache.remove_face(index as u32);
                            self.color_cache.0.remove_face(index as u32);
                            self.is_color.retain(|(f, _), _| *f != index as u32);
                            self.extents.retain(|(f, _, _), _| *f != index as u32);
                            self.faces[index] = face;
                            index
                        }
                        None => {
                            self.faces.push(face);
                            self.faces.len() - 1
                        }
                    }
                }
            };
            self.faces[face].last_used = render;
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
        foreground: Rgba,
        params: &RenderParams<'_>,
        raster: &mut Raster<'_>,
        stats: &mut RenderStats,
    ) -> Option<RunCoverage> {
        self.color_placed.clear();
        self.color_scratch.clear();
        let space = scene.blend_space();
        let desc = scene.glyph_runs().get(run)?;
        let face = *self.run_faces.get(run)? as usize;
        let glyphs = scene
            .glyphs()
            .get(desc.glyph_offset as usize..)?
            .get(..desc.glyph_len as usize)?;
        let outlines = &self.faces.get(face)?.outlines;

        let upem = f64::from(outlines.units_per_em());
        let run_shape = RunShape::new(desc, transform, upem)?;
        let RunShape {
            matrix,
            linear,
            embolden,
            bold_width,
        } = run_shape;
        let window = Rect::new(cut.x0.floor(), cut.y0.floor(), cut.x1.ceil(), cut.y1.ceil());
        self.window = window;
        let palette = self.faces.get(face)?.palette.as_deref();

        self.placed.clear();
        self.scratch.clear();
        let mut bounds: Option<(i64, i64, i64, i64)> = None;
        for glyph in glyphs {
            let origin = transform * Point::new(f64::from(glyph.x), f64::from(glyph.y));
            if !(origin.x.is_finite() && origin.y.is_finite()) {
                stats.glyphs_skipped += 1;
                continue;
            }
            // Off every surface: no glyph reaches this far from its origin
            // (the matrix above saturates at `i32`), and past it the pixel
            // sums below would overflow `i64`.
            if origin.x.abs() > FAR || origin.y.abs() > FAR {
                continue;
            }
            // Across, to the nearest quarter pixel; down, to the nearest
            // whole pixel (D-93).
            let quarters = (origin.x * SUBPIXELS).round();
            let ix = (quarters / SUBPIXELS).floor();
            let subpixel = (quarters - ix * SUBPIXELS) as u8;
            let fx = f64::from(subpixel) / SUBPIXELS;
            let (ix, iy) = (ix as i64, origin.y.round() as i64);
            let key = GlyphKey {
                face: face as u32,
                glyph: glyph.id,
                matrix,
                subpixel,
                embolden,
                foreground: 0,
                blend_space: 0,
            };
            let shape = Affine::new([linear[0], linear[1], linear[2], linear[3], fx, 0.0]);

            // A colour glyph (T4.4): painted into RGBA and drawn after the
            // run's coverage, like an image.
            if let Some(palette) = palette {
                let canvas = &mut self.canvas;
                let path = &mut self.outline;
                let kind = *self
                    .is_color
                    .entry((face as u32, glyph.id))
                    .or_insert_with(|| classify(outlines, glyph.id, path, canvas));
                if let ColorKind::Color {
                    foreground: uses_foreground,
                } = kind
                {
                    let key = GlyphKey {
                        face: face as u32,
                        glyph: glyph.id,
                        matrix,
                        subpixel,
                        embolden: 0,
                        // Only a glyph that uses the text colour is keyed by
                        // it: recolouring text repaints no other.
                        foreground: if uses_foreground {
                            u32::from_be_bytes([
                                foreground.r,
                                foreground.g,
                                foreground.b,
                                foreground.a,
                            ])
                        } else {
                            0
                        },
                        blend_space: space as u8,
                    };
                    let job = ColorJob {
                        key,
                        shape,
                        origin: (ix, iy),
                        upem,
                        colors: crate::color_glyph::Colors {
                            palette,
                            foreground,
                            space,
                        },
                    };
                    paint_color_glyph(
                        job,
                        outlines,
                        ColorWork {
                            cache: &mut self.color_cache.0,
                            canvas: &mut self.canvas,
                            path: &mut self.outline,
                            bitmap: &mut self.color_bitmap,
                            scratch: &mut self.color_scratch,
                            placed: &mut self.color_placed,
                        },
                        window,
                        params,
                        raster,
                        stats,
                    );
                    continue;
                }
            }

            let cached = if params.bypass_caches {
                None
            } else {
                self.cache.get(&key)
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
                    let bold = (embolden > 0).then_some(bold_width);
                    if bold.is_some() {
                        self.design.clear();
                        // The same outline read again cannot fail now.
                        let _ = outlines.outline(glyph.id, Affine::IDENTITY, &mut self.design);
                    }
                    let Some(mut extent) = self.outline.control_bounds() else {
                        if !params.bypass_caches {
                            self.cache.insert(key, GlyphPlacement::default(), &[]);
                        }
                        continue;
                    };
                    if bold.is_some() {
                        extent = extent.inflate(run_shape.bold_reach());
                    }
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
                    if let Some(width) = bold {
                        let corner = Affine::translate(otf_2d_engine_geom::Vec2::new(
                            -f64::from(placement.left),
                            -f64::from(placement.top),
                        ));
                        embolden_coverage(
                            &self.design,
                            Bold {
                                transform: corner * shape,
                                width,
                            },
                            placement,
                            params.tolerance,
                            params.tile,
                            raster,
                            &mut self.stroke_bitmap,
                            &mut self.bitmap,
                        );
                    }
                    if large {
                        self.cache.note_bypass();
                    }
                    if !large
                        && !params.bypass_caches
                        && self.cache.insert(key, placement, &self.bitmap)
                    {
                        Some((placement, Source::Cache(key)))
                    } else {
                        // Too large to cache, caches bypassed, or an atlas
                        // full of glyphs this frame draws: for this run only.
                        let offset = self.scratch.len();
                        self.scratch.extend_from_slice(&self.bitmap);
                        Some((placement, Source::Scratch(offset)))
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
            let coverage = match placed.source {
                Source::Cache(key) => match self.cache.coverage(&key) {
                    Some((_, coverage)) => coverage,
                    None => continue,
                },
                Source::Scratch(offset) => Coverage::packed(
                    self.scratch
                        .get(offset..offset + placed.width as usize * placed.height as usize)
                        .unwrap_or(&[]),
                    placed.width,
                    placed.height,
                ),
            };
            let gx0 = placed.x.max(rx0);
            let gx1 = (placed.x + i64::from(placed.width)).min(rx1);
            let gy0 = placed.y.max(ry0);
            let gy1 = (placed.y + i64::from(placed.height)).min(ry1);
            if gx0 >= gx1 || gy0 >= gy1 {
                continue;
            }
            for y in gy0..gy1 {
                let row = coverage.row((y - placed.y) as usize);
                let dst = (y - ry0) as usize * width;
                let (sx, dx) = ((gx0 - placed.x) as usize, (gx0 - rx0) as usize);
                let len = (gx1 - gx0) as usize;
                let (Some(from), Some(to)) = (
                    row.get(sx..sx + len),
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

    /// How far run `run`, drawn through `transform`, can reach: every glyph's
    /// outline or paint where [`Text::coverage`] places it, and its stroke's.
    /// [`Rect::NOTHING`] when it draws nothing, and [`Rect::EVERYTHING`] when
    /// that cannot be told.
    ///
    /// Read from the outlines themselves, control points included, never
    /// guessed from the em: a swash or an accent reaches as far as it does.
    pub(crate) fn extent(
        &mut self,
        scene: &Scene,
        run: usize,
        transform: Affine,
        params: &RenderParams<'_>,
    ) -> Rect {
        let (Some(desc), Some(&index)) = (scene.glyph_runs().get(run), self.run_faces.get(run))
        else {
            return Rect::EVERYTHING;
        };
        let mode = TextRenderMode::from_u32(desc.mode).unwrap_or_default();
        if !mode.fills() && !mode.strokes() {
            return Rect::NOTHING;
        }
        let Some(face) = self.faces.get(index as usize) else {
            return Rect::EVERYTHING;
        };
        let outlines = &face.outlines;
        let upem = f64::from(outlines.units_per_em());
        let Some(shape) = RunShape::new(desc, transform, upem) else {
            return Rect::EVERYTHING;
        };
        let [a, b, c, d] = shape.linear;
        let fill = Affine::new([a, b, c, d, 0.0, 0.0]);
        // The stroke follows the outline before it is snapped or widened.
        let stroke = scene
            .strokes()
            .get(desc.stroke as usize)
            .filter(|_| mode.strokes())
            .map(|stroke| {
                let scale = f64::from(desc.size) / upem;
                let skew = f64::from(desc.synthetic_skew);
                let [a, b, c, d, _, _] = transform.as_coefficients();
                let design = Affine::new([scale, 0.0, scale * skew, -scale, 0.0, 0.0])
                    .then(Affine::new([a, b, c, d, 0.0, 0.0]));
                let reach = crate::extent::stroke_reach(stroke) * transform.max_scale();
                (design, reach)
            });

        let mut reached = Rect::NOTHING;
        for glyph in scene.run_glyphs(desc) {
            let origin = transform * Point::new(f64::from(glyph.x), f64::from(glyph.y));
            if !(origin.x.is_finite() && origin.y.is_finite())
                || origin.x.abs() > FAR
                || origin.y.abs() > FAR
            {
                // Not drawn.
                continue;
            }
            let mut add = |bounds: Rect| {
                let at = otf_2d_engine_geom::Vec2::new(origin.x, origin.y);
                // Snapping moves a glyph by half a pixel at most.
                reached = reached.union(bounds.translate(at).inflate(1.0));
            };
            let mut color = false;
            if mode.fills()
                && let Some(_) = &face.palette
            {
                let (path, canvas) = (&mut self.outline, &mut self.canvas);
                color = *self
                    .is_color
                    .entry((index, glyph.id))
                    .or_insert_with(|| classify(outlines, glyph.id, path, canvas))
                    != ColorKind::Outline;
            }
            if color {
                let bounds = if fill.preserves_axis_alignment() {
                    let (path, canvas) = (&mut self.outline, &mut self.canvas);
                    remember(
                        &mut self.extents,
                        (index, glyph.id, true),
                        params.bypass_caches,
                        || color_extent(outlines, glyph.id, Affine::IDENTITY, path, canvas),
                    )
                    .map(|design| fill.transform_rect_bbox(design))
                } else {
                    // The box of a clip inside a clip, turned, is not the
                    // turned box: found as painting it finds it.
                    let (path, canvas) = (&mut self.outline, &mut self.canvas);
                    color_extent(outlines, glyph.id, fill, path, canvas)
                };
                if let Some(bounds) = bounds {
                    add(bounds);
                }
            }
            if color && stroke.is_none() {
                continue;
            }
            let path = &mut self.outline;
            let design = remember(
                &mut self.extents,
                (index, glyph.id, false),
                params.bypass_caches,
                || {
                    path.clear();
                    match outlines.outline(glyph.id, Affine::IDENTITY, path) {
                        Ok(true) => path.control_bounds(),
                        _ => None,
                    }
                },
            );
            let Some(design) = design else {
                continue;
            };
            if mode.fills() && !color {
                add(fill.transform_rect_bbox(design).inflate(shape.bold_reach()));
            }
            if let Some((place, reach)) = stroke {
                add(place.transform_rect_bbox(design).inflate(reach));
            }
        }
        reached
    }

    /// Builds the outlines of run `run`, in the run's own space, for a
    /// stroke to follow (D-106). `transform` takes that space to pixels.
    /// Each glyph stands where its fill does, snapped alike (D-93), so a
    /// stroke never slides off the fill it goes with. False when there is
    /// nothing to stroke.
    pub(crate) fn outline_run(
        &mut self,
        scene: &Scene,
        run: usize,
        transform: Affine,
        stats: &mut RenderStats,
    ) -> bool {
        self.stroke_path.clear();
        let (Some(desc), Some(&face)) = (scene.glyph_runs().get(run), self.run_faces.get(run))
        else {
            return false;
        };
        let Some(face) = self.faces.get(face as usize) else {
            return false;
        };
        // A run flattened to nothing has no area to stroke either.
        let Some(back) = transform.inverse() else {
            return false;
        };
        let scale = f64::from(desc.size) / f64::from(face.outlines.units_per_em());
        let skew = f64::from(desc.synthetic_skew);
        for glyph in scene.run_glyphs(desc) {
            let origin = transform * Point::new(f64::from(glyph.x), f64::from(glyph.y));
            if !(origin.x.is_finite() && origin.y.is_finite()) {
                stats.glyphs_skipped += 1;
                continue;
            }
            if origin.x.abs() > FAR || origin.y.abs() > FAR {
                continue;
            }
            let at =
                back * Point::new((origin.x * SUBPIXELS).round() / SUBPIXELS, origin.y.round());
            let place = Affine::new([scale, 0.0, scale * skew, -scale, at.x, at.y]);
            let (verbs, points) = (self.stroke_path.verbs.len(), self.stroke_path.points.len());
            let whole = face
                .outlines
                .outline(glyph.id, place, &mut self.stroke_path)
                .is_ok_and(|found| found);
            if !whole {
                self.stroke_path.verbs.truncate(verbs);
                self.stroke_path.points.truncate(points);
                stats.glyphs_skipped += 1;
            }
        }
        !self.stroke_path.verbs.is_empty()
    }

    /// The strips of a text clip (D-106): the union of what `runs` cover of
    /// `rect`, which lies on whole pixels, each drawn through its own
    /// transform and then `after`. A colour glyph covers what it paints.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn clip_strips(
        &mut self,
        scene: &Scene,
        runs: &[ClipRunDesc],
        after: Affine,
        rect: Rect,
        params: &RenderParams<'_>,
        surface: SurfaceSize,
        raster: &mut Raster<'_>,
        stats: &mut RenderStats,
    ) -> Strips<'_> {
        let (left, top) = (rect.x0 as i64, rect.y0 as i64);
        let (width, height) = (rect.width() as usize, rect.height() as usize);
        self.clip.clear();
        self.clip.resize(width * height, 0);
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        for clip in runs {
            let transform = scene
                .transform(TransformRef::new(clip.transform))
                .then(after);
            let covered = self.coverage(
                scene,
                clip.run as usize,
                transform,
                rect,
                black,
                params,
                raster,
                stats,
            );
            if let Some(covered) = covered {
                let (w, h) = (covered.width as usize, covered.height as usize);
                let (x, y) = (
                    (i64::from(covered.x) - left) as usize,
                    (i64::from(covered.y) - top) as usize,
                );
                for row in 0..h {
                    let to = (y + row) * width + x;
                    let (Some(to), Some(from)) = (
                        self.clip.get_mut(to..to + w),
                        self.run.get(row * w..row * w + w),
                    ) else {
                        continue;
                    };
                    for (to, &from) in to.iter_mut().zip(from) {
                        *to = to.saturating_add(from);
                    }
                }
            }
            for placed in &self.color_placed {
                let Some((pixels, stride)) =
                    color_pixels(&self.color_cache, &self.color_scratch, placed)
                else {
                    continue;
                };
                let (x0, x1) = (
                    placed.x.max(left),
                    (placed.x + i64::from(placed.width)).min(left + width as i64),
                );
                let (y0, y1) = (
                    placed.y.max(top),
                    (placed.y + i64::from(placed.height)).min(top + height as i64),
                );
                for y in y0..y1 {
                    for x in x0..x1 {
                        let from = (y - placed.y) as usize * stride + (x - placed.x) as usize * 4;
                        let to = (y - top) as usize * width + (x - left) as usize;
                        if let (Some(to), Some(&alpha)) =
                            (self.clip.get_mut(to), pixels.get(from + 3))
                        {
                            *to = to.saturating_add(alpha);
                        }
                    }
                }
            }
        }
        self.striper.from_bitmap(
            &self.clip,
            rect.x0 as u32,
            rect.y0 as u32,
            width as u32,
            height as u32,
            params.tile,
            surface,
        )
    }

    /// The run buffer and the striper that turns it into strips, borrowed
    /// together.
    pub(crate) fn run_and_striper(&mut self) -> (&[u8], &mut Striper) {
        (&self.run, &mut self.striper)
    }

    /// How many colour glyphs the run being drawn has.
    pub(crate) fn color_glyph_count(&self) -> usize {
        self.color_placed.len()
    }

    /// Colour glyph `index` of the run: its strips (the part of its
    /// rectangle inside the run's window and the target), its pixels, and
    /// where its top-left pixel is.
    pub(crate) fn color_glyph(
        &mut self,
        index: usize,
        surface: SurfaceSize,
        tile: TileGeometry,
    ) -> Option<(Strips<'_>, ImageView<'_>, (i64, i64))> {
        let placed = *self.color_placed.get(index)?;
        let (width, height) = (placed.width, placed.height);
        let (x0, y0) = (
            placed.x.max(self.window.x0 as i64).max(0),
            placed.y.max(self.window.y0 as i64).max(0),
        );
        let x1 = (placed.x + i64::from(width))
            .min(self.window.x1 as i64)
            .min(i64::from(surface.width));
        let y1 = (placed.y + i64::from(height))
            .min(self.window.y1 as i64)
            .min(i64::from(surface.height));
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let len = w as usize * h as usize;
        if self.ones.len() < len {
            self.ones.resize(len, 255);
        }
        let Text {
            striper,
            ones,
            color_cache,
            color_scratch,
            ..
        } = self;
        let (pixels, stride) = color_pixels(color_cache, color_scratch, &placed)?;
        let view = ImageView {
            pixels,
            width,
            height,
            stride,
            format: PixelFormat::Rgba8Premul,
        };
        let strips = striper.from_bitmap(&ones[..len], x0 as u32, y0 as u32, w, h, tile, surface);
        Some((strips, view, (placed.x, placed.y)))
    }
}

/// A placed colour glyph's RGBA, and the bytes from one row to the next.
fn color_pixels<'a>(
    cache: &'a ColorCache,
    scratch: &'a [u8],
    placed: &Placed,
) -> Option<(&'a [u8], usize)> {
    let (width, height) = (placed.width as usize, placed.height as usize);
    match placed.source {
        Source::Cache(key) => Some(cache.0.coverage(&key)?.1.parts()),
        Source::Scratch(offset) => {
            Some((scratch.get(offset..offset + width * height * 4)?, width * 4))
        }
    }
}

/// Whether `glyph` has colour data, and whether it uses the text colour:
/// one walk of its graph. A damaged `COLR` makes it a colour glyph that
/// fails to paint later: skipped, never half-drawn.
fn classify(
    outlines: &GlyphOutlines,
    glyph: u32,
    path: &mut RawPath,
    canvas: &mut crate::color_glyph::ColorCanvas,
) -> ColorKind {
    match outlines.instance().color_format(GlyphId(glyph)) {
        Ok(None) => ColorKind::Outline,
        Ok(Some(_)) => {
            let mut walk = crate::color_glyph::Bounds::new(
                outlines,
                path,
                canvas,
                Affine::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            );
            let _ = outlines.instance().paint_color(GlyphId(glyph), &mut walk);
            ColorKind::Color {
                foreground: walk.uses_foreground,
            }
        }
        Err(_) => ColorKind::Color { foreground: false },
    }
}

/// `key`'s entry of `extents`, worked out by `find` when it is not there. A
/// bypassed cache is neither read nor written, and the answer is the same.
fn remember(
    extents: &mut HashMap<(u32, u32, bool), Option<Rect>>,
    key: (u32, u32, bool),
    bypass: bool,
    find: impl FnOnce() -> Option<Rect>,
) -> Option<Rect> {
    if bypass {
        return find();
    }
    if let Some(found) = extents.get(&key) {
        return *found;
    }
    if extents.len() >= MAX_EXTENTS {
        extents.clear();
    }
    let found = find();
    extents.insert(key, found);
    found
}

/// Where colour glyph `glyph` paints under `shape`, found by walking its
/// graph once without painting; `None` when it paints nothing or its graph is
/// damaged. Outside every clip a fill could reach anywhere; the em square, a
/// quarter em below the baseline, bounds it then.
fn color_extent(
    outlines: &GlyphOutlines,
    glyph: u32,
    shape: Affine,
    path: &mut RawPath,
    canvas: &mut crate::color_glyph::ColorCanvas,
) -> Option<Rect> {
    let upem = f64::from(outlines.units_per_em());
    let em = Rect::new(0.0, -0.25 * upem, upem, upem);
    let mut bounds = crate::color_glyph::Bounds::new(
        outlines,
        path,
        canvas,
        shape,
        crate::color_glyph::transformed(em, shape),
    );
    match outlines.instance().paint_color(GlyphId(glyph), &mut bounds) {
        Ok(Some(_)) => bounds.painted,
        _ => None,
    }
}

/// One colour glyph to place.
struct ColorJob<'a> {
    key: GlyphKey,
    /// Design units to pixels, relative to the origin's pixel.
    shape: Affine,
    origin: (i64, i64),
    upem: f64,
    colors: crate::color_glyph::Colors<'a>,
}

/// What painting a colour glyph uses, borrowed from [`Text`].
struct ColorWork<'a> {
    cache: &'a mut GlyphCache,
    canvas: &'a mut crate::color_glyph::ColorCanvas,
    path: &'a mut RawPath,
    bitmap: &'a mut Vec<u8>,
    scratch: &'a mut Vec<u8>,
    placed: &'a mut Vec<Placed>,
}

/// Finds a colour glyph in the cache or paints it (T4.4, D-95), and places
/// it for the run. A glyph whose paint graph is damaged is skipped whole.
fn paint_color_glyph(
    job: ColorJob<'_>,
    outlines: &GlyphOutlines,
    work: ColorWork<'_>,
    window: Rect,
    params: &RenderParams<'_>,
    raster: &mut Raster<'_>,
    stats: &mut RenderStats,
) {
    let ColorJob {
        key,
        shape,
        origin: (ix, iy),
        upem,
        colors,
    } = job;
    let cached = if params.bypass_caches {
        None
    } else {
        work.cache.get(&key)
    };
    let placed = match cached {
        Some(placement) => {
            stats.glyphs_cached += 1;
            Some((placement, Source::Cache(key)))
        }
        None => {
            // Where it paints: walked once without painting. Outside every
            // clip a fill could reach anywhere; the em square, a quarter em
            // below the baseline, bounds it then.
            let em = Rect::new(0.0, -0.25 * upem, upem, upem);
            let mut bounds = crate::color_glyph::Bounds::new(
                outlines,
                work.path,
                work.canvas,
                shape,
                crate::color_glyph::transformed(em, shape),
            );
            match outlines
                .instance()
                .paint_color(GlyphId(key.glyph), &mut bounds)
            {
                Ok(Some(_)) => {}
                _ => {
                    stats.glyphs_skipped += 1;
                    return;
                }
            }
            let Some(extent) = bounds.painted else {
                // Paints nothing.
                if !params.bypass_caches {
                    work.cache.insert(key, GlyphPlacement::default(), &[]);
                }
                return;
            };
            let full = Rect::new(
                extent.x0.floor(),
                extent.y0.floor(),
                extent.x1.ceil(),
                extent.y1.ceil(),
            );
            if !(full.width().is_finite() && full.height().is_finite()) {
                stats.glyphs_skipped += 1;
                return;
            }
            let large =
                full.width() > f64::from(LARGE_GLYPH) || full.height() > f64::from(LARGE_GLYPH);
            let area = if large {
                full.intersect(
                    window.translate(otf_2d_engine_geom::Vec2::new(-(ix as f64), -(iy as f64))),
                )
            } else {
                full
            };
            if area.is_empty() || area.width() < 1.0 || area.height() < 1.0 {
                return;
            }
            let (width, height) = (area.width() as u32, area.height() as u32);
            let corner = Affine::translate(otf_2d_engine_geom::Vec2::new(-area.x0, -area.y0));
            let mut painter = crate::color_glyph::Paint {
                canvas: work.canvas,
                outlines,
                raster,
                colors,
                tolerance: params.tolerance,
                tile: params.tile,
            };
            if !painter.glyph(key.glyph, width, height, shape.then(corner), work.bitmap) {
                stats.glyphs_skipped += 1;
                return;
            }
            stats.glyphs_rasterized += 1;
            let placement = GlyphPlacement {
                left: area.x0 as i32,
                top: area.y0 as i32,
                width,
                height,
            };
            if large {
                work.cache.note_bypass();
            }
            if !large && !params.bypass_caches && work.cache.insert(key, placement, work.bitmap) {
                Some((placement, Source::Cache(key)))
            } else {
                let offset = work.scratch.len();
                work.scratch.extend_from_slice(work.bitmap);
                Some((placement, Source::Scratch(offset)))
            }
        }
    };
    let Some((placement, source)) = placed else {
        return;
    };
    if placement.width == 0 || placement.height == 0 {
        return;
    }
    work.placed.push(Placed {
        x: ix + i64::from(placement.left),
        y: iy + i64::from(placement.top),
        width: placement.width,
        height: placement.height,
        source,
    });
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

/// Synthetic bold (T4.5, D-94): strokes `design` at `bold.width` with round
/// joins over the bitmap `placement` covers, and unites that coverage with
/// the fill's already in `bitmap`, pixel by pixel. Every stem widens by the
/// stroke's full width, half on each side.
#[allow(clippy::too_many_arguments)]
fn embolden_coverage(
    design: &RawPath,
    bold: Bold,
    placement: GlyphPlacement,
    tolerance: f64,
    tile: otf_2d_engine_raster::TileGeometry,
    raster: &mut Raster<'_>,
    stroke: &mut Vec<u8>,
    bitmap: &mut [u8],
) {
    let (width, height) = (placement.width, placement.height);
    if width == 0 || height == 0 || bitmap.len() != width as usize * height as usize {
        return;
    }
    stroke.clear();
    stroke.resize(bitmap.len(), 0);
    raster.flattener.reset();
    raster.flattener.add_stroke(
        &design.verbs,
        &design.points,
        bold.transform,
        tolerance,
        &StrokeSpec {
            width: bold.width,
            join: Join::Round,
            start_cap: Cap::Butt,
            end_cap: Cap::Butt,
            dash: None,
        },
    );
    clip_segments(
        raster.flattener.segments(),
        0.0,
        0.0,
        width as f32,
        height as f32,
        raster.clipped,
    );
    if raster.clipped.is_empty() {
        return;
    }
    let surface = SurfaceSize::new(width, height);
    let bins = raster.binner.bin(raster.clipped, tile, surface);
    let strips = raster.striper.generate(&bins, FillRule::NonZero);
    strips.write_coverage(0, 0, width, height, stroke);
    for (to, from) in bitmap.iter_mut().zip(stroke.iter()) {
        *to = (*to).max(*from);
    }
}
