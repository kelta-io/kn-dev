//! Rich text's blocks as Typst source: the one writer of them, for a document's `richText` block
//! and for a report's words (kn-dev spec p8/45 R22). Every text and link target is an input.

use std::fmt::Write;

use crate::template::Mark;
use crate::values::{RichBlock, RichInline};

/// Where the source goes, and the inputs it names.
pub(crate) trait Sink {
    /// The source so far.
    fn source(&mut self) -> &mut String;
    /// The place of a text that is drawn.
    fn text(&mut self, text: &str) -> usize;
    /// The place of a link's target.
    fn target(&mut self, href: &str) -> usize;
}

/// What differs between the two papers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Dress {
    /// A heading is one of the page's own. A report's words stand under the report's headings, so
    /// theirs is bold text: a level that is skipped would break the outline a reader hears.
    pub(crate) headings: bool,
    /// Italics are slanted: a report carries no italic letters.
    pub(crate) slant: bool,
}

/// A document's.
pub(crate) const DOCUMENT: Dress = Dress {
    headings: true,
    slant: false,
};

/// A report's.
pub(crate) const REPORT: Dress = Dress {
    headings: false,
    slant: true,
};

/// The expression of the input `index` with its marks; `args` are more arguments of `text`.
pub(crate) fn marked(index: usize, marks: &[Mark], mut args: Vec<String>, slant: bool) -> String {
    let italic = marks.contains(&Mark::Italic);
    if italic && !slant {
        args.insert(0, "style: \"italic\"".to_owned());
    }
    if marks.contains(&Mark::Bold) {
        args.insert(0, "weight: \"bold\"".to_owned());
    }
    let mut expr = format!("s.at({index})");
    if !args.is_empty() {
        expr = format!("text({}, {expr})", args.join(", "));
    }
    if italic && slant {
        expr = format!("skew(ax: -12deg, reflow: false, {expr})");
    }
    if marks.contains(&Mark::Underline) {
        expr = format!("underline({expr})");
    }
    if marks.contains(&Mark::Strike) {
        expr = format!("strike({expr})");
    }
    expr
}

/// Writes `blocks` as markup.
pub(crate) fn blocks(out: &mut impl Sink, blocks: &[RichBlock], dress: Dress) {
    let mut rest = blocks;
    while let Some(first) = rest.first() {
        // The paragraphs of a quote stand beside one rule.
        let quoted = rest
            .iter()
            .take_while(|block| matches!(block, RichBlock::Paragraph { quote: true, .. }))
            .count();
        out.source().push('#');
        if quoted > 0 {
            out.source()
                .push_str("block(inset: (left: 8pt), stroke: (left: 1.5pt + rule))[\n");
            for block in &rest[..quoted] {
                if let RichBlock::Paragraph { content, .. } = block {
                    out.source().push_str("#par(");
                    inlines(out, content, dress);
                    out.source().push_str(")\n\n");
                }
            }
            out.source().push(']');
            rest = &rest[quoted..];
        } else {
            block(out, first, dress);
            rest = &rest[1..];
        }
        out.source().push_str("\n\n");
    }
}

fn block(out: &mut impl Sink, block: &RichBlock, dress: Dress) {
    match block {
        RichBlock::Paragraph { content, .. } => {
            out.source().push_str("par(");
            inlines(out, content, dress);
            out.source().push(')');
        }
        RichBlock::Heading { content, .. } if !dress.headings => {
            out.source().push_str("par(strong(");
            inlines(out, content, dress);
            out.source().push_str("))");
        }
        RichBlock::Heading { level, content } => {
            let _ = write!(
                out.source(),
                "heading(level: {}, outlined: false, bookmarked: false, numbering: none, ",
                (*level).clamp(1, 3)
            );
            inlines(out, content, dress);
            out.source().push(')');
        }
        RichBlock::List { ordered, items } => {
            out.source().push_str(if *ordered { "enum(" } else { "list(" });
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.source().push_str(", ");
                }
                out.source().push_str("[\n");
                blocks(out, item, dress);
                out.source().push(']');
            }
            out.source().push(')');
        }
    }
}

fn inlines(out: &mut impl Sink, all: &[RichInline], dress: Dress) {
    if all.is_empty() {
        out.source().push_str("[]");
        return;
    }
    out.source().push_str("{ ");
    for (i, inline) in all.iter().enumerate() {
        if i > 0 {
            out.source().push_str("; ");
        }
        match inline {
            RichInline::Text { text, marks } => {
                let index = out.text(text);
                let expr = marked(index, marks, Vec::new(), dress.slant);
                out.source().push_str(&expr);
            }
            RichInline::LineBreak {} => out.source().push_str("linebreak()"),
            RichInline::Link { href, content } => {
                let href = out.target(href);
                let _ = write!(out.source(), "link(s.at({href}), ");
                inlines(out, content, dress);
                out.source().push(')');
            }
        }
    }
    out.source().push_str(" }");
}
