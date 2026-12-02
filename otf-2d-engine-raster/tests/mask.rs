//! Clip coverage masks (T3.5), built from strips.

use otf_2d_engine_raster::{Binner, CoverageMask, Segment, Striper, SurfaceSize, TileGeometry};
use otf_2d_engine_scene::FillRule;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Segment> {
    let points = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    (0..4)
        .map(|i| {
            let (ax, ay) = points[i];
            let (bx, by) = points[(i + 1) % 4];
            Segment::new(ax, ay, bx, by)
        })
        .collect()
}

/// Narrows `mask` by the coverage of `segments`.
fn intersect(mask: &mut CoverageMask, segments: &[Segment]) {
    let surface = SurfaceSize::new(64, 32);
    let mut binner = Binner::new();
    let mut striper = Striper::new();
    let bins = binner.bin(segments, TileGeometry::default(), surface);
    mask.intersect(&striper.generate(&bins, FillRule::NonZero));
}

#[test]
fn a_mask_holds_the_coverage_of_its_path() {
    let mut mask = CoverageMask::new();
    mask.reset(0, 0, 12, 6);
    intersect(&mut mask, &rect(2.5, 1.0, 5.5, 3.0));
    for y in 0..6 {
        for x in 0..12 {
            let expected = match (x, y) {
                (2 | 5, 1 | 2) => 128,
                (3 | 4, 1 | 2) => 255,
                _ => 0,
            };
            assert!(
                (mask.at(x, y) as i32 - expected).abs() <= 1,
                "({x}, {y}) holds {}, wanted {expected}",
                mask.at(x, y)
            );
        }
    }
}

#[test]
fn intersecting_multiplies_and_reset_reopens() {
    let mut mask = CoverageMask::new();
    mask.reset(0, 0, 12, 6);
    intersect(&mut mask, &rect(0.0, 0.0, 6.5, 6.0));
    intersect(&mut mask, &rect(4.5, 0.0, 12.0, 6.0));
    // Only columns 4..7 are inside both; the half pixels multiply.
    let row: Vec<u8> = (0..12).map(|x| mask.at(x, 3)).collect();
    assert_eq!(row[..4], [0, 0, 0, 0]);
    assert!((row[4] as i32 - 128).abs() <= 1, "{row:?}");
    assert_eq!(row[5], 255);
    assert!((row[6] as i32 - 128).abs() <= 1, "{row:?}");
    assert_eq!(row[7..], [0, 0, 0, 0, 0]);

    mask.reset(0, 0, 12, 6);
    assert!((0..12).all(|x| mask.at(x, 3) == 255));
}

#[test]
fn coverage_outside_the_mask_rectangle_is_ignored() {
    let mut mask = CoverageMask::new();
    mask.reset(8, 4, 4, 4);
    assert_eq!(mask.rect(), (8, 4, 4, 4));
    // A path far wider than the mask: only its part inside is recorded, and
    // pixels outside the mask stay closed however covered.
    intersect(&mut mask, &rect(0.0, 0.0, 64.0, 32.0));
    for y in 4..8 {
        for x in 8..12 {
            assert_eq!(mask.at(x, y), 255);
        }
    }
    assert_eq!(mask.at(7, 5), 0);
    assert_eq!(mask.at(12, 5), 0);
    assert_eq!(mask.at(9, 3), 0);
}

#[test]
fn a_path_that_misses_the_mask_closes_it() {
    let mut mask = CoverageMask::new();
    mask.reset(0, 0, 8, 8);
    intersect(&mut mask, &rect(40.0, 20.0, 50.0, 30.0));
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(mask.at(x, y), 0);
        }
    }
}
