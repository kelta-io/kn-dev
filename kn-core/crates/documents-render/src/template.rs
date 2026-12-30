//! The template item, as kn-protocol's `schemas/documents/document-template.v1.schema.json`
//! defines it (spec p6/12 C4). kn-core has validated the item against that schema and its save
//! validator before the render, so these types read it and nothing more: every object is closed,
//! as the schema is. The attributes the renderer does not use (`key`, `collection`,
//! `permission`, …) are read and ignored.

use serde::Deserialize;

/// One `document-templates` item.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Template {
    /// The natural key; not used by the renderer.
    #[serde(default)]
    pub key: Option<String>,
    /// The template's label; not used by the renderer (kn-core puts it in `fileName`).
    #[serde(default)]
    pub label: Option<String>,
    /// Not used by the renderer.
    #[serde(default)]
    pub description: Option<String>,
    /// Not used by the renderer.
    #[serde(default)]
    pub collection: Option<String>,
    /// Not used by the renderer.
    #[serde(default)]
    pub active: Option<bool>,
    /// Not used by the renderer.
    #[serde(default)]
    pub permission: Option<String>,
    /// The document's name: the renderer answers its text (C22).
    #[serde(default)]
    pub file_name: Option<Vec<Inline>>,
    /// Resolved by kn-core (C14).
    #[serde(default)]
    pub locale: Option<serde_json::Value>,
    /// Resolved by kn-core (C14).
    #[serde(default)]
    pub time_zone: Option<serde_json::Value>,
    /// Resolved by kn-core: every colour token is a `#rrggbb` by the render.
    #[serde(default)]
    pub theme: Option<String>,
    /// The page setup.
    #[serde(default)]
    pub page: Page,
    /// The text style.
    #[serde(default)]
    pub style: Style,
    /// Repeated on every page.
    #[serde(default)]
    pub header: Vec<Block>,
    /// Repeated on every page.
    #[serde(default)]
    pub footer: Vec<Block>,
    /// Turns the header or the footer off on page 1.
    #[serde(default)]
    pub first_page: FirstPage,
    /// The content.
    pub body: Vec<Block>,
}

/// `page`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// Default A4.
    #[serde(default)]
    pub size: Option<PageSize>,
    /// Default portrait.
    #[serde(default)]
    pub orientation: Option<Orientation>,
    /// Millimetres; default 20 on every side.
    #[serde(default)]
    pub margin: Option<Margin>,
}

/// A named paper size or a custom one in millimetres.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum PageSize {
    /// `A3`, `A4`, `A5`, `LETTER`, `LEGAL`.
    Named(Paper),
    /// Millimetres, 50 to 1000.
    Custom {
        /// Millimetres.
        width: f64,
        /// Millimetres.
        height: f64,
    },
}

/// The named paper sizes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Paper {
    /// 297 × 420 mm.
    A3,
    /// 210 × 297 mm.
    A4,
    /// 148 × 210 mm.
    A5,
    /// 8.5 × 11 in.
    #[serde(rename = "LETTER")]
    Letter,
    /// 8.5 × 14 in.
    #[serde(rename = "LEGAL")]
    Legal,
}

/// The page's orientation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    /// Taller than wide.
    Portrait,
    /// Wider than tall.
    Landscape,
}

/// The page's margins, millimetres.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Margin {
    /// Millimetres.
    pub top: f64,
    /// Millimetres.
    pub right: f64,
    /// Millimetres.
    pub bottom: f64,
    /// Millimetres.
    pub left: f64,
}

/// `style`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Style {
    /// Default Noto Sans.
    #[serde(default)]
    pub font: Option<FontFamily>,
    /// Points; default 10.
    #[serde(default)]
    pub size: Option<f64>,
    /// `#rrggbb` (kn-core resolves a theme token, and sets the theme's `fg` when absent).
    #[serde(default)]
    pub color: Option<String>,
    /// A multiple of the font size, 1.0 to 2.0.
    #[serde(default)]
    pub line_height: Option<f64>,
}

/// The vendored font families (C20).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum FontFamily {
    /// Noto Sans.
    #[default]
    NotoSans,
    /// Noto Serif.
    NotoSerif,
    /// Noto Sans Mono.
    NotoSansMono,
    /// Arimo, with Arial's letter widths (kn-dev spec p6/18 R9).
    Arimo,
}

