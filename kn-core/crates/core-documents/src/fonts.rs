//! The vendored fonts (spec p6/12 C20): Noto Sans, Noto Serif (regular, bold, italic, bold
//! italic), Noto Sans Mono (regular, bold) and Arimo (as Noto Sans; Arial's letter widths, kn-dev
//! spec p6/18 R9), under the SIL Open Font License 1.1 (`fonts/OFL.txt`, Arimo's
//! `fonts/OFL-Arimo.txt`), each pinned by its `sha256` in `fonts/fonts.json` with the release it came
//! from. They are in kn-core's binary and passed to the renderer per call: only the family the
//! template uses. No tenant font upload, and no CJK font: text the fonts cannot draw renders as
//! the missing glyph and is counted.

/// A vendored font file.
#[derive(Clone, Copy, Debug)]
pub struct FontFile {
    /// `noto-sans`, `noto-serif`, `noto-sans-mono` or `arimo`: a template's `style.font`.
    pub family: &'static str,
    /// The file's name in `fonts/`.
    pub file: &'static str,
    /// The file's bytes.
    pub data: &'static [u8],
}

macro_rules! font {
    ($family:literal, $file:literal) => {
        FontFile {
            family: $family,
            file: $file,
            data: include_bytes!(concat!("../fonts/", $file)),
        }
    };
}

/// Every vendored font, in `fonts.json`'s order.
pub const FONTS: [FontFile; 14] = [
    font!("noto-sans", "NotoSans-Regular.ttf"),
    font!("noto-sans", "NotoSans-Bold.ttf"),
    font!("noto-sans", "NotoSans-Italic.ttf"),
    font!("noto-sans", "NotoSans-BoldItalic.ttf"),
    font!("noto-serif", "NotoSerif-Regular.ttf"),
    font!("noto-serif", "NotoSerif-Bold.ttf"),
    font!("noto-serif", "NotoSerif-Italic.ttf"),
    font!("noto-serif", "NotoSerif-BoldItalic.ttf"),
    font!("noto-sans-mono", "NotoSansMono-Regular.ttf"),
    font!("noto-sans-mono", "NotoSansMono-Bold.ttf"),
    font!("arimo", "Arimo-Regular.ttf"),
    font!("arimo", "Arimo-Bold.ttf"),
    font!("arimo", "Arimo-Italic.ttf"),
    font!("arimo", "Arimo-BoldItalic.ttf"),
];

/// The files of one family; empty for an unknown family.
pub fn family(family: &str) -> impl Iterator<Item = &'static FontFile> {
    FONTS.iter().filter(move |font| font.family == family)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::sha256_hex;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Manifest {
        licence: String,
        fonts: Vec<Entry>,
    }

    #[derive(Deserialize)]
    struct Entry {
        file: String,
        family: String,
        sha256: String,
        bytes: usize,
        /// Its licence file, when it is not the manifest's.
        licence: Option<String>,
    }

    #[test]
    fn every_font_matches_its_digest() {
        let manifest: Manifest = serde_json::from_str(include_str!("../fonts/fonts.json")).unwrap();
        assert_eq!(manifest.licence, "OFL.txt");
        assert!(include_str!("../fonts/OFL.txt").contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(include_str!("../fonts/OFL-Arimo.txt").contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert_eq!(manifest.fonts.len(), FONTS.len());
        for (font, entry) in FONTS.iter().zip(&manifest.fonts) {
            assert_eq!(font.file, entry.file);
            assert_eq!(font.family, entry.family);
            assert_eq!(font.data.len(), entry.bytes, "{}", font.file);
            assert_eq!(sha256_hex(font.data), entry.sha256, "{}", font.file);
            let own = (font.family == "arimo").then_some("OFL-Arimo.txt");
            assert_eq!(entry.licence.as_deref(), own, "{}", font.file);
        }
    }

    #[test]
    fn each_family_has_its_files() {
        assert_eq!(family("noto-sans").count(), 4);
        assert_eq!(family("noto-serif").count(), 4);
        assert_eq!(family("noto-sans-mono").count(), 2);
        assert_eq!(family("arimo").count(), 4);
        assert_eq!(family("comic-sans").count(), 0);
    }
}
