//! The golden-image corpus for solid fills (T2.6), strokes (T3.2), dashes
//! (T3.3), gradients (T3.4), path clips (T3.5) and print colours (TV.7).
//!
//! Cases are registered explicitly — no macro registry, no link-time
//! collection — so the corpus is a list you can read. Each renders twice, with
//! caches bypassed and not, and the two must be byte-equal before the
//! reference is consulted at all (I-6).
//!
//! Every case draws onto an opaque white background. Nothing here is
//! translucent, so the premultiplied target and the straight-alpha reference
//! PNG hold the same bytes.

mod support;

use otf_2d_engine_color::{Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{
    Cap, ColorStop, ContentTag, Dash, Extend, FillRule, Join, Paint, PaintColor, SceneBuilder,
    StopsRef, StrokeStyle,
};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

use support::{accent, ink, polygon, rect, render_case, star};

const SIZE: u32 = 96;

#[path = "../../otf-2d-engine-scene/tests/support/round_trip.rs"]
mod round_trip;
mod svg_round_trip;
mod usvg_scene;

/// A golden case's scene builder, kept so the TV.2 round trip can read the
/// corpus as vector items too.
type Build = fn(&mut SceneBuilder<'_>);

/// A case's name, its size, and its builder.
type Case = (&'static str, u32, u32, Build);

/// Registers a case, generating the plain `fn` the harness needs, and
/// records its builder in `$builders`.
macro_rules! golden {
    ($suite:expr, $builders:expr; $( $name:ident ($w:expr, $h:expr) = $build:expr; )*) => {
        $(
            fn $name(_bypass_caches: bool) -> Result<Image, String> {
                render_case($w, $h, $build)
            }
            $suite.register(GoldenCase::new(stringify!($name), $name));
            let build: Build = $build;
            $builders.push((stringify!($name), $w, $h, build));
        )*
    };
}

/// Three stops with a translucent middle, used by every gradient case.
fn sunset(sb: &mut SceneBuilder<'_>) -> StopsRef {
    sb.intern_stops(&[
        ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
        ColorStop::new(0.5, Color::from_srgb8(24, 42, 96, 160)),
        ColorStop::new(1.0, Color::from_srgb8(250, 220, 90, 255)),
    ])
    .expect("stops")
}

const EXTENDS: [Extend; 3] = [Extend::Pad, Extend::Repeat, Extend::Reflect];

/// A star, a rotated square, a disc and a rect, nested: the painted region is
/// the intersection of all four. With `tagged`, content tags wrap every
/// layer and draw — which must change no pixel (TV.8, D-66).
fn nested_four_deep(sb: &mut SceneBuilder<'_>, tagged: bool) {
    let tag = |sb: &mut SceneBuilder<'_>, tag: ContentTag<'_>| {
        if tagged {
            sb.push_tag(&tag).expect("push_tag");
        }
    };
    let untag = |sb: &mut SceneBuilder<'_>| {
        if tagged {
            sb.pop_tag().expect("pop_tag");
        }
    };
    let square = PathBuilder::new()
        .rect(Rect::new(-30.0, -30.0, 30.0, 30.0))
        .build();
    let disc = PathBuilder::new()
        .circle(Point::new(56.0, 44.0), 32.0)
        .build();
    let clips = [
        (Affine::IDENTITY, star((48.0, 48.0), 46.0, 5)),
        (
            Affine::rotate(0.35).then(Affine::translate(Vec2::new(48.0, 50.0))),
            square,
        ),
        (Affine::IDENTITY, disc),
        (Affine::IDENTITY, rect(6.0, 20.5, 90.0, 96.0)),
    ];
    tag(
        sb,
        ContentTag::role("Figure")
            .with_alt("Nested clips")
            .with_lang("ta-IN"),
    );
    for (transform, path) in &clips {
        let _ = sb.push_layer(
            otf_2d_engine_color::BlendMode::SrcOver,
            1.0,
            *transform,
            Some(path),
        );
        tag(sb, ContentTag::id("clip-level"));
    }
    tag(sb, ContentTag::role("Artifact"));
    let _ = sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &accent(),
        &rect(0.0, 0.0, 96.0, 96.0),
    );
    untag(sb);
    tag(sb, ContentTag::role("P").with_id("band"));
    let _ = sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &ink(),
        &rect(0.0, 56.0, 96.0, 64.0),
    );
    untag(sb);
    for _ in 0..clips.len() {
        untag(sb);
        let _ = sb.pop_layer();
    }
    untag(sb);
}

