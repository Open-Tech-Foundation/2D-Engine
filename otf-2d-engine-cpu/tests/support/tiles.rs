//! The render origin's contract (D-98): a scene rendered in tiles, each a
//! window onto the surface, gives exactly the bytes of the whole render.
//!
//! Every golden helper calls [`tiles_match`], so each golden scene is also
//! checked in tiles. Standalone, so other crates' tests can include it with
//! `#[path]`.
#![allow(dead_code)]

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Vec2};
use otf_2d_engine_scene::Scene;

/// A grid of tiles: their size, where the first one's top-left is, and
/// how far apart they start. A step larger than the size samples the
/// surface rather than covering it.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub step_x: u32,
    pub step_y: u32,
}

impl Grid {
    fn covering(width: u32, height: u32, x: i32, y: i32) -> Grid {
        Grid {
            width,
            height,
            x,
            y,
            step_x: width,
            step_y: height,
        }
    }
}

/// `value`, made odd, so tile edges fall on every phase of the 4-row bands.
fn odd(value: u32) -> u32 {
    value | 1
}

/// The grids every scene is checked under, for a `width × height` surface:
/// odd sizes that cross the 4-row bands and the 256-column tiles anywhere,
/// one-pixel columns and rows, and a grid starting above and left of the
/// surface, so tiles have negative origins and hang over every edge.
///
/// Sized to the surface, so a large golden costs about as many tiles as a
/// small one: about 50 per grid, the one-pixel strips sampled at a stride.
pub fn grids(width: u32, height: u32) -> [Grid; 4] {
    let stride = |extent: u32| extent.div_ceil(48).max(1);
    [
        Grid::covering(odd((width / 7).max(7)), odd((height / 7).max(5)), 0, 0),
        Grid {
            step_x: stride(width),
            ..Grid::covering(1, height, 0, 0)
        },
        Grid {
            step_y: stride(height),
            ..Grid::covering(width, 1, 0, 0)
        },
        Grid::covering(odd((width / 3).max(33)), odd((height / 5).max(17)), -3, -2),
    ]
}

/// The shift that puts every edge of a scene at a fraction of a pixel
/// against the tiles: the tiles' origins are whole pixels, so this is what
/// "a fractional offset" can mean.
pub const FRACTIONAL: Vec2 = Vec2::new(0.375, 0.625);

/// What device pixel `(x, y)` holds before a render, in the target's format:
/// its first `bytes_per_pixel` bytes. For `Backdrop::Target` (D-107).
pub type Under<'a> = &'a dyn Fn(i32, i32) -> [u8; 16];

/// Renders `scene` under `params` whole, into a `format` target, then in
/// every grid of [`grids`], as it is and moved by [`FRACTIONAL`], and checks
/// every tile's bytes against the matching region of the whole render. A
/// tile's pixels outside the surface must hold the base colour.
pub fn tiles_match(
    scene: &Scene,
    params: &RenderParams<'_>,
    format: PixelFormat,
) -> Result<(), String> {
    tiles_match_onto(scene, params, format, None)
}

/// [`tiles_match`], each target holding `under` before it is drawn into. A
/// tile's pixels outside the surface must be left as they were.
pub fn tiles_match_onto(
    scene: &Scene,
    params: &RenderParams<'_>,
    format: PixelFormat,
    under: Option<Under<'_>>,
) -> Result<(), String> {
    for shift in [Vec2::ZERO, FRACTIONAL] {
        let mut params = *params;
        params.transform = params.transform.then(Affine::translate(shift));
        for grid in grids(params.width, params.height) {
            grid_matches(scene, &params, format, grid, under)
                .map_err(|e| format!("shifted by {shift:?}: {e}"))?;
        }
    }
    Ok(())
}

/// Renders `scene` whole and in `grid`'s tiles, and compares them.
pub fn grid_matches(
    scene: &Scene,
    params: &RenderParams<'_>,
    format: PixelFormat,
    grid: Grid,
    under: Option<Under<'_>>,
) -> Result<(), String> {
    let (width, height) = (params.width, params.height);
    let bytes = format.bytes_per_pixel();
    let mut renderer = CpuRenderer::new();
    let whole = render_onto(
        &mut renderer,
        scene,
        params,
        format,
        None,
        (width, height),
        under,
    )?;
    // A window wholly off the surface shows nothing but the clear.
    let base = render(
        &mut renderer,
        scene,
        params,
        format,
        Some((-1_000_000, -1_000_000)),
        1,
        1,
    )?;

    let mut y = grid.y;
    while y < height as i32 {
        let mut x = grid.x;
        while x < width as i32 {
            let tile = render_onto(
                &mut renderer,
                scene,
                params,
                format,
                Some((x, y)),
                (grid.width, grid.height),
                under,
            )?;
            for row in 0..grid.height {
                for column in 0..grid.width {
                    let (dx, dy) = (x + column as i32, y + row as i32);
                    let at = (row * grid.width + column) as usize * bytes;
                    let got = &tile[at..at + bytes];
                    let inside =
                        (0..width as i32).contains(&dx) && (0..height as i32).contains(&dy);
                    let kept = under.map(|under| under(dx, dy));
                    let want = if inside {
                        let at = (dy as usize * width as usize + dx as usize) * bytes;
                        &whole[at..at + bytes]
                    } else if let Some(kept) = &kept {
                        &kept[..bytes]
                    } else {
                        &base[..]
                    };
                    if got != want {
                        return Err(format!(
                            "{}×{} tile at ({x}, {y}) differs at device pixel ({dx}, {dy}): \
                             {got:?}, whole render {want:?}",
                            grid.width, grid.height
                        ));
                    }
                }
            }
            x += grid.step_x as i32;
        }
        y += grid.step_y as i32;
    }
    Ok(())
}

/// One render into a fresh `width × height` target, a window at `origin`
/// when there is one.
pub fn render(
    renderer: &mut CpuRenderer,
    scene: &Scene,
    params: &RenderParams<'_>,
    format: PixelFormat,
    origin: Option<(i32, i32)>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    render_onto(
        renderer,
        scene,
        params,
        format,
        origin,
        (width, height),
        None,
    )
}

/// [`render`] into a target that holds `under` first.
pub fn render_onto(
    renderer: &mut CpuRenderer,
    scene: &Scene,
    params: &RenderParams<'_>,
    format: PixelFormat,
    origin: Option<(i32, i32)>,
    (width, height): (u32, u32),
    under: Option<Under<'_>>,
) -> Result<Vec<u8>, String> {
    let mut pixmap = Pixmap::new(width, height, format);
    if let Some(under) = under {
        let (left, top) = origin.unwrap_or((0, 0));
        let bytes = format.bytes_per_pixel();
        let mut target = pixmap.as_target();
        for y in 0..height {
            let row = target.row_mut(y).expect("a row");
            for (x, pixel) in row.chunks_exact_mut(bytes).enumerate() {
                pixel.copy_from_slice(&under(left + x as i32, top + y as i32)[..bytes]);
            }
        }
    }
    {
        let target = pixmap.as_target();
        let mut target = match origin {
            Some((x, y)) => target.with_origin(x, y),
            None => target,
        };
        renderer
            .render(scene, &mut target, params)
            .map_err(|e| format!("render at {origin:?} failed: {e}"))?;
    }
    Ok(pixmap.into_data())
}
