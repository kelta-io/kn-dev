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
//!
//! In a form's layout (kn-dev spec p6/18 R14, R16) every block is marked, in a cell or not, and so is
//! each answer box, whose background says where a form puts the answer.

use std::collections::{BTreeMap, HashMap};

use typst::foundations::Value;
use typst::introspection::{MetadataElem, Tag};
use typst::layout::{Abs, Frame, FrameItem, Point, Rect, Size, Transform};
use typst::utils::Numeric as _;
use typst::visualize::{Color, Geometry, Paint, Shape};
use typst_layout::{Page, PagedDocument};

/// How far an item may pass its cell's edge, in points: lengths are rounded.
const TOLERANCE: f64 = 0.1;

/// The most areas of a document: a mark's colour has three channels of a byte.
pub(crate) const MAX_MARKS: usize = 1 << 24;

/// An area the compiler marked.
#[derive(Clone, Debug)]
pub struct Mark {
    /// The node's JSON pointer.
    pub pointer: String,
    /// What it is.
    pub role: Role,
}

/// What an area is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A cell of a `grid`.
    Cell {
        /// Its own background.
        fill: Option<[u8; 3]>,
    },
    /// A column of `columns`. It has no height of its own: its content is held to its sides only, and
    /// to the cell around it.
    Column,
    /// The room of an answer box.
    Answer,
}

/// The marks of a compiled document.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// By number.
    pub areas: Vec<Mark>,
    /// The pointers of the marked blocks: number 1 is the first.
    pub blocks: Vec<String>,
    /// Whether what stands in no cell is checked too: a form's layout.
    pub every: bool,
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

/// Where an answer box stands, in points from its page's top left.
#[derive(Clone, Debug, PartialEq)]
pub struct AnswerBox {
    /// The node's JSON pointer.
    pub pointer: String,
    /// 1-based.
    pub page: u32,
    /// From the left edge.
    pub x: f64,
    /// From the top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// What [`check`] reads on the pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Every marked node whose ink leaves its cell, its margin or its page, by its pointer.
    pub overflows: BTreeMap<String, Reason>,
    /// The answer boxes, in the layout's order.
    pub boxes: Vec<AnswerBox>,
}

/// Reads the laid-out pages against `marks`.
pub fn check(document: &PagedDocument, marks: &Marks, margins: Margins) -> Found {
    if marks.areas.is_empty() && !marks.every {
        return Found::default();
    }
    let mut walk = Walk {
        marks,
        margins,
        number: 0,
        page: Size::zero(),
        rects: HashMap::new(),
        open: HashMap::new(),
        boxes: BTreeMap::new(),
        found: BTreeMap::new(),
    };
    for page in document.pages() {
        walk.number += 1;
        walk.page = page.frame.size();
        walk.rects.clear();
        walk.frame(&page.frame, Transform::identity(), &[]);
    }
    Found {
        overflows: walk.found,
        boxes: walk.boxes.into_values().flatten().collect(),
    }
}

/// What an item covers.
#[derive(Clone, Copy)]
struct Extent {
    /// What is seen.
    ink: Rect,
    /// Where it was set: for text, its baseline, without the strokes that hang past a letter's own
    /// width. Text at the edge of a column or of the body is in its place though a `J` reaches left of
    /// it, or a `g` below the last line.
    set: Rect,
}

impl Extent {
    fn of(ink: Rect) -> Self {
        Self { ink, set: ink }
    }
}