impl FontFamily {
    /// The family's name in the request's fonts (`noto-sans`, …).
    pub fn key(self) -> &'static str {
        match self {
            Self::NotoSans => "noto-sans",
            Self::NotoSerif => "noto-serif",
            Self::NotoSansMono => "noto-sans-mono",
            Self::Arimo => "arimo",
        }
    }

    /// The typographic family name inside the font files.
    pub fn typst_name(self) -> &'static str {
        match self {
            Self::NotoSans => "Noto Sans",
            Self::NotoSerif => "Noto Serif",
            Self::NotoSansMono => "Noto Sans Mono",
            Self::Arimo => "Arimo",
        }
    }
}

/// `firstPage`.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstPage {
    /// Default `true`.
    #[serde(default)]
    pub header: Option<bool>,
    /// Default `true`.
    #[serde(default)]
    pub footer: Option<bool>,
}

/// Text marks.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    /// Bold weight.
    Bold,
    /// Italic style.
    Italic,
    /// Underlined.
    Underline,
    /// Struck through.
    Strike,
}

/// A block's horizontal alignment.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    /// The start of the line.
    Start,
    /// Centred.
    Center,
    /// The end of the line.
    End,
}

/// A paragraph's alignment.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    /// The start of the line.
    Start,
    /// Centred.
    Center,
    /// The end of the line.
    End,
    /// Both edges.
    Justify,
}

/// A value's format (C12).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "style", rename_all = "lowercase")]
pub enum Format {
    /// A grouped decimal.
    #[serde(rename_all = "camelCase")]
    Decimal {
        /// 0 to 10.
        #[serde(default)]
        min_fraction_digits: Option<u8>,
        /// 0 to 10.
        #[serde(default)]
        max_fraction_digits: Option<u8>,
        /// Default `true`.
        #[serde(default)]
        grouping: Option<bool>,
    },
    /// A percent: `15` is `15 %`.
    #[serde(rename_all = "camelCase")]
    Percent {
        /// 0 to 10.
        #[serde(default)]
        min_fraction_digits: Option<u8>,
        /// 0 to 10.
        #[serde(default)]
        max_fraction_digits: Option<u8>,
        /// Default `true`.
        #[serde(default)]
        grouping: Option<bool>,
    },
    /// An amount of money.
    Currency {
        /// Default `symbol`.
        #[serde(default)]
        display: Option<CurrencyDisplay>,
        /// The ISO 4217 code; default the value's own.
        #[serde(default)]
        currency: Option<String>,
    },
    /// A date.
    Date {
        /// Default `medium`.
        #[serde(default)]
        length: Option<Length>,
    },
    /// A date and a time.
    Datetime {
        /// Default `medium`.
        #[serde(default)]
        length: Option<Length>,
    },
    /// A time.
    Time {
        /// Default `medium`.
        #[serde(default)]
        length: Option<Length>,
    },
    /// A boolean, by its two labels.
    Boolean {
        /// The label of `true`.
        #[serde(rename = "true")]
        yes: String,
        /// The label of `false`.
        #[serde(rename = "false")]
        no: String,
    },
}

/// How a currency is named.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CurrencyDisplay {
    /// `€`.
    Symbol,
    /// `EUR`.
    Code,
    /// `euros`.
    Name,
}

/// A date or time format's length.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Length {
    /// `24/11/2026`.
    Short,
    /// `24 nov 2026`.
    Medium,
    /// `24 november 2026`.
    Long,
    /// `dinsdag 24 november 2026`.
    Full,
}

/// A condition on the raw values (C12, spec p2/03's operators).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Condition {
    /// Every one holds.
    All {
        /// At least one.
        all: Vec<Condition>,
    },
    /// At least one holds.
    Any {
        /// At least one.
        any: Vec<Condition>,
    },
    /// It does not hold.
    Not {
        /// The condition negated.
        not: Box<Condition>,
    },
    /// A comparison of one path's value.
    Compare {
        /// From the record the condition is evaluated on.
        path: String,
        /// The operator.
        op: Op,
        /// The operand; none for `isNull` and `isNotNull`.
        #[serde(default)]
        value: Option<serde_json::Value>,
    },
}

/// A comparison operator.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Op {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Greater.
    Gt,
    /// Greater or equal.
    Gte,
    /// Less.
    Lt,
    /// Less or equal.
    Lte,
    /// One of a list.
    In,
    /// Null.
    IsNull,
    /// Not null.
    IsNotNull,
    /// A substring, or a picklist's value.
    Contains,
}

