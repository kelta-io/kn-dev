//! The pages and form fields of a PDF (kn-dev spec p6/17 R27, R37): what the template editor offers
//! as places. It draws nothing.

use std::collections::{HashMap, HashSet};

use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, MaybeRef, Name, Number, ObjRef, Object, Rect, Stream, String as PdfString};
use serde::Deserialize;
use typst::foundations::Bytes;

use super::{page_sizes, read_source};
use crate::RenderError;

/// The most fields an inspection lists.
pub const MAX_FIELDS: usize = 2000;

/// How deep the field tree is followed.
const MAX_DEPTH: usize = 32;

// Field flags (ISO 32000-2, tables 227, 229 and 231): bit n is `1 << (n - 1)`.
const READ_ONLY: i64 = 1;
const REQUIRED: i64 = 1 << 1;
const MULTILINE: i64 = 1 << 12;
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;
const COMB: i64 = 1 << 24;

/// The WIT's `inspection`.
#[derive(Clone, Debug, PartialEq)]
pub struct Inspection {
    /// Every page's width and height in points, as it is displayed.
    pub pages: Vec<(f64, f64)>,
    /// At most [`MAX_FIELDS`], in the PDF's order.
    pub fields: Vec<PdfField>,
}

/// The WIT's `pdf-field-kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// Text.
    Text,
    /// A checkbox.
    Checkbox,
    /// A radio group: one field, a widget per choice.
    Radio,
    /// A list or a combo box.
    Choice,
    /// A signature field.
    Signature,
    /// Anything else, a push button included.
    Other,
}

/// The border of a place, and the border a widget draws.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Border {
    /// None.
    #[default]
    None,
    /// A frame.
    Box,
    /// A frame with a cell per character.
    Comb,
}

/// The WIT's `pdf-field`.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfField {
    /// The names from the root to the field, joined by a full stop.
    pub name: String,
    /// The tooltip.
    pub label: Option<String>,
    /// What the field takes.
    pub kind: FieldKind,
    /// The most characters a text takes.
    pub max_length: Option<u32>,
    /// It must be filled.
    pub required: bool,
    /// It may not be changed.
    pub read_only: bool,
    /// A text of more than one line.
    pub multiline: bool,
    /// A choice's options, as they are displayed.
    pub options: Vec<String>,
    /// The field's boxes.
    pub widgets: Vec<Widget>,
}

/// The WIT's `widget`: a box, in points from its page's top left as it is displayed.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    /// 1-based; none when no page holds the box, whose numbers are then the PDF's own.
    pub page: Option<u32>,
    /// From the page's left.
    pub x: f64,
    /// From the page's top.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// A checkbox's or radio's value when it is on.
    pub on_value: Option<String>,
    /// The border the widget draws, lost with it (spec p6/17 §4).
    pub border: Border,
}

