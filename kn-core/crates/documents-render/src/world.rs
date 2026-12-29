//! The Typst `World` of one render (spec p6/12 C18): no file system, no network, no package and
//! no clock. It serves the one generated main file, the request's assets at `/assets/<key>`
//! (PNG or JPEG bytes only), the request's fonts, and `today` from the request's `now`. Anything
//! else, a package import included, is an error, never a download.

use std::collections::BTreeMap;

use typst::diag::{FileError, FileResult, PackageError};
use typst::foundations::{Bytes, Datetime, Dict, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

/// The main file's path.
const MAIN: &str = "main.typ";

/// The asset key of a form's source PDF.
pub const SOURCE_PDF: &str = "source.pdf";

/// An image kind the renderer serves, by the bytes' signature (as kn-core sniffs an asset, C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    /// `\x89PNG\r\n\x1a\n`.
    Png,
    /// `\xff\xd8\xff`.
    Jpeg,
}

/// The kind of `bytes`, if it is a PNG or a JPEG.
pub fn sniff(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageKind::Png)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(ImageKind::Jpeg)
    } else {
        None
    }
}

/// One render's world.
pub struct RenderWorld {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: Source,
    assets: BTreeMap<String, Bytes>,
    today: Datetime,
}

impl RenderWorld {
    /// A world of `source`, its `inputs`, the request's `fonts` and `assets` (only PNG and JPEG
    /// bytes are kept), and the local date of `now`.
    pub fn new(
        source: String,
        inputs: Dict,
        fonts: Vec<Font>,
        assets: BTreeMap<String, Vec<u8>>,
        today: Datetime,
    ) -> Self {
        let book = FontBook::from_fonts(&fonts);
        let assets = assets
            .into_iter()
            .filter(|(_, bytes)| sniff(bytes).is_some())
            .map(|(key, bytes)| (key, Bytes::new(bytes)))
            .collect();
        Self {
            library: LazyHash::new(Library::builder().with_inputs(inputs).build()),
            book: LazyHash::new(book),
            fonts,
            main: Source::new(main_id(), source),
            assets,
            today,
        }
    }

    /// The same world with a form's source PDF at `/assets/`[`SOURCE_PDF`] (spec p6/17 R27). Only
    /// a form render has one: a template's assets are images, whatever their keys.
    pub fn with_source_pdf(mut self, pdf: Bytes) -> Self {
        self.assets.insert(SOURCE_PDF.to_owned(), pdf);
        self
    }

    /// The main file.
    pub fn main_source(&self) -> &Source {
        &self.main
    }
}

/// The main file's id.
pub fn main_id() -> FileId {
    // A fixed, valid path: it cannot fail.
    #[allow(clippy::expect_used, reason = "a constant path")]
    let path = VirtualPath::new(MAIN).expect("main.typ is a valid path");
    FileId::new(RootedPath::new(VirtualRoot::Project, path))
}

impl World for RenderWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if *id.get().root() != VirtualRoot::Project {
            return Err(FileError::Package(PackageError::Other(None)));
        }
        if id == self.main.id() {
            Ok(self.main.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let path = id.get();
        if *path.root() != VirtualRoot::Project {
            return Err(FileError::Package(PackageError::Other(None)));
        }
        path.vpath()
            .get_without_slash()
            .strip_prefix("assets/")
            .and_then(|key| self.assets.get(key))
            .cloned()
            .ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        Some(self.today)
    }
}

#[cfg(test)]
mod tests {
    use typst::syntax::package::{PackageSpec, PackageVersion};

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn world(source: &str) -> RenderWorld {
        let mut assets = BTreeMap::new();
        assets.insert("logo".to_owned(), PNG.to_vec());
        assets.insert(
            "page".to_owned(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        );
        RenderWorld::new(
            source.to_owned(),
            Dict::new(),
            Vec::new(),
            assets,
            Datetime::from_ymd(2026, 11, 24).unwrap_or_else(|| unreachable!()),
        )
    }

    fn file(path: &str) -> FileId {
        FileId::new(RootedPath::new(VirtualRoot::Project, VirtualPath::new(path).unwrap()))
    }

    #[test]
    fn no_file_outside_assets() {
        let w = world("");
        assert!(w.file(file("assets/logo")).is_ok());
        for path in [
            "main.typ",
            "assets/page",
            "assets/missing",
            "etc/passwd",
            "assets",
            "assets/../main.typ",
            "logo",
        ] {
            if let Ok(vpath) = VirtualPath::new(path) {
                let id = FileId::new(RootedPath::new(VirtualRoot::Project, vpath));
                assert!(w.file(id).is_err(), "{path} was served");
            }
        }
        assert!(w.source(file("other.typ")).is_err());
        assert!(w.source(main_id()).is_ok());
    }

    #[test]
    fn a_package_import_is_an_error() {
        let w = world("");
        let spec = PackageSpec {
            namespace: "preview".into(),
            name: "cetz".into(),
            version: PackageVersion {
                major: 0,
                minor: 3,
                patch: 0,
            },
        };
        let id = FileId::new(RootedPath::new(
            VirtualRoot::Package(spec),
            VirtualPath::new("lib.typ").unwrap(),
        ));
        assert!(matches!(w.source(id), Err(FileError::Package(_))));
        assert!(matches!(w.file(id), Err(FileError::Package(_))));

        // And a compile that imports one fails, with nothing fetched.
        let w = world("#import \"@preview/cetz:0.3.0\": *\nHello");
        let result = typst::compile::<typst_layout::PagedDocument>(&w).output;
        assert!(result.is_err());
    }

    #[test]
    fn today_is_the_request_now() {
        let w = world("");
        assert_eq!(w.today(None), Datetime::from_ymd(2026, 11, 24));
    }

    #[test]
    fn only_png_and_jpeg_are_images() {
        assert_eq!(sniff(PNG), Some(ImageKind::Png));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0"), Some(ImageKind::Jpeg));
        assert_eq!(sniff(b"<svg"), None);
        assert_eq!(sniff(b"\0asm\x01\0\0\0"), None, "a wasm plugin is never a file");
    }
}
