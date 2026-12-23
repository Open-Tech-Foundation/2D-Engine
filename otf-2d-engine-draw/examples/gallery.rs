//! Capability tour for the stateless drawing API (Doc 05).
//!
//! ```sh
//! cargo run --release -p otf-2d-engine-draw --example gallery
//! ```
//!
//! Writes each drawing at 1× and 2× into `target/draw-gallery/` (or the
//! directory given as the first argument). The drawings are data only: every
//! shape, transform, clip, gradient, image and tag is a `Step`, and one
//! `build` call turns each into a `Scene`. They exist to show what the API can
//! say today and to give the teams that consume it a picture to look at, not
//! to replace the golden corpus.

use std::path::{Path, PathBuf};

use otf_2d_engine_color::{Cmyk, ProcessColor};
use otf_2d_engine_cpu::{CpuRenderer, ImageView, PixelFormat, Pixmap, RenderParams, RenderStats};
use otf_2d_engine_draw::{
    Affine, BlendMode, Cap, ClipShape, Color, Dash, Drawing, Extend, Fill, Fit, ImageRef, Ink,
    Join, Limits, Point, Radius, Resources, Sampling, Step, Stop, Stroke, Style, Tag, Vec2, build,
};
use otf_2d_engine_scene::Scene;
use otf_2d_engine_testing::image::Image;

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 630;

/// The avatar in the social card and the badge: 192×192, opaque.
const AVATAR: (u32, u32) = (192, 192);

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_srgb8(r, g, b, 255)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_srgb8(r, g, b, a)
}

fn rect(x: f32, y: f32, width: f32, height: f32, radius: f32, style: Style) -> Step {
    Step::Rect {
        x,
        y,
        width,
        height,
        radius: Radius::All(radius),
        style,
    }
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32, style: Style) -> Step {
    Step::Ellipse {
        cx,
        cy,
        rx,
        ry,
        style,
    }
}

fn line(points: &[(f32, f32)], style: Style) -> Step {
    Step::Line {
        points: points
            .iter()
            .map(|&(x, y)| Point::new(x as f64, y as f64))
            .collect(),
        style,
    }
}

fn linear(from: (f32, f32), to: (f32, f32), stops: &[(f32, Color)]) -> Fill {
    Fill::Linear {
        from: Point::new(from.0 as f64, from.1 as f64),
        to: Point::new(to.0 as f64, to.1 as f64),
        stops: stops.iter().map(|&(o, c)| Stop::new(o, c)).collect(),
        extend: Extend::Pad,
    }
}

fn radial(center: (f32, f32), radius: f32, stops: &[(f32, Color)]) -> Fill {
    Fill::Radial {
        center: Point::new(center.0 as f64, center.1 as f64),
        radius,
        stops: stops.iter().map(|&(o, c)| Stop::new(o, c)).collect(),
        extend: Extend::Pad,
    }
}

/// The sunburst avatar: rings and a soft disc, drawn once into pixels and
/// then placed by `Step::Image` like any real photo would be.
fn avatar_pixels() -> Vec<u8> {
    let (w, h) = AVATAR;
    let mut bytes = Vec::with_capacity(w as usize * h as usize * 4);
    let center = (w as f32 - 1.0) * 0.5;
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 - center) / center;
            let dy = (y as f32 - center) / center;
            let r = (dx * dx + dy * dy).sqrt();
            if r > 1.0 {
                bytes.extend([0, 0, 0, 0]);
                continue;
            }
            let angle = dy.atan2(dx);
            let ring = (r * 9.0 + angle * 0.6).sin() * 0.5 + 0.5;
            let shade = (1.0 - r * 0.7) * (0.55 + 0.45 * ring);
            let (red, green, blue) = if r < 0.42 {
                (255.0, 214.0, 150.0)
            } else {
                (70.0, 190.0, 220.0)
            };
            let a = (1.0 - (r - 0.94).max(0.0) * 16.0).clamp(0.0, 1.0);
            bytes.extend([
                (red * shade * a) as u8,
                (green * shade * a) as u8,
                (blue * shade * a) as u8,
                (255.0 * a) as u8,
            ]);
        }
    }
    bytes
}