/// Lists a PDF's pages and form fields. A PDF that a form cannot use is a `source` error, as in
/// [`super::render_form`].
pub fn inspect(pdf: Vec<u8>) -> Result<Inspection, RenderError> {
    let pdf = read_source(&Bytes::new(pdf))?;
    let mut page_of = HashMap::new();
    for (index, page) in pdf.pages().iter().enumerate() {
        for annotation in page.raw().get::<Array<'_>>("Annots").iter().flat_map(Array::raw_iter) {
            if let MaybeRef::Ref(reference) = annotation {
                page_of.entry(reference).or_insert(index);
            }
        }
    }
    let mut walk = Walk {
        pdf: &pdf,
        page_of,
        seen: HashSet::new(),
        fields: Vec::new(),
    };
    let form = pdf
        .xref()
        .get::<Dict<'_>>(pdf.xref().root_id())
        .and_then(|catalog| catalog.get::<Dict<'_>>("AcroForm"));
    for (reference, field) in form
        .and_then(|form| form.get::<Array<'_>>("Fields"))
        .map(|fields| walk.dicts(&fields))
        .unwrap_or_default()
    {
        walk.field(reference, &field, &Inherited::default(), 0);
    }
    let fields = walk.fields;
    Ok(Inspection {
        pages: page_sizes(&pdf),
        fields,
    })
}

/// What a field takes from its parents.
#[derive(Clone, Default)]
struct Inherited {
    name: String,
    kind: Option<Vec<u8>>,
    flags: i64,
    max_length: Option<u32>,
    options: Vec<String>,
}

impl Inherited {
    /// The same with what `field` itself says.
    fn with(&self, field: &Dict<'_>) -> Self {
        let mut own = self.clone();
        if let Some(name) = field.get::<PdfString<'_>>("T") {
            if !own.name.is_empty() {
                own.name.push('.');
            }
            own.name.push_str(&text(name.as_bytes()));
        }
        if let Some(kind) = field.get::<Name<'_>>("FT") {
            own.kind = Some(kind.as_ref().to_vec());
        }
        if let Some(flags) = field.get::<Number>("Ff") {
            own.flags = flags.as_i64();
        }
        if let Some(length) = field.get::<Number>("MaxLen") {
            own.max_length = u32::try_from(length.as_i64()).ok();
        }
        if let Some(options) = field.get::<Array<'_>>("Opt") {
            own.options = options
                .iter::<Object<'_>>()
                .filter_map(|option| match option {
                    Object::String(shown) => Some(text(shown.as_bytes())),
                    // The value, then how it is displayed.
                    Object::Array(pair) => pair.iter::<PdfString<'_>>().last().map(|shown| text(shown.as_bytes())),
                    _ => None,
                })
                .collect();
        }
        own
    }

    fn kind(&self) -> FieldKind {
        match self.kind.as_deref() {
            Some(b"Tx") => FieldKind::Text,
            Some(b"Btn") if self.flags & PUSH_BUTTON != 0 => FieldKind::Other,
            Some(b"Btn") if self.flags & RADIO != 0 => FieldKind::Radio,
            Some(b"Btn") => FieldKind::Checkbox,
            Some(b"Ch") => FieldKind::Choice,
            Some(b"Sig") => FieldKind::Signature,
            _ => FieldKind::Other,
        }
    }
}

struct Walk<'a> {
    pdf: &'a Pdf,
    /// The page whose annotations name the object.
    page_of: HashMap<ObjRef, usize>,
    /// Every field and widget met, so that a loop ends and none is listed twice.
    seen: HashSet<ObjRef>,
    fields: Vec<PdfField>,
}