/// An inline.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Inline {
    /// Static text, never markup.
    Text {
        /// 1 to 10000 characters.
        text: String,
        /// Marks.
        #[serde(default)]
        marks: Vec<Mark>,
        /// `#rrggbb`.
        #[serde(default)]
        color: Option<String>,
        /// `https:` or `mailto:`.
        #[serde(default)]
        link: Option<String>,
        /// Points, 4 to 72; default the text around it (kn-dev spec p6/18 R6).
        #[serde(default)]
        size: Option<f64>,
    },
    /// A formatted value.
    Field {
        /// From the record in scope.
        path: String,
        /// Default by the value's type (C12).
        #[serde(default)]
        format: Option<Format>,
        /// The text for a null value.
        #[serde(default)]
        empty: Option<String>,
        /// Marks.
        #[serde(default)]
        marks: Vec<Mark>,
        /// `#rrggbb`.
        #[serde(default)]
        color: Option<String>,
        /// Points, 4 to 72; default the text around it (kn-dev spec p6/18 R6).
        #[serde(default)]
        size: Option<f64>,
    },
    /// The current page's number.
    PageNumber {},
    /// The number of pages.
    PageCount {},
    /// The generation time.
    GeneratedAt {
        /// Default `datetime` `medium`.
        #[serde(default)]
        format: Option<Format>,
    },
    /// A line break.
    LineBreak {},
    /// A square with a cross when its condition holds (kn-dev spec p6/18 R7).
    Checkbox {
        /// From the record a `field` in the same place starts at.
        when: Condition,
        /// Points, 4 to 40; default 8.
        #[serde(default)]
        size: Option<f64>,
    },
    /// Dots that fill the rest of the line (kn-dev spec p6/18 R8).
    Leader {},
}

/// A list item.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListItem {
    /// Its text.
    pub content: Vec<Inline>,
}

/// One label and value of a `fields` block.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRow {
    /// The label.
    pub label: Vec<Inline>,
    /// The value.
    pub value: Vec<Inline>,
}

/// A table's column.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    /// The header cell.
    pub header: Vec<Inline>,
    /// The cell of each row, its paths from the row.
    pub cell: Vec<Inline>,
    /// A relative width (`fr`); default as wide as its content.
    #[serde(default)]
    pub width: Option<f64>,
    /// The column's alignment.
    #[serde(default)]
    pub align: Option<Align>,
}

/// A table's sort key.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortKey {
    /// From the row.
    pub path: String,
    /// The direction.
    pub direction: Direction,
}

/// A sort direction.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Smallest first; nulls last.
    Asc,
    /// Largest first; nulls last.
    Desc,
}

/// A table footer row.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FooterRow {
    /// Its cells, their paths from the root record.
    pub cells: Vec<FooterCell>,
}

/// A table footer cell.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FooterCell {
    /// Its text.
    pub content: Vec<Inline>,
    /// Columns spanned; default 1.
    #[serde(default)]
    pub span: Option<u32>,
    /// Its alignment.
    #[serde(default)]
    pub align: Option<Align>,
}

/// A column of a `columns` block.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutColumn {
    /// A relative width (`fr`); default 1.
    #[serde(default)]
    pub width: Option<f64>,
    /// Its blocks.
    pub blocks: Vec<Block>,
}

/// A grid column's width.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
pub enum GridWidth {
    /// Millimetres.
    Mm {
        /// 1 to 1000.
        mm: f64,
    },
    /// A share of the width the other columns leave.
    Fr {
        /// Relative.
        fr: f64,
    },
}

/// A grid's row. Its cells fill the columns no cell above spans into, from the first.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridRow {
    /// Its cells.
    pub cells: Vec<GridCell>,
    /// Default as tall as its content.
    #[serde(default)]
    pub height: Option<GridHeight>,
}

/// A grid row's height.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
pub enum GridHeight {
    /// At least this.
    Min {
        /// Millimetres.
        min: f64,
    },
    /// This.
    Exact {
        /// Millimetres.
        exact: f64,
    },
}

/// A grid's cell.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GridCell {
    /// Its blocks; none for an empty cell.
    pub blocks: Vec<Block>,
    /// Columns covered; default 1.
    #[serde(default)]
    pub col_span: Option<usize>,
    /// Rows covered; default 1.
    #[serde(default)]
    pub row_span: Option<usize>,
    /// The lines of its edges; default none.
    #[serde(default)]
    pub borders: Borders,
    /// Millimetres per side; default 1.
    #[serde(default)]
    pub padding: Padding,
    /// Its background.
    #[serde(default)]
    pub fill: Option<Fill>,
    /// Default `start`.
    #[serde(default)]
    pub align: Option<Align>,
    /// Default `top`.
    #[serde(default)]
    pub vertical_align: Option<VerticalAlign>,
    /// Points, 4 to 72; default the enclosing cell's, else the template's.
    #[serde(default)]
    pub size: Option<f64>,
    /// A multiple of the font size, 1.0 to 2.0; default as `size`.
    #[serde(default)]
    pub line_height: Option<f64>,
    /// Millimetres between its blocks; default 0.
    #[serde(default)]
    pub spacing: Option<f64>,
}