fn image(x: f32, y: f32, size: f32, radius: f32, fit: Fit, tag: Option<Tag>) -> Step {
    Step::Image {
        image: ImageRef::new(0),
        x,
        y,
        width: size,
        height: size,
        fit,
        radius: Radius::All(radius),
        opacity: 1.0,
        sampling: Sampling::Bilinear,
        tag,
    }
}

/// A row of rounded bars standing in for text, which DA.4 has not landed yet.
fn text_lines(x: f32, y: f32, widths: &[f32], alpha: u8) -> Vec<Step> {
    widths
        .iter()
        .enumerate()
        .map(|(index, width)| {
            rect(
                x,
                y + index as f32 * 26.0,
                *width,
                15.0,
                7.5,
                Style::fill(rgba(255, 255, 255, alpha)),
            )
        })
        .collect()
}

// ------------------------------------------------------------ social card

/// The main tour: a 1200×630 social card. Every feature of DA.1–DA.2 appears
/// at least once — a background gradient, translucent panels, a rounded
/// image with a ring, rotated and clipped groups, a dashed polyline, CMYK and
/// spot swatches, an SVG path icon, a QR-like grid of rects, and tags.
fn social_card() -> Drawing {
    let mut steps = vec![
        // Two soft glows over the background.
        ellipse(
            1010.0,
            70.0,
            320.0,
            240.0,
            Style {
                opacity: 0.6,
                ..Style::fill(radial(
                    (1010.0, 70.0),
                    320.0,
                    &[(0.0, rgba(56, 189, 248, 90)), (1.0, rgba(56, 189, 248, 0))],
                ))
            },
        ),
        ellipse(
            110.0,
            610.0,
            300.0,
            220.0,
            Style {
                opacity: 0.5,
                ..Style::fill(radial(
                    (110.0, 610.0),
                    300.0,
                    &[
                        (0.0, rgba(167, 139, 250, 80)),
                        (1.0, rgba(167, 139, 250, 0)),
                    ],
                ))
            },
        ),
        // The translucent card.
        rect(
            48.0,
            48.0,
            1104.0,
            534.0,
            32.0,
            Style {
                stroke: Some(Stroke::new(rgba(148, 163, 184, 70), 2.0)),
                ..Style::fill(rgba(15, 23, 42, 190))
            },
        ),
        // Header bar, a gradient with a bevelled stroke.
        rect(
            88.0,
            88.0,
            430.0,
            54.0,
            18.0,
            Style {
                stroke: Some(Stroke {
                    join: Join::Bevel,
                    ..Stroke::new(rgba(255, 255, 255, 60), 1.5)
                }),
                ..Style::fill(linear(
                    (88.0, 88.0),
                    (518.0, 142.0),
                    &[
                        (0.0, rgb(34, 211, 238)),
                        (0.55, rgb(99, 102, 241)),
                        (1.0, rgb(192, 38, 211)),
                    ],
                ))
            },
        ),
    ];

    // The "NEW" badge: a rotated group, with a check mark drawn as SVG data.
    steps.push(Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: vec![
            rect(
                0.0,
                0.0,
                128.0,
                52.0,
                26.0,
                Style {
                    stroke: Some(Stroke::new(rgba(15, 23, 42, 120), 2.0)),
                    ..Style::fill(rgb(245, 158, 11))
                },
            ),
            Step::Path {
                data: "M 14 28 L 26 40 L 50 12".into(),
                style: Style {
                    transform: Affine::translate(Vec2::new(56.0, 0.0)),
                    ..Style::stroke(Stroke {
                        cap: Cap::Round,
                        join: Join::Round,
                        ..Stroke::new(rgb(15, 23, 42), 6.0)
                    })
                },
            },
        ],
        transform: Affine::rotate_about(-0.14, Point::new(0.0, 0.0))
            .then(Affine::translate(Vec2::new(548.0, 92.0))),
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: Some(Tag::role("Artifact")),
    });

    steps.extend(text_lines(88.0, 170.0, &[560.0, 470.0, 380.0], 120));

    // The avatar: a ring, the image clipped to a circle, and a tag.
    steps.push(ellipse(
        188.0,
        330.0,
        92.0,
        92.0,
        Style::stroke(Stroke::new(rgba(255, 255, 255, 40), 6.0)),
    ));
    steps.push(image(
        104.0,
        246.0,
        168.0,
        84.0,
        Fit::Cover,
        Some(Tag {
            alt: Some("Portrait".into()),
            ..Tag::role("Figure")
        }),
    ));

    steps.extend(text_lines(300.0, 286.0, &[300.0, 232.0, 260.0], 220));

    // A dashed connector, round caps on every joint.
    steps.push(line(
        &[
            (196.0, 424.0),
            (330.0, 402.0),
            (470.0, 424.0),
            (610.0, 404.0),
        ],
        Style::stroke(Stroke {
            cap: Cap::Round,
            dash: Some(Dash::new(&[11.0, 7.0], 3.0)),
            ..Stroke::new(rgba(148, 163, 184, 150), 3.0)
        }),
    ));

    // CMYK and spot swatches, shown in RGB exactly as the renderer sees them.
    steps.push(ellipse(
        88.0,
        486.0,
        26.0,
        26.0,
        Style {
            opacity: 0.9,
            ..Style::fill(Cmyk::new(1.0, 0.0, 0.0, 0.0))
        },
    ));
    steps.push(ellipse(
        128.0,
        486.0,
        26.0,
        26.0,
        Style {
            opacity: 0.9,
            ..Style::fill(Cmyk::new(0.0, 1.0, 0.0, 0.0))
        },
    ));
    steps.push(ellipse(
        168.0,
        486.0,
        26.0,
        26.0,
        Style {
            opacity: 0.9,
            ..Style::fill(Cmyk::new(0.0, 0.0, 1.0, 0.0))
        },
    ));
    steps.push(rect(
        216.0,
        460.0,
        76.0,
        52.0,
        14.0,
        Style {
            stroke: Some(Stroke::new(rgba(255, 255, 255, 90), 2.0)),
            ..Style::fill(Ink::Spot {
                name: "PANTONE 871 C".into(),
                tint: 0.85,
                alternate: ProcessColor::Rgb(rgb(204, 163, 78)),
            })
        },
    ));
    steps.extend(text_lines(320.0, 468.0, &[300.0, 220.0], 90));

    // A clipped, faded group of diagonal stripes, in the group's own space.
    let mut stripes = Vec::new();
    for i in 0..14 {
        let x = 700.0 + i as f32 * 30.0;
        stripes.push(line(
            &[(x, 220.0), (x + 170.0, 440.0)],
            Style::stroke(Stroke::new(rgba(255, 255, 255, 26), 10.0)),
        ));
    }
    steps.push(Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: stripes,
        transform: Affine::rotate_about(0.06, Point::new(930.0, 330.0)),
        opacity: 0.9,
        blend: BlendMode::SrcOver,
        clip: Some(ClipShape::Rect {
            x: 740.0,
            y: 218.0,
            width: 380.0,
            height: 250.0,
            radius: Radius::All(24.0),
        }),
        tag: None,
    });

    // A star icon, from SVG path data.
    steps.push(Step::Path {
        data: "M 0 -26 L 7.6 -8 L 27 -8 L 11.6 4 L 16.7 23 L 0 12 L -16.7 23 \
               L -11.6 4 L -27 -8 L -7.6 -8 Z"
            .into(),
        style: Style {
            transform: Affine::scale(1.15).then(Affine::translate(Vec2::new(1058.0, 150.0))),
            stroke: Some(Stroke::new(rgba(15, 23, 42, 160), 2.0)),
            ..Style::fill(radial(
                (0.0, 0.0),
                30.0,
                &[(0.0, rgb(254, 240, 138)), (1.0, rgb(245, 158, 11))],
            ))
        },
    });

    // A QR-ish placeholder: a 7×7 grid with the three finder blocks.
    let cell = 15.0;
    let origin = (890.0, 420.0);
    for row in 0..7 {
        for col in 0..7 {
            let finder = (row < 2 && col < 2) || (row < 2 && col > 4) || (row > 4 && col < 2);
            if !finder && (row + col) % 2 == 1 {
                continue;
            }
            steps.push(rect(
                origin.0 + col as f32 * cell,
                origin.1 + row as f32 * cell,
                cell,
                cell,
                2.0,
                Style::fill(rgba(248, 250, 252, if finder { 230 } else { 150 })),
            ));
        }
    }

    Drawing {
        width: WIDTH as f32,
        height: HEIGHT as f32,
        background: Some(linear(
            (0.0, 0.0),
            (0.0, HEIGHT as f32),
            &[
                (0.0, rgb(8, 12, 28)),
                (0.55, rgb(15, 27, 54)),
                (1.0, rgb(30, 27, 66)),
            ],
        )),
        steps,
    }
}

