//! The check of a finished form PDF (kn-dev spec p6/17 R20). Only page content is drawn, but a page's
//! resources are copied with everything they reach, so a hostile source can carry a script into the
//! file. The guest therefore reads its own PDF and refuses one that holds anything active.
//!
//! It matches what an object **is** (`Type`, `Subtype`, `S`), never a resource's name, which a source
//! chooses freely. Whatever cannot be read, or nests past [`MAX_DEPTH`], is refused.

use hayro_syntax::Pdf;
use hayro_syntax::object::{Dict, MaybeRef, Name, Object, Stream};

/// How deep a direct object may nest.
const MAX_DEPTH: usize = 40;

/// `Type`s of an annotation, an action, a file and optional content.
const TYPES: &[&[u8]] = &[
    b"Annot",
    b"Action",
    b"Filespec",
    b"F",
    b"EmbeddedFile",
    b"OCG",
    b"OCMD",
    b"Sig",
];

/// `Subtype`s of a PostScript XObject and of annotations that do something. Any other annotation has
/// a `Rect`, which [`dict_is_active`] looks for.
const SUBTYPES: &[&[u8]] = &[
    b"PS",
    b"Widget",
    b"Link",
    b"FileAttachment",
    b"Movie",
    b"Sound",
    b"Screen",
    b"RichMedia",
    b"3D",
    b"Popup",
];

/// `S` of every action type (ISO 32000-2, table 201).
const ACTIONS: &[&[u8]] = &[
    b"JavaScript",
    b"URI",
    b"Launch",
    b"SubmitForm",
    b"ResetForm",
    b"ImportData",
    b"GoTo",
    b"GoToR",
    b"GoToE",
    b"GoToDp",
    b"Thread",
    b"Named",
    b"Hide",
    b"Sound",
    b"Movie",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
    b"RichMediaExecute",
    b"ECMAScript",
];

/// Whether a finished PDF holds an action, an annotation, a form, an embedded or external file,
/// optional content or a PostScript object, or cannot be read back whole.
pub(super) fn is_active(pdf: &[u8]) -> bool {
    let Ok(pdf) = Pdf::new(pdf.to_vec()) else {
        return true;
    };
    // The reader skips an object it cannot read, and may then list the objects anew.
    let listed = pdf.len();
    let mut read = 0usize;
    for object in pdf.objects() {
        read += 1;
        if object_is_active(&object, 0) {
            return true;
        }
    }
    read != listed || catalog_is_active(&pdf) || pages_are_active(&pdf)
}

fn catalog_is_active(pdf: &Pdf) -> bool {
    let Some(catalog) = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id()) else {
        return true;
    };
    let has = |dict: &Dict<'_>, keys: &[&str]| keys.iter().any(|key| dict.contains_key(key));
    has(&catalog, &["OpenAction", "AA", "AcroForm", "OCProperties"])
        || catalog
            .get::<Dict<'_>>("Names")
            .is_some_and(|names| has(&names, &["JavaScript", "EmbeddedFiles"]))
}

fn pages_are_active(pdf: &Pdf) -> bool {
    pdf.pages()
        .iter()
        .any(|page| page.raw().contains_key("AA") || page.raw().contains_key("Annots"))
}

/// Looks at `object` and every direct object in it. What it refers to is an object of the file, which
/// [`is_active`] looks at itself.
fn object_is_active(object: &Object<'_>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    let direct = |value: MaybeRef<Object<'_>>| match value {
        MaybeRef::Ref(_) => false,
        MaybeRef::NotRef(value) => object_is_active(&value, depth + 1),
    };
    let dict = match object {
        Object::Array(array) => return array.raw_iter().any(direct),
        Object::Dict(dict) => dict,
        Object::Stream(stream) => {
            let dict = Stream::dict(stream);
            // A stream whose data is another file's, and a page drawn from another file.
            if dict.contains_key("F") || dict.contains_key("Ref") {
                return true;
            }
            dict
        }
        _ => return false,
    };
    dict_is_active(dict) || dict.entries().any(|(_, value)| direct(value))
}

fn dict_is_active(dict: &Dict<'_>) -> bool {
    // `get` follows a reference, so a name kept in an object of its own is seen too.
    let is = |key: &str, names: &[&[u8]]| {
        dict.get::<Name<'_>>(key)
            .is_some_and(|name| names.contains(&name.as_ref()))
    };
    is("Type", TYPES)
        || is("Subtype", SUBTYPES)
        || is("Subtype2", &[b"PS"])
        || is("S", ACTIONS)
        || (dict.contains_key("Subtype") && dict.contains_key("Rect"))
}

#[cfg(test)]
mod tests {
    use super::is_active;
    use crate::tests::pdf::{Source, file, stream};

    /// What the export drops today, or never writes, is refused all the same.
    #[test]
    fn a_file_with_anything_active_is_refused() {
        assert!(!is_active(&Source::default().bytes()));
        let catalog = |entry: &str| Source {
            catalog: entry.to_owned(),
            ..Source::default()
        };
        let page = |entry: &str| Source {
            page: entry.to_owned(),
            ..Source::default()
        };
        let object = |object: Vec<u8>| Source {
            extra: vec![object],
            ..Source::default()
        };
        for (what, source) in [
            ("an open action", catalog("/OpenAction[3 0 R/Fit]")),
            ("a catalog's actions", catalog("/AA<<>>")),
            ("a form", catalog("/AcroForm<<>>")),
            ("layers", catalog("/OCProperties<<>>")),
            ("scripts by name", catalog("/Names<</JavaScript<<>>>>")),
            ("files by name", catalog("/Names<</EmbeddedFiles<<>>>>")),
            ("a page's actions", page("/AA<<>>")),
            ("annotations", page("/Annots[]")),
            ("a stream in another file", object(stream("/F(x)", b""))),
            (
                "a page of another file",
                object(stream("/Subtype/Form/Ref<</Page 0>>", b"")),
            ),
            (
                "PostScript, the older way",
                object(stream("/Subtype/Form/Subtype2/PS", b"")),
            ),
        ] {
            assert!(is_active(&source.bytes()), "{what}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_whole_is_refused() {
        assert!(is_active(b""));
        assert!(is_active(b"%PDF-1.7"));
        let mut damaged = Source {
            extra: vec![b"<</Kind/Lost>>".to_vec()],
            ..Source::default()
        }
        .bytes();
        assert!(!is_active(&damaged));
        // The last object is no object any more; the rest still opens.
        if let Some(at) = damaged.windows(6).position(|window| window == b"<</Kin") {
            damaged[at..at + 14].fill(b')');
        }
        assert!(is_active(&damaged));
        assert!(is_active(&file("1.7", &[b"<</Type/Catalog>>".to_vec()], "")));
    }
}
