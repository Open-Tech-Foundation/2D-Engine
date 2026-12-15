//! Test fonts, all under the SIL Open Font License 1.1 (`fonts/OFL.txt`),
//! copied from the `otf-fonts` repository's `corpus/fonts`:
//!
//! - `NotoSansVF-Subset.ttf`: TrueType, variable (`wdth`, `wght`), composites.
//! - `NotoSansJP-Subset.otf`: CID-keyed CFF, static.
//! - `Cantarell-VF.otf`: CFF2, variable (`wght` 100–800).
//! - `NotoSansVF-Colr.ttf`: `NotoSansVF-Subset.ttf` with `COLR` (v0 and v1,
//!   variable) and two `CPAL` palettes; and `NotoSansVF-ColrDamaged.ttf`,
//!   its twin with a paint cycle (`r`) and a too-deep graph (`u`), from
//!   `crates/otf-fonts-core/tests/fixtures`.
//! - `NotoSansHebrew-Regular.ttf`: TrueType, static, Hebrew (right to left).
//! - `NotoSansTamil-Regular.ttf`: TrueType, static, Tamil shaping.

use std::sync::Arc;

/// A TrueType variable font: axes `wdth` 62.5–100, `wght` 100–900.
pub const TRUETYPE_VARIABLE: &str = "NotoSansVF-Subset.ttf";
/// A static, CID-keyed CFF font.
pub const CFF: &str = "NotoSansJP-Subset.otf";
/// A CFF2 variable font: axis `wght` 100–800.
pub const CFF2_VARIABLE: &str = "Cantarell-VF.otf";

/// A TrueType variable font with colour glyphs: `COLRv1` H (solid), a
/// (linear, clip box), b (two-circle radial, repeat), e (sweep, reflect), f
/// (layers, the foreground colour), g (transforms), i (glyph clip), m
/// (variable), n (`PaintColrGlyph`), o (nested composites), v (v0 and v1);
/// `COLRv0` s; and t without colour. Palette 0: red, green, half-transparent
/// blue, yellow.
pub const COLR: &str = "NotoSansVF-Colr.ttf";
/// [`COLR`] with damaged paint graphs: r is a cycle, u nests too deep.
pub const COLR_DAMAGED: &str = "NotoSansVF-ColrDamaged.ttf";

/// A static TrueType font for Hebrew, set right to left.
pub const HEBREW: &str = "NotoSansHebrew-Regular.ttf";
/// A static TrueType font for Tamil, whose shaping reorders and stacks.
pub const TAMIL: &str = "NotoSansTamil-Regular.ttf";

/// The bytes of a test font by file name.
pub fn bytes(name: &str) -> Arc<[u8]> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fonts")
        .join(name);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("read test font {}: {e}", path.display()))
        .into()
}