// ------------------------------------------------------------ badge

fn badge() -> Drawing {
    let mut steps = vec![
        rect(
            60.0,
            120.0,
            480.0,
            700.0,
            36.0,
            Style {
                stroke: Some(Stroke::new(rgba(255, 255, 255, 38), 2.0)),
                ..Style::fill(linear(
                    (60.0, 120.0),
                    (540.0, 820.0),
                    &[(0.0, rgba(30, 41, 59, 245)), (1.0, rgba(15, 23, 42, 245))],
                ))
            },
        ),
        // A lanyard hole.
        ellipse(
            300.0,
            170.0,
            20.0,
            20.0,
            Style {
                stroke: Some(Stroke::new(rgba(148, 163, 184, 120), 5.0)),
                ..Style::fill(rgba(8, 12, 28, 255))
            },
        ),
        ellipse(
            300.0,
            380.0,
            110.0,
            110.0,
            Style::stroke(Stroke::new(rgba(56, 189, 248, 90), 6.0)),
        ),
        image(190.0, 270.0, 220.0, 110.0, Fit::Cover, None),
    ];
    steps.extend(text_lines(160.0, 520.0, &[280.0, 200.0], 220));
    steps.extend(text_lines(160.0, 590.0, &[280.0, 240.0, 180.0], 90));

    // A barcode: a group of vertical lines, some thicker than others.
    let mut bars = Vec::new();
    let mut x = 150.0;
    for (index, width) in [2.0, 4.0, 2.0, 6.0, 2.0, 3.0, 5.0, 2.0, 4.0, 2.0, 6.0]
        .into_iter()
        .enumerate()
    {
        bars.push(line(
            &[(x, 700.0), (x, 770.0)],
            Style::stroke(Stroke::new(rgba(248, 250, 252, 210), width)),
        ));
        x += width + 8.0 + (index % 3) as f32 * 3.0;
    }
    steps.push(Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: bars,
        transform: Affine::IDENTITY,
        opacity: 0.9,
        blend: BlendMode::SrcOver,
        clip: Some(ClipShape::Rect {
            x: 140.0,
            y: 690.0,
            width: 320.0,
            height: 90.0,
            radius: Radius::All(10.0),
        }),
        tag: Some(Tag::role("Artifact")),
    });
    Drawing {
        width: 600.0,
        height: 900.0,
        background: Some(radial(
            (300.0, 300.0),
            760.0,
            &[
                (0.0, rgb(30, 58, 95)),
                (0.7, rgb(10, 18, 36)),
                (1.0, rgb(4, 7, 16)),
            ],
        )),
        steps,
    }
}