fn suite() -> GoldenSuite {
    corpus().0
}

/// The golden suite and every case's scene builder.
fn corpus() -> (GoldenSuite, Vec<Case>) {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    let mut builders: Vec<Case> = Vec::new();

    golden! { suite, builders;
        // ---- Pixel-aligned geometry: no antialiasing anywhere ----
        aligned_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(16.0, 16.0, 80.0, 80.0));
        };
        full_surface_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(0.0, 0.0, 96.0, 96.0));
        };
        single_pixel (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(48.0, 48.0, 49.0, 49.0));
        };

        // ---- Fractional edges: every side antialiased ----
        half_pixel_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(16.5, 16.5, 79.5, 79.5));
        };
        quarter_pixel_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(16.25, 16.75, 79.75, 79.25));
        };
        sub_pixel_sliver (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(48.0, 8.0, 48.3, 88.0));
        };
        hairline_grid (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            for i in 0..8 {
                let at = 8.0 + i as f64 * 10.5;
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(at, 6.0, at + 0.4, 90.0));
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &accent(), &rect(6.0, at, 90.0, at + 0.4));
            }
        };

        // ---- Diagonals and curves ----
        triangle (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &polygon(&[(12.0, 12.0), (84.0, 30.0), (40.0, 84.0)]));
        };
        forty_five_degree_diamond (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &polygon(&[(48.5, 8.5), (88.5, 48.5), (48.5, 88.5), (8.5, 48.5)]));
        };
        circle (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &PathBuilder::new().circle(Point::new(48.0, 48.0), 36.0).build());
        };
        ellipse (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &PathBuilder::new().ellipse(Point::new(48.0, 48.0), Vec2::new(40.0, 22.0)).build());
        };
        rounded_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &PathBuilder::new()
                    .rounded_rect(Rect::new(10.5, 18.5, 85.5, 77.5), RectRadii::uniform(16.0))
                    .build());
        };
        rounded_rect_uneven_radii (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &PathBuilder::new()
                    .rounded_rect(Rect::new(8.0, 8.0, 88.0, 88.0), RectRadii::new(2.0, 20.0, 40.0, 8.0))
                    .build());
        };
        cubic_blob (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.move_to(Point::new(16.0, 48.0));
            b.curve_to(Point::new(16.0, 4.0), Point::new(80.0, 4.0), Point::new(80.0, 48.0));
            b.curve_to(Point::new(80.0, 92.0), Point::new(16.0, 92.0), Point::new(16.0, 48.0));
            b.close();
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &b.build());
        };
        quadratic_leaf (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.move_to(Point::new(14.0, 82.0));
            b.quad_to(Point::new(14.0, 14.0), Point::new(82.0, 14.0));
            b.quad_to(Point::new(82.0, 82.0), Point::new(14.0, 82.0));
            b.close();
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &b.build());
        };

        // ---- Fill rules ----
        star_non_zero (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &star((48.0, 48.0), 40.0, 5));
        };
        star_even_odd (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &ink(), &star((48.0, 48.0), 40.0, 5));
        };
        overlapping_squares_non_zero (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.rect(Rect::new(12.5, 12.5, 60.5, 60.5));
            b.rect(Rect::new(36.5, 36.5, 84.5, 84.5));
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &b.build());
        };
        overlapping_squares_even_odd (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.rect(Rect::new(12.5, 12.5, 60.5, 60.5));
            b.rect(Rect::new(36.5, 36.5, 84.5, 84.5));
            let _ = sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &ink(), &b.build());
        };
        annulus (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.circle(Point::new(48.0, 48.0), 40.0);
            b.circle(Point::new(48.0, 48.0), 20.0);
            let _ = sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &ink(), &b.build());
        };

        // ---- Transforms ----
        rotated_rect (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(
                FillRule::NonZero,
                Affine::rotate_about(0.4, Point::new(48.0, 48.0)),
                &ink(),
                &rect(20.0, 32.0, 76.0, 64.0),
            );
        };
        scaled_and_translated (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let transform = Affine::scale(3.0).then(Affine::translate(Vec2::new(9.5, 13.5)));
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(0.0, 0.0, 8.0, 8.0));
            let _ = sb.fill(FillRule::NonZero, transform, &accent(), &rect(2.0, 2.0, 22.0, 20.0));
        };
        sheared_triangle (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let shear = Affine::new([1.0, 0.0, 0.45, 1.0, -12.0, 0.0]);
            let _ = sb.fill(FillRule::NonZero, shear, &ink(),
                &polygon(&[(20.0, 16.0), (76.0, 16.0), (48.0, 80.0)]));
        };

        // ---- Clipping ----
        rect_clip (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::IDENTITY,
                Some(&rect(24.0, 24.0, 72.0, 72.0)),
            );
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &PathBuilder::new().circle(Point::new(48.0, 48.0), 44.0).build());
            let _ = sb.pop_layer();
        };
        fractional_rect_clip (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::IDENTITY,
                Some(&rect(20.25, 20.75, 75.75, 75.25)),
            );
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(0.0, 0.0, 96.0, 96.0));
            let _ = sb.pop_layer();
        };
        nested_rect_clips (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::IDENTITY,
                Some(&rect(12.0, 12.0, 72.5, 84.0)),
            );
            let _ = sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::IDENTITY,
                Some(&rect(24.5, 6.0, 84.0, 60.0)),
            );
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &accent(), &rect(0.0, 0.0, 96.0, 96.0));
            let _ = sb.pop_layer();
            let _ = sb.pop_layer();
        };

        // ---- Edges of the surface ----
        shape_off_every_edge (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(-20.5, -20.5, 60.5, 60.5));
        };
        shape_entirely_off_surface (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(),
                &rect(200.0, 200.0, 260.0, 260.0));
        };
        many_small_shapes (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            for row in 0..8 {
                for column in 0..8 {
                    let x = 4.0 + column as f64 * 11.3;
                    let y = 4.0 + row as f64 * 11.3;
                    let paint = if (row + column) % 2 == 0 { ink() } else { accent() };
                    let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint,
                        &PathBuilder::new().circle(Point::new(x + 4.0, y + 4.0), 4.2).build());
                }
            }
        };

        // ---- Strokes (T3.2) ----
        stroke_caps (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            for (index, cap) in [Cap::Butt, Cap::Round, Cap::Square].into_iter().enumerate() {
                let y = 24.0 + index as f64 * 24.0;
                let mut b = PathBuilder::new();
                b.move_to(Point::new(24.0, y));
                b.line_to(Point::new(72.0, y));
                let _ = sb.stroke(
                    &StrokeStyle::new(11.0).with_caps(cap),
                    Affine::IDENTITY, &ink(), &b.build());
            }
        };
        stroke_joins (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let joins = [Join::Miter { limit: 4.0 }, Join::Round, Join::Bevel];
            for (index, join) in joins.into_iter().enumerate() {
                let x = 12.0 + index as f64 * 28.0;
                let mut b = PathBuilder::new();
                b.move_to(Point::new(x, 76.0));
                b.line_to(Point::new(x + 11.0, 24.0));
                b.line_to(Point::new(x + 22.0, 76.0));
                let _ = sb.stroke(
                    &StrokeStyle::new(9.0).with_join(join),
                    Affine::IDENTITY, &ink(), &b.build());
            }
        };
        stroke_miter_limit (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The left hairpin is inside the limit and spikes; the right one
            // is past it and gets a bevel instead.
            // The corner's spike is 2.46 half-widths long, so a limit of
            // three keeps it and a limit of two throws it away for a bevel.
            for (index, limit) in [3.0f32, 2.0].into_iter().enumerate() {
                let x = 4.0 + index as f64 * 46.0;
                let mut b = PathBuilder::new();
                b.move_to(Point::new(x, 32.0));
                b.line_to(Point::new(x + 36.0, 48.0));
                b.line_to(Point::new(x, 64.0));
                let _ = sb.stroke(
                    &StrokeStyle::new(8.0).with_join(Join::Miter { limit }),
                    Affine::IDENTITY, &ink(), &b.build());
            }
        };
        stroke_self_intersecting (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // A pentagram: one closed subpath that crosses itself five times,
            // and every crossing is painted once, not twice.
            let _ = sb.stroke(
                &StrokeStyle::new(6.0).with_join(Join::Miter { limit: 4.0 }),
                Affine::IDENTITY, &ink(), &star((48.0, 50.0), 40.0, 5));
        };
        stroke_self_intersecting_curves (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The same, with curves: a lemniscate crosses itself at the middle.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(48.0, 48.0));
            b.curve_to(Point::new(84.0, 12.0), Point::new(96.0, 60.0), Point::new(48.0, 48.0));
            b.curve_to(Point::new(0.0, 36.0), Point::new(12.0, 84.0), Point::new(48.0, 48.0));
            b.close();
            let _ = sb.stroke(
                &StrokeStyle::new(7.0).with_join(Join::Round).with_caps(Cap::Round),
                Affine::IDENTITY, &ink(), &b.build());
        };
        stroke_doubled_back (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Out and back along the same line, then the same for a curve.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(20.0, 30.0));
            b.line_to(Point::new(76.0, 30.0));
            b.line_to(Point::new(20.0, 30.0));
            b.move_to(Point::new(20.0, 66.0));
            b.quad_to(Point::new(48.0, 40.0), Point::new(76.0, 66.0));
            b.quad_to(Point::new(48.0, 40.0), Point::new(20.0, 66.0));
            let _ = sb.stroke(
                &StrokeStyle::new(9.0).with_caps(Cap::Round),
                Affine::IDENTITY, &ink(), &b.build());
        };
        stroke_tighter_than_its_width (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Half the width is past the centre of curvature, so the inner
            // side of the outline turns itself inside out.
            let _ = sb.stroke(
                &StrokeStyle::new(34.0).with_join(Join::Round),
                Affine::IDENTITY, &ink(),
                &PathBuilder::new().circle(Point::new(48.0, 48.0), 10.0).build());
        };
        stroke_curve_and_corner (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let mut b = PathBuilder::new();
            b.move_to(Point::new(14.0, 76.0));
            b.curve_to(Point::new(14.0, 20.0), Point::new(58.0, 20.0), Point::new(58.0, 48.0));
            b.line_to(Point::new(84.0, 20.0));
            let _ = sb.stroke(
                &StrokeStyle::new(8.0).with_join(Join::Round).with_caps(Cap::Round),
                Affine::IDENTITY, &ink(), &b.build());
        };
        stroke_closed_ring (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let _ = sb.stroke(
                &StrokeStyle::new(10.0),
                Affine::IDENTITY, &ink(),
                &PathBuilder::new()
                    .rounded_rect(Rect::new(18.5, 18.5, 77.5, 77.5), RectRadii::uniform(14.0))
                    .build());
        };
        stroke_dot (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Subpaths with no length: a round cap makes a disc, a square cap
            // a square, and a butt cap nothing at all.
            for (index, cap) in [Cap::Round, Cap::Square, Cap::Butt].into_iter().enumerate() {
                let mut b = PathBuilder::new();
                b.move_to(Point::new(24.0 + index as f64 * 24.0, 48.0));
                b.close();
                let _ = sb.stroke(
                    &StrokeStyle::new(16.0).with_caps(cap),
                    Affine::IDENTITY, &ink(), &b.build());
            }
        };
        stroke_under_a_transform (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // A stroke is carried by the transform like everything else, so an
            // uneven scale strokes with an ellipse rather than a circle.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(8.0, 20.0));
            b.line_to(Point::new(40.0, 8.0));
            b.line_to(Point::new(40.0, 32.0));
            let _ = sb.stroke(
                &StrokeStyle::new(5.0).with_join(Join::Round).with_caps(Cap::Round),
                Affine::new([2.0, 0.0, 0.0, 2.6, 6.0, 6.0]), &ink(), &b.build());
        };
        stroke_and_fill_together (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let path = PathBuilder::new()
                .circle(Point::new(48.0, 48.0), 28.0)
                .build();
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &accent(), &path);
            let _ = sb.stroke(&StrokeStyle::new(6.0), Affine::IDENTITY, &ink(), &path);
        };

        // ---- Print colours (TV.7) ----
        print_cmyk_inks (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The process inks and their overprints, then a black ramp, all
            // through the naive conversion.
            let inks = [
                Cmyk::new(1.0, 0.0, 0.0, 0.0),
                Cmyk::new(0.0, 1.0, 0.0, 0.0),
                Cmyk::new(0.0, 0.0, 1.0, 0.0),
                Cmyk::new(1.0, 1.0, 0.0, 0.0),
                Cmyk::new(0.0, 1.0, 1.0, 0.0),
                Cmyk::new(1.0, 0.0, 1.0, 0.0),
            ];
            for (index, ink) in inks.into_iter().enumerate() {
                let x = 4.0 + index as f64 * 15.0;
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::solid(ink), &rect(x, 6.0, x + 13.0, 40.0));
            }
            for step in 0..8 {
                let x = 4.0 + step as f64 * 11.0;
                let k = Cmyk::new(0.0, 0.0, 0.0, step as f32 / 7.0);
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::solid(k), &rect(x, 46.0, x + 11.0, 58.0));
            }
            // Translucent CMYK over the ramp.
            let _ = sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::solid(Cmyk::new(0.0, 0.8, 0.9, 0.0).with_alpha(0.5)),
                &PathBuilder::new().circle(Point::new(48.0, 52.0), 12.0).build(),
            );
        };
        print_cmyk_and_spot_gradients (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // A CMYK ramp, and a spot ramp from paper to full tint drawn as
            // its CMYK alternates.
            let cmyk = sb.intern_stops(&[
                ColorStop::new(0.0, Cmyk::new(1.0, 0.0, 0.0, 0.0)),
                ColorStop::new(0.5, Cmyk::new(0.0, 0.0, 1.0, 0.0)),
                ColorStop::new(1.0, Cmyk::new(0.0, 1.0, 0.0, 0.2)),
            ]).expect("stops");
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::LinearGradient {
                start: Point::new(6.0, 0.0),
                end: Point::new(90.0, 0.0),
                stops: cmyk,
                extend: Extend::Pad,
            }, &rect(6.0, 8.0, 90.0, 40.0));
            let spot = sb.spot("PANTONE 185 C").expect("spot");
            let tinted = |tint: f32| PaintColor::Spot {
                spot,
                tint,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.91 * tint, 0.76 * tint, 0.0)),
            };
            let ramp = sb.intern_stops(&[ColorStop::new(0.0, tinted(0.0)), ColorStop::new(1.0, tinted(1.0))])
                .expect("stops");
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::RadialGradient {
                center: Point::new(48.0, 68.0),
                radius: 24.0,
                focal: None,
                stops: ramp,
                extend: Extend::Pad,
            }, &rect(6.0, 46.0, 90.0, 90.0));
        };

        // ---- Path clips (T3.5) ----
        clip_circle_over_stripes (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Stripes crossing a disc clip: every stripe edge meets the
            // antialiased arc.
            let disc = PathBuilder::new().circle(Point::new(48.0, 48.0), 34.5).build();
            let _ = sb.push_layer(otf_2d_engine_color::BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&disc));
            for index in 0..8 {
                let x = index as f64 * 12.0;
                let paint = if index % 2 == 0 { ink() } else { accent() };
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(x, 0.0, x + 12.0, 96.0));
            }
            let _ = sb.pop_layer();
        };
        clip_nested_four_deep (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            nested_four_deep(sb, false);
        };
        clip_gradient_and_stroke (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // A rounded rect under a skew clips a radial gradient and a thick
            // curved stroke that runs out of it on both sides.
            let card = PathBuilder::new()
                .rounded_rect(Rect::new(14.0, 18.0, 82.0, 78.0), RectRadii::uniform(14.0))
                .build();
            let _ = sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::skew(0.25, 0.0).then(Affine::translate(Vec2::new(-12.0, 0.0))),
                Some(&card),
            );
            let stops = sunset(sb);
            let paint = Paint::RadialGradient {
                center: Point::new(40.0, 40.0),
                radius: 40.0,
                focal: Some(Point::new(30.0, 34.0)),
                stops,
                extend: Extend::Pad,
            };
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(0.0, 0.0, 96.0, 96.0));
            let mut wave = PathBuilder::new();
            wave.move_to(Point::new(0.0, 70.0));
            wave.curve_to(Point::new(30.0, 10.0), Point::new(64.0, 100.0), Point::new(96.0, 30.0));
            let _ = sb.stroke(&StrokeStyle::new(8.0), Affine::IDENTITY, &ink(), &wave.build());
            let _ = sb.pop_layer();
        };

        // ---- Gradients (T3.4) ----
        gradient_linear_extends (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Pad, repeat and reflect, top to bottom, on a diagonal axis a
            // third of the bar long.
            let stops = sunset(sb);
            for (index, extend) in EXTENDS.into_iter().enumerate() {
                let y = 8.0 + index as f64 * 28.0;
                let paint = Paint::LinearGradient {
                    start: Point::new(30.0, y),
                    end: Point::new(50.0, y + 12.0),
                    stops,
                    extend,
                };
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(6.0, y, 90.0, y + 24.0));
            }
        };
        gradient_radial_extends (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            let stops = sunset(sb);
            for (index, extend) in EXTENDS.into_iter().enumerate() {
                let centre = Point::new(18.0 + index as f64 * 30.0, 48.0);
                let paint = Paint::RadialGradient { center: centre, radius: 7.0, focal: None, stops, extend };
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint,
                    &PathBuilder::new().circle(centre, 14.0).build());
            }
        };
        gradient_focal (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Left: the focal point off-centre inside the circle. Right: the
            // focal point outside it, which paints only the cone between them.
            let stops = sunset(sb);
            let paint = Paint::RadialGradient {
                center: Point::new(26.0, 48.0),
                radius: 20.0,
                focal: Some(Point::new(18.0, 40.0)),
                stops,
                extend: Extend::Pad,
            };
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(4.0, 26.0, 48.0, 70.0));
            let paint = Paint::RadialGradient {
                center: Point::new(80.0, 48.0),
                radius: 10.0,
                focal: Some(Point::new(52.0, 48.0)),
                stops,
                extend: Extend::Pad,
            };
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(50.0, 20.0, 94.0, 76.0));
        };
        gradient_conic (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Pad, repeat and reflect over a quarter turn, started an eighth
            // round; then one under a skew, its seam a hard edge.
            let stops = sunset(sb);
            for (index, extend) in EXTENDS.into_iter().enumerate() {
                let centre = Point::new(18.0 + index as f64 * 30.0, 24.0);
                let paint = Paint::ConicGradient {
                    center: centre,
                    start_angle: core::f64::consts::FRAC_PI_4,
                    turns: (0.125, 0.375),
                    stops,
                    extend,
                };
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint,
                    &PathBuilder::new().circle(centre, 14.0).build());
            }
            let paint = Paint::ConicGradient {
                center: Point::new(48.0, 68.0),
                start_angle: 0.0,
                turns: (0.0, 1.0),
                stops,
                extend: Extend::Pad,
            };
            let _ = sb.fill(
                FillRule::NonZero,
                Affine::skew(0.3, 0.0).then(Affine::translate(Vec2::new(-20.0, 0.0))),
                &paint,
                &rect(10.0, 46.0, 86.0, 90.0),
            );
        };
        gradient_hard_stops_and_alpha (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Stripes behind show what the translucent stops let through; the
            // hard stop at the middle is a clean edge.
            for column in 0..6 {
                let x = column as f64 * 16.0;
                let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(x, 0.0, x + 8.0, 96.0));
            }
            let stops = sb.intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
                ColorStop::new(0.5, Color::from_srgb8(206, 68, 44, 0)),
                ColorStop::new(0.5, Color::from_srgb8(250, 220, 90, 255)),
                ColorStop::new(1.0, Color::from_srgb8(250, 220, 90, 40)),
            ]).expect("stops");
            let paint = Paint::LinearGradient {
                start: Point::new(8.0, 0.0),
                end: Point::new(88.0, 0.0),
                stops,
                extend: Extend::Pad,
            };
            let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &rect(4.0, 24.0, 92.0, 72.0));
        };
        gradient_on_a_transformed_stroke (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The gradient lives in the path's coordinates, so the rotation and
            // uneven scale carry it along with the ring.
            let stops = sunset(sb);
            let paint = Paint::LinearGradient {
                start: Point::new(-20.0, 0.0),
                end: Point::new(20.0, 0.0),
                stops,
                extend: Extend::Reflect,
            };
            let ring = PathBuilder::new().circle(Point::new(0.0, 0.0), 22.0).build();
            let transform = Affine::new([1.6, 0.0, 0.0, 1.0, 0.0, 0.0])
                .then(Affine::rotate(0.6))
                .then(Affine::translate(Vec2::new(48.0, 48.0)));
            let _ = sb.stroke(&StrokeStyle::new(9.0), transform, &paint, &ring);
        };

        // ---- Dashes (T3.3) ----
        dash_caps (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The same pattern under each cap: butt dashes are their length,
            // round and square ones grow half a width at each end.
            for (index, cap) in [Cap::Butt, Cap::Round, Cap::Square].into_iter().enumerate() {
                let y = 24.0 + index as f64 * 24.0;
                let mut b = PathBuilder::new();
                b.move_to(Point::new(10.0, y));
                b.line_to(Point::new(86.0, y));
                let _ = sb.stroke(
                    &StrokeStyle::new(8.0).with_caps(cap).with_dash(Dash::new(&[12.0, 10.0], 0.0)),
                    Affine::IDENTITY, &ink(), &b.build());
            }
        };
        dash_along_curves (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Measured along the curve, across a corner, with an odd pattern
            // that repeats to even and an offset into it.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(12.0, 80.0));
            b.curve_to(Point::new(12.0, 10.0), Point::new(60.0, 10.0), Point::new(60.0, 46.0));
            b.line_to(Point::new(86.0, 16.0));
            let _ = sb.stroke(
                &StrokeStyle::new(6.0)
                    .with_join(Join::Round)
                    .with_caps(Cap::Round)
                    .with_dash(Dash::new(&[14.0, 6.0, 3.0], 4.0)),
                Affine::IDENTITY, &ink(), &b.build());
        };
        dash_closed_through_the_start (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // The last dash runs through the top-left corner into the first,
            // so that corner is a miter like the others, not two butt ends.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(20.0, 20.0));
            b.line_to(Point::new(76.0, 20.0));
            b.line_to(Point::new(76.0, 76.0));
            b.line_to(Point::new(20.0, 76.0));
            b.close();
            let _ = sb.stroke(
                &StrokeStyle::new(8.0)
                    .with_join(Join::Miter { limit: 4.0 })
                    .with_dash(Dash::new(&[30.0, 14.0], 12.0)),
                Affine::IDENTITY, &ink(), &b.build());
        };
        dash_dots (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Zero-length dashes: discs under a round cap, squares turned to
            // the path under a square cap, round a circle.
            let ring = PathBuilder::new().circle(Point::new(48.0, 48.0), 32.0).build();
            let _ = sb.stroke(
                &StrokeStyle::new(7.0).with_caps(Cap::Round).with_dash(Dash::new(&[0.0, 12.0], 0.0)),
                Affine::IDENTITY, &ink(), &ring);
            let inner = PathBuilder::new().circle(Point::new(48.0, 48.0), 16.0).build();
            let _ = sb.stroke(
                &StrokeStyle::new(6.0).with_caps(Cap::Square).with_dash(Dash::new(&[0.0, 12.5], 0.0)),
                Affine::IDENTITY, &accent(), &inner);
        };
        dash_under_a_transform (SIZE, SIZE) = |sb: &mut SceneBuilder<'_>| {
            // Dashes are measured in path units, so the transform stretches
            // them along with the stroke.
            let mut b = PathBuilder::new();
            b.move_to(Point::new(4.0, 6.0));
            b.line_to(Point::new(40.0, 6.0));
            b.move_to(Point::new(4.0, 20.0));
            b.line_to(Point::new(40.0, 32.0));
            let _ = sb.stroke(
                &StrokeStyle::new(3.0).with_dash(Dash::new(&[6.0, 3.0], 0.0)),
                Affine::new([2.2, 0.0, 0.0, 2.2, 4.0, 6.0]), &ink(), &b.build());
        };
    }

    (suite, builders)
}

