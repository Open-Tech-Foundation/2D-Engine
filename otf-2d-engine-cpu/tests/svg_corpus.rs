//! The M3 gate: resvg's SVG test corpus renders correctly (D-88).
//!
//! Each file under `tests/svg/` is parsed once with `usvg`, which resolves
//! CSS, `use`, units, markers and the like into a plain tree. That tree is
//! drawn twice — through `resvg`, the reference, and through this engine via
//! [`convert`] — so the comparison measures rasterization alone, not SVG
//! parsing, which is not this engine's job.
//!
//! # The comparison
//!
//! The scenes declare [`BlendSpace::Srgb`], as SVG specifies (D-100), so
//! the engine composites as resvg does. Both render onto a transparent
//! target and are read back as straight alpha and straight sRGB colour, each
//! in its own convention (D-32 or D-100 here, as the scene's space says;
//! sRGB-byte premultiplication in resvg). Alpha is linear in both, so where a
//! pixel's alpha differs, coverage or opacity differs. Colour is compared
//! where the pixel is substantially opaque in both, weighted by alpha.
//!
//! A pixel is an *edge* pixel when the reference changes within its 3×3
//! neighbourhood: antialiasing lands there, and the two rasterizers'
//! coverage models differ (D-40), so edges legitimately differ.
//! Away from edges the two must agree tightly; on edges a looser bound
//! catches a misplaced edge without flagging the blend.
//!
//! # The manifest
//!
//! `tests/svg/manifest.txt` lists every file with its outcome:
//!
//! - `pass`;
//! - `unsupported: <feature>` — not drawn by the engine at M3, so not drawn;
//! - `blend: <why>` — alpha is compared as usual, colour is not, because it
//!   differs by design: gradient stops interpolated premultiplied (D-71);
//! - `differs: <why>` — rendered, not compared, because neither reference
//!   models what the engine does; each one checked by hand and explained.
//!
//! The test fails when any file's outcome differs from the manifest, so a
//! regression, a newly passing file and a new corpus file all show up.
//! `OTF_BLESS=1` rewrites it: `pass` and `unsupported` are written as found;
//! `blend` and `differs` entries are hand-written and kept, and a file that
//! fails without one stops the bless.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path as FsPath, PathBuf};

use otf_2d_engine_color::{Color, srgb8_to_linear};
use otf_2d_engine_cpu::{CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_scene::{BlendSpace, Scene};
use resvg::tiny_skia;
use resvg::usvg;

// ------------------------------------------------------------- thresholds

/// Away from edges: alpha within this many codes.
const INTERIOR_ALPHA: u8 = 2;
/// Away from edges: straight colour within this many codes, scaled by the
/// smaller alpha.
const INTERIOR_COLOR: f32 = 3.0;
/// On edges: alpha within this many codes. Coverage agrees closely (D-40);
/// a misplaced edge is off by far more.
const EDGE_ALPHA: u8 = 48;
/// The share of edge pixels allowed beyond [`EDGE_ALPHA`]: corners of
/// joins and caps, where the two strokers place a sliver differently.
const EDGE_SHARE: f64 = 0.02;
/// Colour is compared only where both alphas reach this.
const OPAQUE_ENOUGH: u8 = 128;

// ----------------------------------------------------------- the converter

mod usvg_scene;
use usvg_scene::convert;

// --------------------------------------------------------- rendering both

struct Picture {
    width: u32,
    height: u32,
    /// Straight alpha, `0..=255`, per pixel.
    alpha: Vec<u8>,
    /// Straight sRGB colour per pixel, `0..=1`; zero where alpha is zero.
    color: Vec<[f32; 3]>,
}

/// How much finer the second reference is rendered.
///
/// resvg at 1× carries two approximations of its own: tiny-skia draws a
/// stroke no wider than a device pixel as a hairline, which spreads coverage
/// by its own rule rather than by area, and it flattens curves and measures
/// dashes more coarsely than the engine. Rendered at four times the size
/// and box-filtered down, every stroke is filled as an area and each pixel
/// is the mean of sixteen antialiased samples — close to exact area. But
/// compositing per sample also removes the *conflation* of per-pixel
/// compositing: where two shapes share an antialiased edge, the one beneath
/// shows through a little. resvg at 1× and this engine both do that, by
/// design. So a file passes when it agrees with either reference: each is a
/// legitimate render under its own antialiasing model, and a wrong shape,
/// paint or edge disagrees with both.
const SUPERSAMPLE: u32 = 4;

fn reference(tree: &usvg::Tree, width: u32, height: u32, n: u32) -> Picture {
    let mut pixmap = tiny_skia::Pixmap::new(width * n, height * n).expect("size");
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(n as f32, n as f32),
        &mut pixmap.as_mut(),
    );
    let mut picture = Picture::new(width, height);
    let data = pixmap.data();
    let samples = (n * n) as f32;
    for y in 0..height {
        for x in 0..width {
            // Premultiplied bytes average to the premultiplied mean.
            let mut sum = [0.0f32; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let at = (((y * n + sy) * width * n + x * n + sx) * 4) as usize;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += data[at + c] as f32;
                    }
                }
            }
            let i = (y * width + x) as usize;
            let a = sum[3] / samples;
            picture.alpha[i] = (a + 0.5) as u8;
            if a > 0.0 {
                let s = |c: f32| (c / samples / a).min(1.0);
                picture.color[i] = [s(sum[0]), s(sum[1]), s(sum[2])];
            }
        }
    }
    picture
}

