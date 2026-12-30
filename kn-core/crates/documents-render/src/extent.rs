//! What a laid-out page really shows, against the cell it belongs to (kn-dev spec p6/18 R3).
//!
//! Typst draws content that does not fit: a word wider than its cell, a line past an exact row. The
//! frames it answers do not say so, because a paragraph's or a line's own frame is capped at the
//! width it was given. So the check reads the **ink**: a text run by its glyphs' outlines, a shape,
//! an image or a rule by its bounds, each on the page.
//!
//! [`crate::compile`] leaves marks the layout carries through, and [`check`] reads them:
//!
//! - each cell has a background no reader sees, an alpha of zero with the cell's number as its colour.
//!   Typst draws a background at the cell's real size on every page the cell is on, so it is the one
//!   place that says where a cell ended up. [`strip`] takes these away again, or gives the cell its own
//!   background;
//! - each cell's content is a group labelled `c<number>`, on every page too;
//! - each block is between two `metadata` numbers, so an item is reported at its block's pointer.

use std::collections::{BTreeMap, HashMap};

use typst::foundations::Value;
use typst::introspection::{MetadataElem, Tag};
use typst::layout::{Abs, Frame, FrameItem, Point, Rect, Size, Transform};
use typst::utils::Numeric as _;
use typst::visualize::{Color, Geometry, Paint, Shape};
use typst_layout::{Page, PagedDocument};

/// How far an item may pass its cell's edge, in points: lengths are rounded.
const TOLERANCE: f64 = 0.1;

/// The most cells of a document: a mark's colour has three channels of a byte.
pub(crate) const MAX_CELLS: usize = 1 << 24;

/// A cell the compiler marked: one of a `grid`, or a column of `columns` in a grid.
#[derive(Clone, Debug)]
pub struct CellMark {
    /// The cell's JSON pointer.
    pub pointer: String,
    /// The cell's own background.
    pub fill: Option<[u8; 3]>,
    /// A column has no height of its own: its content is held to its sides only, and to the cell
    /// around it.
    pub column: bool,
}

/// The marks of a compiled document.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// By number.
    pub cells: Vec<CellMark>,
    /// The pointers of the blocks inside cells: number 1 is the first.
    pub blocks: Vec<String>,
}

/// What an item left, the worst last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// Its cell.
    Cell,
    /// The body, for a cell of the body; the header's or footer's margin, for one of those.
    Margin,
    /// Its page.
    Page,
}

/// The top and bottom margins, in points.
#[derive(Clone, Copy, Debug)]
pub struct Margins {
    /// Points.
    pub top: f64,
    /// Points.
    pub bottom: f64,
}

/// Every marked node whose ink leaves its cell, its margin or its page, by its pointer.
pub fn check(document: &PagedDocument, marks: &Marks, margins: Margins) -> BTreeMap<String, Reason> {
    let mut walk = Walk {
        marks,
        margins,
        page: Size::zero(),
        rects: HashMap::new(),
        open: HashMap::new(),
        found: BTreeMap::new(),
    };
    if marks.cells.is_empty() {
        return walk.found;
    }
    for page in document.pages() {
        walk.page = page.frame.size();
        walk.rects.clear();
        walk.frame(&page.frame, Transform::identity(), &[]);
    }
    walk.found
}

struct Walk<'a> {
    marks: &'a Marks,
    margins: Margins,
    page: Size,
    /// This page's cells.
    rects: HashMap<usize, Rect>,
    /// The blocks open in each cell. A cell that goes on over a page goes on with its blocks.
    open: HashMap<Option<usize>, Vec<usize>>,
    found: BTreeMap<String, Reason>,
}