// ------------------------------------------------------------ certificate

fn certificate() -> Drawing {
    let gold = || Ink::Spot {
        name: "PANTONE 871 C".into(),
        tint: 0.9,
        alternate: ProcessColor::Rgb(rgb(198, 160, 84)),
    };
    let mut steps = vec![
        rect(
            40.0,
            40.0,
            920.0,
            620.0,
            12.0,
            Style::stroke(Stroke::new(gold(), 6.0)),
        ),
        rect(
            56.0,
            56.0,
            888.0,
            588.0,
            6.0,
            Style::stroke(Stroke::new(
                Ink::Spot {
                    name: "PANTONE 871 C".into(),
                    tint: 0.45,
                    alternate: ProcessColor::Rgb(rgb(198, 160, 84)),
                },
                2.0,
            )),
        ),
        // A watermark monogram: a big star, faded and turned.
        Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![Step::Path {
                data: "M 0 -110 L 32 -34 L 114 -34 L 48 14 L 70 92 L 0 46 L -70 92 \
                       L -48 14 L -114 -34 L -32 -34 Z"
                    .into(),
                style: Style::fill(rgba(198, 160, 84, 255)),
            }],
            transform: Affine::rotate_about(-0.22, Point::new(500.0, 330.0))
                .then(Affine::translate(Vec2::new(500.0, 330.0))),
            opacity: 0.07,
            blend: BlendMode::SrcOver,
            clip: None,
            tag: None,
        },
    ];
    // Three centred ornament diamonds.
    for (index, offset) in [-1.0f64, 0.0, 1.0].into_iter().enumerate() {
        let x = 500.0 + offset * 120.0;
        steps.push(Step::Path {
            data: "M 0 -9 L 9 0 L 0 9 L -9 0 Z".into(),
            style: Style {
                opacity: if index == 1 { 1.0 } else { 0.5 },
                transform: Affine::translate(Vec2::new(x, 150.0)),
                ..Style::fill(gold())
            },
        });
    }
    // "Text": a title and two centred paragraphs.
    steps.extend(text_lines(250.0, 210.0, &[500.0, 620.0], 150));
    steps.extend(text_lines(180.0, 300.0, &[640.0, 610.0, 580.0], 80));
    // The seal, with two ribbon tails behind it.
    steps.push(Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: vec![
            Step::Path {
                data: "M 470 540 L 430 640 L 470 620 L 500 660 L 525 570 Z".into(),
                style: Style::fill(Ink::Spot {
                    name: "PANTONE 871 C".into(),
                    tint: 0.55,
                    alternate: ProcessColor::Rgb(rgb(198, 160, 84)),
                }),
            },
            Step::Path {
                data: "M 530 540 L 570 640 L 530 620 L 500 660 L 475 570 Z".into(),
                style: Style::fill(Ink::Spot {
                    name: "PANTONE 871 C".into(),
                    tint: 0.35,
                    alternate: ProcessColor::Rgb(rgb(198, 160, 84)),
                }),
            },
            ellipse(
                500.0,
                520.0,
                72.0,
                72.0,
                Style {
                    stroke: Some(Stroke::new(gold(), 4.0)),
                    ..Style::fill(radial(
                        (500.0, 520.0),
                        72.0,
                        &[(0.0, rgb(245, 224, 170)), (1.0, rgb(190, 148, 72))],
                    ))
                },
            ),
            Step::Path {
                data: "M 478 520 L 494 538 L 526 498".into(),
                style: Style::stroke(Stroke {
                    cap: Cap::Round,
                    join: Join::Round,
                    ..Stroke::new(rgb(92, 64, 20), 7.0)
                }),
            },
        ],
        transform: Affine::IDENTITY,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: Some(Tag {
            role: Some("Figure".into()),
            alt: Some("Certificate seal".into()),
            ..Tag::default()
        }),
    });
    Drawing {
        width: 1000.0,
        height: 700.0,
        background: Some(linear(
            (0.0, 0.0),
            (1000.0, 700.0),
            &[(0.0, rgb(252, 248, 238)), (1.0, rgb(243, 234, 214))],
        )),
        steps,
    }
}