fn ours(scene: &Scene, width: u32, height: u32, pipeline: Pipeline) -> Picture {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = Color::TRANSPARENT;
    params.pipeline = pipeline;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    let mut picture = Picture::new(width, height);
    for (i, p) in pixmap.data().as_chunks::<4>().0.iter().enumerate() {
        let a = p[3];
        picture.alpha[i] = a;
        if a > 0 {
            let alpha = a as f32 / 255.0;
            picture.color[i] = match scene.blend_space() {
                // D-32: each byte encodes the premultiplied linear value.
                BlendSpace::LinearLight => {
                    let s = |c: u8| {
                        otf_2d_engine_color::linear_to_srgb((srgb8_to_linear(c) / alpha).min(1.0))
                    };
                    [s(p[0]), s(p[1]), s(p[2])]
                }
                // D-100: each byte is the encoded value premultiplied, as
                // tiny-skia stores it.
                BlendSpace::Srgb => {
                    let s = |c: u8| (c as f32 / 255.0 / alpha).min(1.0);
                    [s(p[0]), s(p[1]), s(p[2])]
                }
            };
        }
    }
    picture
}

impl Picture {
    fn new(width: u32, height: u32) -> Picture {
        let n = width as usize * height as usize;
        Picture {
            width,
            height,
            alpha: vec![0; n],
            color: vec![[0.0; 3]; n],
        }
    }

    /// Whether the picture changes anywhere in the 3×3 block around `i`.
    fn is_edge(&self, i: usize) -> bool {
        let (w, h) = (self.width as i64, self.height as i64);
        let (x, y) = ((i as i64) % w, (i as i64) / w);
        let here = (self.alpha[i], self.color[i]);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                let j = (ny * w + nx) as usize;
                if self.alpha[j].abs_diff(here.0) > 2 {
                    return true;
                }
                let alpha = self.alpha[j].min(here.0) as f32 / 255.0;
                let differs =
                    (0..3).any(|c| (self.color[j][c] - here.1[c]).abs() * alpha * 255.0 > 2.0);
                if differs {
                    return true;
                }
            }
        }
        false
    }
}

/// How two pictures differ.
#[derive(Debug, Default, Clone)]
struct Difference {
    interior_alpha: usize,
    interior_color: usize,
    edge_pixels: usize,
    edge_alpha: usize,
    worst_interior_alpha: u8,
    worst_interior_color: f32,
}

impl Difference {
    fn passes(&self, colour: bool) -> bool {
        self.interior_alpha == 0
            && (!colour || self.interior_color == 0)
            && self.edge_alpha as f64 <= (self.edge_pixels as f64 * EDGE_SHARE).max(4.0)
    }
}