impl Walk<'_> {
    /// `cells` are the cells around the frame, the innermost last.
    fn frame(&mut self, frame: &Frame, ts: Transform, cells: &[usize]) {
        for (at, item) in frame.items() {
            let here = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                FrameItem::Group(group) => {
                    let inner = here.pre_concat(group.transform);
                    match group.label.and_then(|label| cell_of(&label.resolve())) {
                        Some(cell) if cell < self.marks.cells.len() => {
                            let mut cells = cells.to_vec();
                            cells.push(cell);
                            self.frame(&group.frame, inner, &cells);
                        }
                        _ => self.frame(&group.frame, inner, cells),
                    }
                }
                FrameItem::Tag(Tag::Start(content, _)) => {
                    if let Some(metadata) = content.to_packed::<MetadataElem>()
                        && let Value::Int(mark) = metadata.value
                    {
                        self.mark(cells.last().copied(), mark);
                    }
                }
                FrameItem::Shape(shape, _) => match marked(shape) {
                    Some(cell) if cell < self.marks.cells.len() => {
                        let rect = placed(shape.geometry.bbox(None), here);
                        self.rects.insert(cell, rect);
                        self.cell(cell, rect, cells);
                    }
                    _ => self.item(placed(ink_of(shape), here), cells),
                },
                FrameItem::Text(text) => {
                    let ink = text.bbox();
                    let ink = Rect::new(ink.min.min(ink.max), ink.max.max(ink.min));
                    // A run of spaces has no ink, so no bounds.
                    if ink.min.x.is_finite() && ink.max.x.is_finite() {
                        self.item(placed(ink, here), cells);
                    }
                }
                FrameItem::Image(_, size, _) => {
                    self.item(placed(Rect::from_pos_size(Point::zero(), *size), here), cells);
                }
                FrameItem::Link(..) | FrameItem::Tag(_) => {}
            }
        }
    }

    fn mark(&mut self, cell: Option<usize>, mark: i64) {
        let open = self.open.entry(cell).or_default();
        let block = usize::try_from(mark.unsigned_abs()).unwrap_or(usize::MAX);
        if mark > 0 {
            open.push(block);
        } else if let Some(at) = open.iter().rposition(|&b| b == block) {
            open.remove(at);
        }
    }

    /// A cell on this page: inside the cells around it, and in its part of the page.
    fn cell(&mut self, cell: usize, rect: Rect, around: &[usize]) {
        let mark = &self.marks.cells[cell];
        if mark.column {
            return;
        }
        let pointer = mark.pointer.clone();
        if self.leaves(rect, around) {
            self.report(pointer.clone(), Reason::Cell);
        }
        let height = self.page.y.to_pt();
        let (top, bottom) = if pointer.starts_with("/header/") {
            (0.0, self.margins.top)
        } else if pointer.starts_with("/footer/") {
            (height - self.margins.bottom, height)
        } else {
            (self.margins.top, height - self.margins.bottom)
        };
        if rect.min.y.to_pt() < top - TOLERANCE || rect.max.y.to_pt() > bottom + TOLERANCE {
            self.report(pointer.clone(), Reason::Margin);
        }
        if self.off_page(rect) {
            self.report(pointer, Reason::Page);
        }
    }

    /// Ink in a cell.
    fn item(&mut self, ink: Rect, cells: &[usize]) {
        let Some(&cell) = cells.last() else { return };
        let reason = match (self.off_page(ink), self.leaves(ink, cells)) {
            (true, _) => Reason::Page,
            (false, true) => Reason::Cell,
            (false, false) => return,
        };
        let pointer = self
            .open
            .get(&Some(cell))
            .and_then(|open| open.last())
            .and_then(|&block| self.marks.blocks.get(block.wrapping_sub(1)))
            .unwrap_or(&self.marks.cells[cell].pointer)
            .clone();
        self.report(pointer, reason);
    }

    /// Whether `rect` leaves the innermost cell of `cells`, or the sides of a column before it.
    fn leaves(&self, rect: Rect, cells: &[usize]) -> bool {
        for &cell in cells.iter().rev() {
            // A cell without a background on this page has no content on it.
            let Some(outer) = self.rects.get(&cell) else {
                continue;
            };
            let past = |by: Abs| by.to_pt() > TOLERANCE;
            if past(outer.min.x - rect.min.x) || past(rect.max.x - outer.max.x) {
                return true;
            }
            if !self.marks.cells[cell].column {
                return past(outer.min.y - rect.min.y) || past(rect.max.y - outer.max.y);
            }
        }
        false
    }

    fn off_page(&self, rect: Rect) -> bool {
        rect.min.x.to_pt() < -TOLERANCE
            || rect.min.y.to_pt() < -TOLERANCE
            || (rect.max.x - self.page.x).to_pt() > TOLERANCE
            || (rect.max.y - self.page.y).to_pt() > TOLERANCE
    }

    fn report(&mut self, pointer: String, reason: Reason) {
        let worst = self.found.entry(pointer).or_insert(reason);
        *worst = (*worst).max(reason);
    }
}