// ------------------------------------------------------------ annotation label

/// The smallest consumer shape: a callout label with a pointer. Its box is
/// the drawing's size, and the tag carries the text a screen reader would
/// read, since DA.4 has not landed.
fn annotation() -> Drawing {
    let pill = rgba(15, 23, 42, 242);
    Drawing {
        width: 420.0,
        height: 180.0,
        background: Some(radial(
            (210.0, 90.0),
            260.0,
            &[(0.0, rgb(30, 41, 59)), (1.0, rgb(8, 12, 28))],
        )),
        steps: vec![
            rect(
                20.0,
                34.0,
                380.0,
                68.0,
                34.0,
                Style {
                    stroke: Some(Stroke::new(rgba(56, 189, 248, 200), 2.0)),
                    ..Style::fill(pill)
                },
            ),
            Step::Path {
                data: "M 186 100 L 204 136 L 168 136 Z".into(),
                style: Style::fill(pill),
            },
            ellipse(62.0, 68.0, 13.0, 13.0, Style::fill(rgb(56, 189, 248))),
            rect(
                92.0,
                56.0,
                190.0,
                12.0,
                6.0,
                Style::fill(rgba(248, 250, 252, 220)),
            ),
            rect(
                92.0,
                76.0,
                130.0,
                9.0,
                4.5,
                Style::fill(rgba(148, 163, 184, 160)),
            ),
            Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(Tag {
                    role: Some("Annotation".into()),
                    alt: Some("Pinned note".into()),
                    ..Tag::default()
                }),
            },
        ],
    }
}

