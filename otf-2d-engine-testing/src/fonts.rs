//! Test fonts, all under the SIL Open Font License 1.1 (`fonts/OFL.txt`),
//! copied from the `otf-fonts` repository's `corpus/fonts`:
//!
//! - `NotoSansVF-Subset.ttf`: TrueType, variable (`wdth`, `wght`), composites.
//! - `NotoSansJP-Subset.otf`: CID-keyed CFF, static.
//! - `Cantarell-VF.otf`: CFF2, variable (`wght` 100–800).

use std::sync::Arc;

/// A TrueType variable font: axes `wdth` 62.5–100, `wght` 100–900.
pub const TRUETYPE_VARIABLE: &str = "NotoSansVF-Subset.ttf";
/// A static, CID-keyed CFF font.
pub const CFF: &str = "NotoSansJP-Subset.otf";
/// A CFF2 variable font: axis `wght` 100–800.
pub const CFF2_VARIABLE: &str = "Cantarell-VF.otf";

/// The bytes of a test font by file name.
pub fn bytes(name: &str) -> Arc<[u8]> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fonts")
        .join(name);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("read test font {}: {e}", path.display()))
        .into()
}