#[test]
fn golden_corpus() {
    let suite = suite();
    assert!(
        suite.len() >= 20,
        "T2.6 requires at least 20 cases, the corpus has {}",
        suite.len()
    );
    suite.run_or_panic();
}

/// TV.8: a scene with content tags rasterizes byte-identically to the golden
/// of the same scene without them.
#[test]
fn content_tags_render_exactly_like_the_untagged_golden() {
    let golden = Image::read_png(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/clip_nested_four_deep.png"
    ))
    .expect("golden");
    let tagged = render_case(SIZE, SIZE, |sb| nested_four_deep(sb, true)).expect("render");
    assert!(
        tagged.data() == golden.data(),
        "content tags changed the pixels"
    );
}

/// TV.2: every golden scene, read back as vector items and rebuilt through
/// `SceneBuilder`, resolves to the same items.
#[test]
fn the_golden_corpus_round_trips_through_vector_items() {
    let (_, builders) = corpus();
    assert!(builders.len() >= 20);
    let mut items = 0;
    for (name, _, _, build) in builders {
        let mut scene = otf_2d_engine_scene::Scene::new();
        {
            let mut sb = SceneBuilder::new(&mut scene);
            build(&mut sb);
        }
        let read = std::panic::catch_unwind(|| round_trip::assert_round_trip(&scene))
            .unwrap_or_else(|_| panic!("{name} does not round-trip"));
        items += read;
    }
    assert!(items > 100, "the corpus read back only {items} items");
}