// ------------------------------------------------------------ render and write

struct Gallery {
    name: &'static str,
    drawing: Drawing,
}

fn render(drawing: &Drawing, scale: u32) -> (Image, RenderStats) {
    let mut scene = Scene::new();
    build(
        drawing,
        &mut scene,
        &Resources::images(&SIZES),
        &Limits::default(),
    )
    .expect("the gallery draws what the API allows");
    let pixels = avatar_pixels();
    let views = [ImageView::new(
        &pixels,
        AVATAR.0,
        AVATAR.1,
        PixelFormat::Rgba8Premul,
    )];
    let (width, height) = (drawing.width as u32 * scale, drawing.height as u32 * scale);
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.images = Some(&views);
    params.transform = Affine::scale(scale as f64);
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("the gallery scene renders");
    let image = Image::from_rgba8(width, height, pixmap.into_data()).expect("RGBA8");
    (image, stats)
}

static SIZES: [(u32, u32); 1] = [(AVATAR.0, AVATAR.1)];

fn output_dir() -> PathBuf {
    std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
                .join("draw-gallery")
        })
}

fn write(image: &Image, directory: &Path, name: &str, scale: u32) -> std::io::Result<PathBuf> {
    let path = directory.join(format!("{name}@{scale}x.png"));
    image
        .write_png(&path)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(path)
}

fn main() -> std::io::Result<()> {
    let directory = output_dir();
    let gallery = [
        Gallery {
            name: "social_card",
            drawing: social_card(),
        },
        Gallery {
            name: "badge",
            drawing: badge(),
        },
        Gallery {
            name: "certificate",
            drawing: certificate(),
        },
        Gallery {
            name: "annotation",
            drawing: annotation(),
        },
    ];
    for item in &gallery {
        for scale in [1, 2] {
            let (image, stats) = render(&item.drawing, scale);
            let path = write(&image, &directory, item.name, scale)?;
            println!(
                "{} ({}x{}, {} draws, {} masked, {} skipped)",
                path.display(),
                image.width(),
                image.height(),
                stats.draws_resolved,
                stats.draws_masked,
                stats.draws_skipped,
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gallery_drawing_renders_everything_and_is_deterministic() {
        for item in [
            ("social_card", social_card()),
            ("badge", badge()),
            ("certificate", certificate()),
            ("annotation", annotation()),
        ] {
            let (first, stats) = render(&item.1, 1);
            let (second, _) = render(&item.1, 1);
            assert_eq!(first, second, "{} must render deterministically", item.0);
            assert_eq!(stats.draws_skipped, 0, "{} skipped a draw", item.0);
            assert!(stats.draws_resolved > 0, "{} drew nothing", item.0);

            // Not one flat colour: the drawing actually shows something.
            let first_pixel = first.pixel(0, 0);
            assert!(
                (0..first.height()).step_by(7).any(|y| (0..first.width())
                    .step_by(11)
                    .any(|x| first.pixel(x, y) != first_pixel)),
                "{} is a flat frame",
                item.0
            );
        }
    }

    #[test]
    fn the_social_card_uses_the_whole_feature_set() {
        // A cheap structural check: the drawing is plain data, and rebuilding
        // it twice gives the same steps.
        let a = social_card();
        let b = social_card();
        assert_eq!(a, b);
        assert!(a.steps.len() > 30, "the tour should be substantial");
        let mut scene = Scene::new();
        build(
            &a,
            &mut scene,
            &Resources::images(&SIZES),
            &Limits::default(),
        )
        .expect("the tour builds");
        assert!(!scene.is_empty());
        assert!(
            scene.layers().len() >= 3,
            "clips, fades and tags wrap layers"
        );
    }
}