/// A cell's edges.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Borders {
    /// Its top edge.
    #[serde(default)]
    pub top: Option<Border>,
    /// Its right edge.
    #[serde(default)]
    pub right: Option<Border>,
    /// Its bottom edge.
    #[serde(default)]
    pub bottom: Option<Border>,
    /// Its left edge.
    #[serde(default)]
    pub left: Option<Border>,
}

/// The line of one edge.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Border {
    /// Points, 0.25 to 6.
    pub width: f64,
    /// `#rrggbb`; default the text's colour.
    #[serde(default)]
    pub color: Option<String>,
}

/// A cell's padding, millimetres.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Padding {
    /// Default 1.
    #[serde(default)]
    pub top: Option<f64>,
    /// Default 1.
    #[serde(default)]
    pub right: Option<f64>,
    /// Default 1.
    #[serde(default)]
    pub bottom: Option<f64>,
    /// Default 1.
    #[serde(default)]
    pub left: Option<f64>,
}

/// A cell's background.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    /// `#rrggbb`.
    pub color: String,
}

/// A cell's vertical alignment.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    /// At the top.
    Top,
    /// In the middle.
    Middle,
    /// At the bottom.
    Bottom,
}

/// An image's width.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
pub enum ImageWidth {
    /// Millimetres.
    Mm {
        /// 1 to 1000.
        mm: f64,
    },
    /// A percentage of the available width.
    Percent {
        /// 1 to 100.
        percent: f64,
    },
}

/// A block.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Block {
    /// A heading.
    Heading {
        /// 1 to 3.
        level: u8,
        /// Its text.
        content: Vec<Inline>,
        /// Its alignment.
        #[serde(default)]
        align: Option<TextAlign>,
    },
    /// A paragraph.
    Paragraph {
        /// Its text.
        content: Vec<Inline>,
        /// Its alignment.
        #[serde(default)]
        align: Option<TextAlign>,
    },
    /// A list of static items.
    List {
        /// Numbered when `true`.
        #[serde(default)]
        ordered: Option<bool>,
        /// The items.
        items: Vec<ListItem>,
    },
    /// A label and value grid.
    Fields {
        /// 1 to 3 pairs per line; default 1.
        #[serde(default)]
        columns: Option<u8>,
        /// The pairs.
        rows: Vec<FieldRow>,
    },
    /// One row per related record.
    Table {
        /// A path ending in one to-many hop.
        source: String,
        /// The columns.
        columns: Vec<Column>,
        /// The rows' order.
        #[serde(default)]
        sort: Vec<SortKey>,
        /// The rows kept.
        #[serde(rename = "where", default)]
        filter: Option<Condition>,
        /// Shown when no row is kept.
        #[serde(default)]
        empty: Option<Vec<Inline>>,
        /// Rows after the last, their paths from the root record.
        #[serde(default)]
        footer: Vec<FooterRow>,
        /// Alternate rows shaded.
        #[serde(default)]
        stripes: Option<bool>,
    },
    /// Side-by-side layout.
    Columns {
        /// 1 to 4.
        columns: Vec<LayoutColumn>,
        /// Millimetres between columns; default 6.
        #[serde(default)]
        gap: Option<f64>,
    },
    /// A static grid of fixed columns and rows (kn-dev spec p6/18 R1).
    Grid {
        /// 1 to 24.
        columns: Vec<GridWidth>,
        /// The rows.
        rows: Vec<GridRow>,
    },
    /// An image asset.
    Image {
        /// A `document-assets` key.
        asset: String,
        /// Default the image's own width, at most the available width.
        #[serde(default)]
        width: Option<ImageWidth>,
        /// Its alignment.
        #[serde(default)]
        align: Option<Align>,
    },
    /// A rich text field's formatted text.
    RichText {
        /// A `RICH_TEXT` field.
        path: String,
    },
    /// One of two branches.
    If {
        /// The condition, on the root record.
        when: Condition,
        /// When it holds.
        then: Vec<Block>,
        /// When it does not.
        #[serde(rename = "else", default)]
        otherwise: Vec<Block>,
    },
    /// Vertical space.
    Spacer {
        /// Millimetres.
        height: f64,
    },
    /// A horizontal rule.
    Divider {},
    /// A new page.
    PageBreak {},
}