/// Every golden scene, written to SVG and rendered back, matches its own
/// render within the parity tolerance (`svg_round_trip`).
#[test]
fn the_golden_corpus_survives_svg() {
    let (_, cases) = corpus();
    assert!(cases.len() >= 50);
    for (name, width, height, build) in cases {
        let scene = svg_round_trip::pixel_scene(build);
        let result = svg_round_trip::round_trip(&scene, width, height, &Default::default());
        // Its right half puts the focal point outside the circle, which
        // SVG 1.1 moves onto the circle: refused rather than drawn wrong.
        if name == "gradient_focal" {
            let error = result.expect_err(name);
            assert!(error.contains("focal point outside"), "{name}: {error}");
        } else if name == "gradient_conic" {
            // SVG has no conic gradient (D-118).
            let error = result.expect_err(name);
            assert!(error.contains("a conic gradient"), "{name}: {error}");
        } else {
            result.unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}

/// The left half of `gradient_focal`, whose focal point is inside the
/// circle: SVG 1.1 draws that one as the scene does.
#[test]
fn a_focal_point_inside_its_circle_survives_svg() {
    let scene = svg_round_trip::pixel_scene(|sb| {
        let stops = sunset(sb);
        let paint = Paint::RadialGradient {
            center: Point::new(26.0, 48.0),
            radius: 20.0,
            focal: Some(Point::new(18.0, 40.0)),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(4.0, 26.0, 48.0, 70.0),
        )
        .expect("fill");
    });
    svg_round_trip::round_trip(&scene, SIZE, SIZE, &Default::default()).expect("round trip");
}

/// D-100: every golden scene declared in sRGB renders as tiles equal to
/// the whole render, and its two pipelines agree as closely as they do in
/// linear light.
#[test]
fn the_golden_corpus_in_srgb_tiles_and_agrees_across_pipelines() {
    use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
    use otf_2d_engine_scene::BlendSpace;

    let (_, cases) = corpus();
    for (name, width, height, build) in cases {
        let mut scene = otf_2d_engine_scene::Scene::new();
        {
            let mut sb = SceneBuilder::new(&mut scene);
            sb.set_blend_space(BlendSpace::Srgb).unwrap();
            build(&mut sb);
            sb.finish().unwrap();
        }
        let mut params = RenderParams::new(width, height);
        params.base_color = support::background();
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        support::tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// D-100: a golden scene declared in sRGB is drawn by an SVG viewer, from
/// the writer's SVG, as the engine draws it: resvg's render of the SVG
/// against the engine's render of the scene, translucency and layers
/// included. Bytes are compared away from edges, where only the blend
/// could make them differ: on edges resvg samples coverage where the
/// engine integrates it (D-40), which the reference and corpus tests bound.
#[test]
fn the_golden_corpus_in_srgb_draws_in_an_svg_viewer_as_here() {
    use otf_2d_engine_scene::BlendSpace;

    let (_, cases) = corpus();
    let mut compared = 0;
    for (name, width, height, build) in cases {
        let scene = svg_round_trip::pixel_scene(|sb| {
            sb.set_blend_space(BlendSpace::Srgb).unwrap();
            build(sb);
        });
        let lent = Default::default();
        let Ok(svg) = svg_round_trip::write(&scene, width, height, &lent) else {
            assert!(
                matches!(name, "gradient_focal" | "gradient_conic"),
                "{name} was refused"
            );
            continue;
        };
        svg_round_trip::round_trip(&scene, width, height, &lent)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let ours = svg_round_trip::render(&scene, width, height, None, None).unwrap();
        let viewer = svg_round_trip::viewer(&svg, width, height).unwrap();
        let interior = viewer_difference(&ours, &viewer, width, height);
        // Two opaque strokes whose interiors are resvg's stroker, not the
        // blend: a stroke wider than its circle's diameter, which turns
        // inside out, and zero-length dashes whose square caps resvg turns
        // otherwise.
        if matches!(name, "stroke_tighter_than_its_width" | "dash_dots") {
            continue;
        }
        assert!(
            interior <= 1,
            "{name}: away from edges the viewer differs by {interior} codes"
        );
        compared += 1;
    }
    assert!(compared >= 50, "only {compared} scenes compared");
}

/// The largest byte difference between `ours` and `viewer` away from
/// edges: where the viewer's render is the same across the pixel's 3×3
/// neighbourhood.
fn viewer_difference(ours: &[u8], viewer: &[u8], width: u32, height: u32) -> u8 {
    let (w, h) = (width as i64, height as i64);
    let mut interior = 0u8;
    for y in 0..h {
        for x in 0..w {
            let at = ((y * w + x) * 4) as usize;
            let flat = (-1..=1).all(|dy| {
                (-1..=1).all(|dx| {
                    let (nx, ny) = (x + dx, y + dy);
                    let near = ((ny * w + nx) * 4) as usize;
                    !(0..w).contains(&nx)
                        || !(0..h).contains(&ny)
                        || viewer[near..near + 4] == viewer[at..at + 4]
                })
            });
            let worst = (0..4)
                .map(|c| ours[at + c].abs_diff(viewer[at + c]))
                .max()
                .unwrap_or(0);
            if flat {
                interior = interior.max(worst);
            }
        }
    }
    interior
}