impl<'a> Walk<'a> {
    /// The dictionaries of an array, each with its reference when it is an object of its own.
    fn dicts(&self, array: &Array<'a>) -> Vec<(Option<ObjRef>, Dict<'a>)> {
        array
            .raw_iter()
            .filter_map(|item| match item {
                MaybeRef::Ref(reference) => Some((Some(reference), self.pdf.xref().get::<Dict<'a>>(reference.into())?)),
                MaybeRef::NotRef(Object::Dict(dict)) => Some((None, dict)),
                MaybeRef::NotRef(_) => None,
            })
            .collect()
    }

    /// Whether an object is met for the first time. A direct dictionary always is.
    fn first(&mut self, reference: Option<ObjRef>) -> bool {
        reference.is_none_or(|reference| self.seen.insert(reference))
    }

    fn field(&mut self, reference: Option<ObjRef>, field: &Dict<'a>, parents: &Inherited, depth: usize) {
        if depth > MAX_DEPTH || self.fields.len() >= MAX_FIELDS || !self.first(reference) {
            return;
        }
        let own = parents.with(field);
        let kids = field
            .get::<Array<'a>>("Kids")
            .map(|kids| self.dicts(&kids))
            .unwrap_or_default();
        // A kid with a name is a field; one without is a box of this field.
        let (children, boxes): (Vec<_>, Vec<_>) = kids.into_iter().partition(|(_, kid)| kid.contains_key("T"));
        if !children.is_empty() {
            for (reference, child) in children {
                self.field(reference, &child, &own, depth + 1);
            }
            return;
        }

        let kind = own.kind();
        let comb = kind == FieldKind::Text && own.flags & COMB != 0 && own.max_length.is_some_and(|n| n > 0);
        let toggles = matches!(kind, FieldKind::Checkbox | FieldKind::Radio);
        let mut label = tooltip(field);
        let mut widgets = Vec::new();
        if boxes.is_empty() {
            widgets.extend(self.widget(reference, field, comb, toggles));
        } else {
            if let (None, [(_, only)]) = (&label, boxes.as_slice()) {
                label = tooltip(only);
            }
            for (reference, kid) in boxes {
                if self.first(reference) {
                    widgets.extend(self.widget(reference, &kid, comb, toggles));
                }
            }
        }
        let text = kind == FieldKind::Text;
        self.fields.push(PdfField {
            name: own.name,
            label,
            kind,
            max_length: own.max_length.filter(|_| text),
            required: own.flags & REQUIRED != 0,
            read_only: own.flags & READ_ONLY != 0,
            multiline: text && own.flags & MULTILINE != 0,
            options: if kind == FieldKind::Choice {
                own.options
            } else {
                Vec::new()
            },
            widgets,
        });
    }

    fn widget(&self, reference: Option<ObjRef>, widget: &Dict<'a>, comb: bool, toggles: bool) -> Option<Widget> {
        let rect = widget.get::<Rect>("Rect")?;
        let pages = self.pdf.pages();
        let index = reference
            .and_then(|reference| self.page_of.get(&reference).copied())
            .or_else(|| {
                let page = widget.get_ref("P")?.into();
                pages
                    .iter()
                    .position(|candidate| candidate.raw().obj_id() == Some(page))
            });
        let (mut from, mut to) = ((rect.x0, rect.y0), (rect.x1, rect.y1));
        if let Some(page) = index.and_then(|index| pages.get(index)) {
            // From the PDF's corner and axes to the displayed page's top left.
            let [a, b, c, d, e, f] = page.initial_transform(true).as_coeffs();
            let displayed = |(x, y): (f64, f64)| (a * x + c * y + e, b * x + d * y + f);
            (from, to) = (displayed(from), displayed(to));
        }
        Some(Widget {
            page: index.and_then(|index| u32::try_from(index + 1).ok()),
            x: from.0.min(to.0),
            y: from.1.min(to.1),
            width: (from.0 - to.0).abs(),
            height: (from.1 - to.1).abs(),
            on_value: if toggles { on_value(widget) } else { None },
            border: match (draws_border(widget), comb) {
                (false, _) => Border::None,
                (true, false) => Border::Box,
                (true, true) => Border::Comb,
            },
        })
    }
}

fn tooltip(field: &Dict<'_>) -> Option<String> {
    let label = text(field.get::<PdfString<'_>>("TU")?.as_bytes());
    let label = label.trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// The name of the one appearance that is not `Off`: what the box is worth when it is on.
fn on_value(widget: &Dict<'_>) -> Option<String> {
    let appearances = widget.get::<Dict<'_>>("AP")?;
    ["N", "D"].into_iter().find_map(|state| {
        // A stream is the one appearance of a widget without states.
        if appearances.get::<Stream<'_>>(state).is_some() {
            return None;
        }
        let states = appearances.get::<Dict<'_>>(state)?;
        states
            .keys()
            .find(|name| name.as_ref() != b"Off")
            .map(|name| text(name.as_ref()))
    })
}

/// Whether the widget draws a border a reader sees: a color in `MK /BC` that is not white, and a
/// width other than 0 (`BS /W`, else the third number of `Border`, else 1).
fn draws_border(widget: &Dict<'_>) -> bool {
    let color: Vec<f64> = widget
        .get::<Dict<'_>>("MK")
        .and_then(|look| look.get::<Array<'_>>("BC"))
        .map(|color| color.iter::<Number>().map(|part| part.as_f64()).collect())
        .unwrap_or_default();
    let visible = match color.len() {
        1 | 3 => color.iter().any(|&part| part < 1.0),
        4 => color.iter().any(|&part| part > 0.0),
        _ => false,
    };
    let width = widget
        .get::<Dict<'_>>("BS")
        .and_then(|style| style.get::<Number>("W"))
        .or_else(|| widget.get::<Array<'_>>("Border")?.iter::<Number>().nth(2))
        .map_or(1.0, |width| width.as_f64());
    visible && width > 0.0
}

/// A PDF text string: UTF-16BE or UTF-8 with its mark, else PDFDocEncoding.
fn text(bytes: &[u8]) -> String {
    if let Some(utf16) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = utf16
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(utf8) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(utf8).into_owned()
    } else {
        bytes.iter().map(|&byte| pdf_doc_char(byte)).collect()
    }
}

/// PDFDocEncoding (ISO 32000-2, annex D.3): Latin-1 but for two runs.
fn pdf_doc_char(byte: u8) -> char {
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 33] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™', 'ﬁ', 'ﬂ', 'Ł',
        'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}', '€',
    ];
    match byte {
        0x18..=0x1F => LOW[usize::from(byte - 0x18)],
        0x80..=0xA0 => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}