/// The cell a group's label names.
fn cell_of(label: &str) -> Option<usize> {
    label.strip_prefix('c')?.parse().ok()
}

/// The bounds of a shape's ink. A rule is measured along its middle and without its caps: Typst
/// draws a table's and a grid's lines half their width past the edge they lie on.
fn ink_of(shape: &Shape) -> Rect {
    match (&shape.geometry, &shape.stroke) {
        (Geometry::Line(end), Some(stroke)) => {
            let half = stroke.thickness / 2.0;
            let shrink = |length: Abs| {
                let by = half.min(length.abs() / 2.0);
                if length < Abs::zero() {
                    (length + by, -by)
                } else {
                    (by, length - by)
                }
            };
            let ((x0, x1), (y0, y1)) = (shrink(end.x), shrink(end.y));
            Rect::new(Point::new(x0, y0), Point::new(x1, y1))
        }
        _ => shape.bbox(true),
    }
}

/// `rect` on the page.
fn placed(rect: Rect, ts: Transform) -> Rect {
    let corners = [
        rect.min,
        Point::new(rect.max.x, rect.min.y),
        Point::new(rect.min.x, rect.max.y),
        rect.max,
    ]
    .map(|corner| corner.transform(ts));
    let mut out = Rect::new(corners[0], corners[0]);
    for corner in corners {
        out.min = out.min.min(corner);
        out.max = out.max.max(corner);
    }
    out
}

/// The number of the cell whose background `shape` marks.
fn marked(shape: &Shape) -> Option<usize> {
    let Some(Paint::Solid(color)) = &shape.fill else {
        return None;
    };
    let [red, green, blue, 0] = color.to_vec4_u8() else {
        return None;
    };
    Some(usize::from(red) << 16 | usize::from(green) << 8 | usize::from(blue))
}

/// The mark of cell `number`, as Typst source.
pub(crate) fn mark_of(number: usize) -> String {
    let [_, red, green, blue] = u32::try_from(number).unwrap_or(u32::MAX).to_be_bytes();
    format!("rgb({red}, {green}, {blue}, 0)")
}

/// `document` with the marks replaced by the cells' own backgrounds, or taken away.
pub fn strip(document: PagedDocument, marks: &Marks) -> PagedDocument {
    if marks.cells.is_empty() {
        return document;
    }
    let info = typst::model::Document::info(&document).clone();
    let pages = document
        .pages()
        .iter()
        .map(|page| {
            let mut page: Page = page.clone();
            strip_frame(&mut page.frame, marks);
            page
        })
        .collect();
    PagedDocument::new(pages, info)
}

fn strip_frame(frame: &mut Frame, marks: &Marks) {
    frame.retain(|item| match item {
        FrameItem::Group(group) => {
            strip_frame(&mut group.frame, marks);
            true
        }
        FrameItem::Shape(shape, _) => match marked(shape).and_then(|cell| marks.cells.get(cell)) {
            None => true,
            Some(CellMark { fill: None, .. }) => false,
            Some(CellMark {
                fill: Some([red, green, blue]),
                ..
            }) => {
                shape.fill = Some(Paint::Solid(Color::from_u8(*red, *green, *blue, 255)));
                true
            }
        },
        _ => true,
    });
}