struct Walk<'a> {
    marks: &'a Marks,
    margins: Margins,
    /// 1-based.
    number: u32,
    page: Size,
    /// This page's cells and columns.
    rects: HashMap<usize, Rect>,
    /// The blocks open in each cell. A cell that goes on over a page goes on with its blocks.
    open: HashMap<Option<usize>, Vec<usize>>,
    /// By mark.
    boxes: BTreeMap<usize, Vec<AnswerBox>>,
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
                        Some(cell) if cell < self.marks.areas.len() => {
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
                    Some(area) if area < self.marks.areas.len() => {
                        let rect = placed(shape.geometry.bbox(None), here);
                        if self.marks.areas[area].role == Role::Answer {
                            self.answer(area, rect, cells);
                        } else {
                            self.rects.insert(area, rect);
                            self.cell(area, rect, cells);
                        }
                    }
                    _ => self.item(Extent::of(placed(ink_of(shape), here)), cells),
                },
                FrameItem::Text(text) => {
                    let ink = text.bbox();
                    let ink = Rect::new(ink.min.min(ink.max), ink.max.max(ink.min));
                    // A run of spaces has no ink, so no bounds.
                    if ink.min.x.is_finite() && ink.max.x.is_finite() {
                        let width = text.width();
                        let set = Rect::new(
                            Point::with_x(ink.min.x.clamp(Abs::zero(), width)),
                            Point::with_x(ink.max.x.clamp(Abs::zero(), width)),
                        );
                        let extent = Extent {
                            ink: placed(ink, here),
                            set: placed(set, here),
                        };
                        self.item(extent, cells);
                    }
                }
                FrameItem::Image(_, size, _) => {
                    let rect = Rect::from_pos_size(Point::zero(), *size);
                    self.item(Extent::of(placed(rect, here)), cells);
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

    /// The top and bottom of the part of the page `pointer` belongs to.
    fn part(&self, pointer: &str) -> (f64, f64) {
        let height = self.page.y.to_pt();
        if pointer.starts_with("/header/") {
            (0.0, self.margins.top)
        } else if pointer.starts_with("/footer/") {
            (height - self.margins.bottom, height)
        } else {
            (self.margins.top, height - self.margins.bottom)
        }
    }

    /// Whether `rect` passes the top or the bottom of its part of the page.
    fn out_of_part(&self, rect: Rect, pointer: &str) -> bool {
        let (top, bottom) = self.part(pointer);
        rect.min.y.to_pt() < top - TOLERANCE || rect.max.y.to_pt() > bottom + TOLERANCE
    }

    /// A cell on this page: inside the cells around it, and in its part of the page.
    fn cell(&mut self, cell: usize, rect: Rect, around: &[usize]) {
        let mark = &self.marks.areas[cell];
        if mark.role == Role::Column {
            return;
        }
        let pointer = mark.pointer.clone();
        if self.leaves(Extent::of(rect), around) {
            self.report(pointer.clone(), Reason::Cell);
        }
        if self.out_of_part(rect, &pointer) {
            self.report(pointer.clone(), Reason::Margin);
        }
        if self.off_page(rect) {
            self.report(pointer, Reason::Page);
        }
    }

    /// An answer box: where it stands, and held to its place as what is drawn is.
    fn answer(&mut self, area: usize, rect: Rect, cells: &[usize]) {
        let pointer = self.marks.areas[area].pointer.clone();
        self.boxes.entry(area).or_default().push(AnswerBox {
            pointer: pointer.clone(),
            page: self.number,
            x: rect.min.x.to_pt(),
            y: rect.min.y.to_pt(),
            width: rect.size().x.to_pt(),
            height: rect.size().y.to_pt(),
        });
        self.placed(Extent::of(rect), cells, pointer);
    }

    /// What an item covers, in a cell or, in a layout, anywhere.
    fn item(&mut self, extent: Extent, cells: &[usize]) {
        let cell = cells.last().copied();
        if cell.is_none() && !self.marks.every {
            return;
        }
        let block = self
            .open
            .get(&cell)
            .and_then(|open| open.last())
            .and_then(|&block| self.marks.blocks.get(block.wrapping_sub(1)));
        let Some(pointer) = block.or_else(|| cell.map(|cell| &self.marks.areas[cell].pointer)) else {
            return;
        };
        self.placed(extent, cells, pointer.clone());
    }

    fn placed(&mut self, extent: Extent, cells: &[usize], pointer: String) {
        // Typst breaks a page at a grid's rows, so a cell is held to the body by its own area.
        let held = cells
            .iter()
            .any(|&cell| matches!(self.marks.areas[cell].role, Role::Cell { .. }));
        let reason = if self.off_page(extent.ink) {
            Reason::Page
        } else if self.leaves(extent, cells) {
            Reason::Cell
        } else if !held && self.out_of_part(extent.set, &pointer) {
            Reason::Margin
        } else {
            return;
        };
        self.report(pointer, reason);
    }

    /// Whether `extent` leaves the innermost cell of `cells`, or the sides of a column before it.
    fn leaves(&self, extent: Extent, cells: &[usize]) -> bool {
        for &cell in cells.iter().rev() {
            // A cell without a background on this page has no content on it.
            let Some(outer) = self.rects.get(&cell) else {
                continue;
            };
            let column = self.marks.areas[cell].role == Role::Column;
            let rect = if column { extent.set } else { extent.ink };
            let past = |by: Abs| by.to_pt() > TOLERANCE;
            if past(outer.min.x - rect.min.x) || past(rect.max.x - outer.max.x) {
                return true;
            }
            if !column {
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

/// The number of the area whose background `shape` marks.
fn marked(shape: &Shape) -> Option<usize> {
    let Some(Paint::Solid(color)) = &shape.fill else {
        return None;
    };
    let [red, green, blue, 0] = color.to_vec4_u8() else {
        return None;
    };
    Some(usize::from(red) << 16 | usize::from(green) << 8 | usize::from(blue))
}

/// The mark of area `number`, as Typst source.
pub(crate) fn mark_of(number: usize) -> String {
    let [_, red, green, blue] = u32::try_from(number).unwrap_or(u32::MAX).to_be_bytes();
    format!("rgb({red}, {green}, {blue}, 0)")
}

/// `document` with the marks replaced by the cells' own backgrounds, or taken away.
pub fn strip(document: PagedDocument, marks: &Marks) -> PagedDocument {
    if marks.areas.is_empty() {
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
        FrameItem::Shape(shape, _) => match marked(shape).and_then(|area| marks.areas.get(area)) {
            None => true,
            Some(Mark {
                role: Role::Cell {
                    fill: Some([red, green, blue]),
                },
                ..
            }) => {
                shape.fill = Some(Paint::Solid(Color::from_u8(*red, *green, *blue, 255)));
                true
            }
            Some(_) => false,
        },
        _ => true,
    });
}