fn compare(expected: &Picture, actual: &Picture) -> Difference {
    let mut d = Difference::default();
    for i in 0..expected.alpha.len() {
        let (ea, aa) = (expected.alpha[i], actual.alpha[i]);
        let alpha_diff = ea.abs_diff(aa);
        let colour_diff = if ea.min(aa) >= OPAQUE_ENOUGH {
            let weight = ea.min(aa) as f32 / 255.0;
            (0..3)
                .map(|c| (expected.color[i][c] - actual.color[i][c]).abs() * weight * 255.0)
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        if expected.is_edge(i) || actual.is_edge(i) {
            d.edge_pixels += 1;
            if alpha_diff > EDGE_ALPHA {
                d.edge_alpha += 1;
            }
        } else {
            if alpha_diff > INTERIOR_ALPHA {
                d.interior_alpha += 1;
            }
            if colour_diff > INTERIOR_COLOR {
                d.interior_color += 1;
            }
            d.worst_interior_alpha = d.worst_interior_alpha.max(alpha_diff);
            d.worst_interior_color = d.worst_interior_color.max(colour_diff);
        }
    }
    d
}

// --------------------------------------------------------------- the test

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/svg")
}

fn svg_files(dir: &FsPath, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            svg_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "svg") {
            out.push(path);
        }
    }
}

/// One file's outcome, as the manifest spells it.
fn outcome(file: &FsPath, recorded: Option<&str>) -> (String, Option<Difference>) {
    let blend = recorded.is_some_and(|r| r.starts_with("blend:"));
    let differs = recorded.is_some_and(|r| r.starts_with("differs:"));
    let data = std::fs::read(file).expect("read");
    let tree = match usvg::Tree::from_data(
        &data,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    ) {
        Ok(tree) => tree,
        Err(e) => return (format!("unsupported: usvg: {e}"), None),
    };
    let size = tree.size().to_int_size();
    let (width, height) = (size.width(), size.height());
    let scene = match convert(&tree) {
        Ok(scene) => scene,
        Err(feature) => return (format!("unsupported: {feature}"), None),
    };
    let references = [
        reference(&tree, width, height, 1),
        reference(&tree, width, height, SUPERSAMPLE),
    ];
    let actual = ours(&scene, width, height, Pipeline::U8);
    // The f32 pipeline must stand up to the same comparison.
    let float = ours(&scene, width, height, Pipeline::F32);
    if differs {
        // Rendered through both pipelines above without error; not compared.
        return (recorded.unwrap_or_default().to_string(), None);
    }
    let mut best = None;
    let mut passes = false;
    for expected in &references {
        let difference = compare(expected, &actual);
        if difference.passes(!blend) && compare(expected, &float).passes(!blend) {
            passes = true;
            best = Some((difference, expected));
            break;
        }
        if best.is_none() {
            best = Some((difference, expected));
        }
    }
    let (difference, expected) = best.expect("two references");
    let verdict = if passes { "pass" } else { "fail" }.to_string();
    if verdict == "fail"
        && let Ok(dir) = std::env::var("OTF_SVG_DUMP")
    {
        let name = file
            .strip_prefix(corpus_dir())
            .unwrap_or(file)
            .with_extension("")
            .to_string_lossy()
            .replace(['/', '\\'], "__");
        side_by_side(expected, &actual)
            .write_png(FsPath::new(&dir).join(format!("{name}.png")))
            .expect("dump");
        std::fs::write(
            FsPath::new(&dir).join(format!("{name}.ref.alpha")),
            &expected.alpha,
        )
        .expect("dump");
        std::fs::write(
            FsPath::new(&dir).join(format!("{name}.ours.alpha")),
            &actual.alpha,
        )
        .expect("dump");
    }
    (verdict, Some(difference))
}

/// The reference on the left and the engine on the right, over white, at
/// twice the size: for looking at a failure.
fn side_by_side(expected: &Picture, actual: &Picture) -> otf_2d_engine_testing::image::Image {
    let (w, h) = (expected.width, expected.height);
    let mut image = otf_2d_engine_testing::image::Image::new(w * 4 + 8, h * 2);
    for (side, picture) in [expected, actual].into_iter().enumerate() {
        for y in 0..h * 2 {
            for x in 0..w * 2 {
                let i = ((y / 2) * w + x / 2) as usize;
                let a = picture.alpha[i] as f32 / 255.0;
                let c = |k: usize| ((picture.color[i][k] * a + 1.0 - a) * 255.0 + 0.5) as u8;
                image.set_pixel(side as u32 * (w * 2 + 8) + x, y, [c(0), c(1), c(2), 255]);
            }
        }
    }
    image
}

#[test]
fn the_resvg_corpus_renders_as_resvg_does() {
    let root = corpus_dir();
    let manifest_path = root.join("manifest.txt");
    let manifest: BTreeMap<String, String> = std::fs::read_to_string(&manifest_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| l.split_once(" | "))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();

    let mut files = Vec::new();
    svg_files(&root, &mut files);
    // The files are independent; spread them over the machine's cores, so
    // the corpus stays quick in an unoptimised build.
    let names: Vec<String> = files
        .iter()
        .map(|file| {
            file.strip_prefix(&root)
                .expect("inside")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let outcomes = std::sync::Mutex::new(vec![None; files.len()]);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    let found = outcome(file, manifest.get(&names[i]).map(String::as_str));
                    outcomes.lock().expect("no worker panicked")[i] = Some(found);
                }
            });
        }
    });
    let outcomes = outcomes.into_inner().expect("no worker panicked");

    let mut results = BTreeMap::new();
    let mut report = String::new();
    for (name, found) in names.into_iter().zip(outcomes) {
        let recorded = manifest.get(&name).cloned();
        let (verdict, difference) = found.expect("every file was rendered");
        if let Some(d) = &difference {
            let _ = writeln!(
                report,
                "{name}: {verdict} interior a={}/{} c={}/{:.1} edge {}/{}",
                d.interior_alpha,
                d.worst_interior_alpha,
                d.interior_color,
                d.worst_interior_color,
                d.edge_alpha,
                d.edge_pixels
            );
        }
        // A blend entry stands for a pass on alpha: keep its reason.
        let verdict = match (&recorded, verdict.as_str()) {
            (Some(r), "pass") if r.starts_with("blend:") => r.clone(),
            _ => verdict,
        };
        results.insert(name, verdict);
    }
    if let Ok(path) = std::env::var("OTF_SVG_REPORT") {
        std::fs::write(path, &report).expect("report");
    }

    let tally = |prefix: &str| results.values().filter(|v| v.starts_with(prefix)).count();
    eprintln!(
        "{} files: {} pass, {} blend, {} unsupported, {} fail",
        results.len(),
        tally("pass"),
        tally("blend:"),
        tally("unsupported:"),
        tally("fail")
    );

    if std::env::var_os("OTF_BLESS").is_some_and(|v| v != "0") {
        let mut text = String::from(
            "# The M3 SVG gate's outcomes (D-88); see tests/svg_corpus.rs.\n\
             # `blend:` and `differs:` entries are written by hand, after checking the file.\n",
        );
        for (name, verdict) in &results {
            assert!(
                verdict != "fail",
                "{name} fails; fix it or explain it, do not bless it"
            );
            let _ = writeln!(text, "{name} | {verdict}");
        }
        std::fs::write(&manifest_path, text).expect("write manifest");
        return;
    }

    let mut mismatches = Vec::new();
    for (name, verdict) in &results {
        match manifest.get(name) {
            Some(recorded) if recorded == verdict => {}
            Some(recorded) => {
                mismatches.push(format!("{name}: manifest {recorded:?}, now {verdict:?}"))
            }
            None => mismatches.push(format!("{name}: not in the manifest, now {verdict:?}")),
        }
    }
    for name in manifest.keys() {
        if !results.contains_key(name) {
            mismatches.push(format!("{name}: in the manifest but not the corpus"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} files differ from the manifest:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

/// For investigating one file: `OTF_SVG_ONE=<file.svg> OTF_SVG_DUMP=<dir>
/// cargo test --test svg_corpus one_file -- --ignored --nocapture`.
#[test]
#[ignore = "a tool, not a check"]
fn one_file() {
    let Ok(file) = std::env::var("OTF_SVG_ONE") else {
        return;
    };
    let (verdict, difference) = outcome(FsPath::new(&file), None);
    eprintln!("{verdict}: {difference:?}");
}
