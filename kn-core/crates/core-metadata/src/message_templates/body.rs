//! A mail's `body` (`message-body.v1`) as the `html` and `text` sources of `kn-template` (kn-dev
//! spec p8/45 R28 to R34). **Security path.** Pure: the save and the internal read both call
//! [`compile`], so no compiled copy is stored and kn-notify never sees a body.
//!
//! What an author writes is text. In HTML every author string is escaped and its `{` is `&#123;`;
//! in the plain part a string with a `{` is a quoted literal. So the only template code in a source
//! is what this file writes, over names it checked. A value is always asked whether it is there,
//! since `kn-template` fails on an undefined one.

use std::fmt::Write as _;

use core_catalogs::document_schema::Resources;
use core_model::protocol;
use serde_json::{Map, Value};
use url::Url;

use crate::FieldError;

#[cfg(test)]
mod tests;

/// The body's schema.
pub const SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/notify/message-body.v1.schema.json";
/// The most blocks and inlines of a body.
pub const MAX_NODES: usize = 500;
/// The deepest a block or an inline stands: a top-level block is 1, what it holds one more.
pub const MAX_DEPTH: usize = 8;
/// More errors than this say nothing more.
const MAX_ERRORS: usize = 50;
/// The field a body's errors are at.
const FIELD: &str = "body";
/// The names every mail has beside its declared variables, each a string.
const RESERVED: [&str; 4] = ["tenant.name", "tenant.brand.name", APP_URL, "recipient.email"];
/// The one reserved name that is an address.
const APP_URL: &str = "tenant.appUrl";

/// The two sources a body makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    /// The HTML part's template.
    pub html: String,
    /// The plain part's template.
    pub text: String,
}

/// What a name's value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Boolean,
}

/// Turns `body` into its sources under the `variables` schema, or says what is wrong, each error at
/// its node. A source may be over the size a source may have: the caller checks that, as it does
/// for written ones.
///
/// # Errors
/// The shape, the size and depth, names and addresses.
pub fn compile(body: &Value, variables: &Value) -> Result<Sources, Vec<FieldError>> {
    let mut size = Size::default();
    size.blocks(body.get("blocks"), &format!("{FIELD}/blocks"), 1);
    if let Some(error) = size.error {
        return Err(vec![error]);
    }
    let errors = shape(body);
    if !errors.is_empty() {
        return Err(errors);
    }
    let empty = Map::new();
    let mut writer = Writer {
        properties: variables.get("properties").and_then(Value::as_object).unwrap_or(&empty),
        html: String::new(),
        text: String::new(),
        errors: Vec::new(),
    };
    writer.document(body);
    if writer.errors.is_empty() {
        Ok(Sources {
            html: writer.html,
            text: writer.text,
        })
    } else {
        writer.errors.truncate(MAX_ERRORS);
        Err(writer.errors)
    }
}

/// Counts nodes and levels before anything else reads the body, so what follows is bounded.
#[derive(Default)]
struct Size {
    nodes: usize,
    error: Option<FieldError>,
}

impl Size {
    fn list(&mut self, list: Option<&Value>, at: &str, depth: usize, mut each: impl FnMut(&mut Self, &Value, &str)) {
        for (index, node) in list.and_then(Value::as_array).into_iter().flatten().enumerate() {
            let at = format!("{at}/{index}");
            self.nodes += 1;
            if self.nodes > MAX_NODES {
                self.refuse(&at, "nodes", MAX_NODES);
            } else if depth > MAX_DEPTH {
                self.refuse(&at, "depth", MAX_DEPTH);
            }
            if self.error.is_some() {
                return;
            }
            each(self, node, &at);
        }
    }

    fn refuse(&mut self, at: &str, reason: &str, limit: usize) {
        let detail = match reason {
            "nodes" => format!("A mail has at most {limit} blocks and pieces of text"),
            _ => format!("A mail's blocks stand at most {limit} levels deep"),
        };
        let meta = Map::from_iter([
            ("reason".to_owned(), Value::from(reason)),
            ("limit".to_owned(), Value::from(limit)),
        ]);
        self.error
            .get_or_insert_with(|| FieldError::new(at, "messageBodyTooComplex", detail).with_meta(meta));
    }

    fn inlines(&mut self, list: Option<&Value>, at: &str, depth: usize) {
        self.list(list, at, depth, |_, _, _| {});
    }

    fn blocks(&mut self, list: Option<&Value>, at: &str, depth: usize) {
        self.list(list, at, depth, |size, block, at| {
            size.inlines(block.get("content"), &format!("{at}/content"), depth + 1);
            let items = block.get("items").and_then(Value::as_array).into_iter().flatten();
            for (index, item) in items.enumerate() {
                size.inlines(item.get("content"), &format!("{at}/items/{index}/content"), depth + 1);
            }
            for branch in ["then", "else"] {
                size.blocks(block.get(branch), &format!("{at}/{branch}"), depth + 1);
            }
        });
    }
}

/// The schema definition of a block or an inline of `kind`.
fn definition(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "heading" => "headingBlock",
        "paragraph" => "paragraphBlock",
        "list" => "listBlock",
        "divider" => "dividerBlock",
        "button" => "button",
        "logo" => "logo",
        "image" => "image",
        "if" => "if",
        "text" => "text",
        "lineBreak" => "lineBreak",
        "link" => "link",
        "variable" => "variable",
        _ => return None,
    })
}

/// The body against its schema. A block that fits no kind fails the schema's `oneOf` as a whole;
/// its `type` says which one was meant, so the error is at the member that is wrong.
fn shape(body: &Value) -> Vec<FieldError> {
    let Some((schema, root)) = protocol::schema_node(SCHEMA_ID) else {
        return vec![FieldError::new(FIELD, "schema", "The schema of a mail is not embedded")];
    };
    let resources = Resources::new([&schema.document]);
    let mut errors = Vec::new();
    let mut open = vec![(FIELD.to_owned(), root, body)];
    while let Some((at, node, value)) = open.pop() {
        for error in crate::theme::failures(&resources, &at, &schema.id, node, value) {
            let inside = error
                .field
                .as_deref()
                .and_then(|field| field.strip_prefix(at.as_str()))
                .filter(|_| error.code() == "oneOf")
                .and_then(|path| value.pointer(path))
                .and_then(|value| Some((value, definition(value.get("type")?.as_str()?)?)))
                .and_then(|(value, name)| Some((value, schema.document.pointer(&format!("/$defs/{name}"))?)));
            match inside {
                Some((value, node)) => open.push((error.field.unwrap_or_default(), node, value)),
                None => errors.push(error),
            }
            if errors.len() >= MAX_ERRORS {
                return errors;
            }
        }
    }
    errors.sort_by(|a, b| a.field.cmp(&b.field));
    errors
}

/// Where the blank line between two blocks of the plain part goes. A block that may print nothing
/// takes its blank line with it, so the part never starts or ends with one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gap {
    Before,
    After,
    None,
}

struct Writer<'a> {
    properties: &'a Map<String, Value>,
    html: String,
    text: String,
    errors: Vec<FieldError>,
}

const COLUMN_OPEN: &str = "<!doctype html><html><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"></head>\
<body style=\"margin:0;padding:0;background-color:#ffffff\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"border-collapse:collapse\">\
<tr><td align=\"center\" style=\"padding:24px 16px\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"border-collapse:collapse;max-width:600px\">\
<tr><td align=\"left\" style=\"font-family:Arial,Helvetica,sans-serif;font-size:16px;line-height:1.5;color:#1a1a1a\">";
const COLUMN_CLOSE: &str = "</td></tr></table></td></tr></table></body></html>";
const PARAGRAPH: &str = "<p style=\"margin:0 0 16px\">";

impl<'a> Writer<'a> {
    fn document(&mut self, body: &'a Value) {
        self.html.push_str(COLUMN_OPEN);
        self.blocks(children(body, "blocks"), &format!("{FIELD}/blocks"), Gap::None);
        self.html.push_str(COLUMN_CLOSE);
    }

    /// Writes `blocks`. With [`Gap::None`] they stand alone: what is before the first one that always
    /// prints takes its blank line after it, and what follows, before.
    fn blocks(&mut self, blocks: &'a [Value], at: &str, gap: Gap) {
        let first = blocks.iter().position(always_prints);
        for (index, block) in blocks.iter().enumerate() {
            let gap = match (gap, first) {
                (Gap::None, Some(first)) if index == first => Gap::None,
                (Gap::None, Some(first)) if index > first => Gap::Before,
                (Gap::None, _) => Gap::After,
                (gap, _) => gap,
            };
            self.block(block, &format!("{at}/{index}"), gap);
        }
    }

    /// Writes template code to both parts.
    fn both(&mut self, code: &str) {
        self.html.push_str(code);
        self.text.push_str(code);
    }

    fn separated(&mut self, gap: Gap, write: impl FnOnce(&mut Self)) {
        if gap == Gap::Before {
            self.text.push_str("\n\n");
        }
        write(self);
        if gap == Gap::After {
            self.text.push_str("\n\n");
        }
    }

    fn block(&mut self, block: &'a Value, at: &str, gap: Gap) {
        // Past this no source is taken, so there is no more to write (the caller refuses it).
        if self.html.len().max(self.text.len()) > super::MAX_SOURCE_BYTES {
            return;
        }
        match string(block, "type") {
            "heading" => {
                let (open, close) = match block.get("level").and_then(Value::as_u64) {
                    Some(1) => ("<h1 style=\"margin:0 0 16px;font-size:24px;line-height:1.3\">", "</h1>"),
                    _ => ("<h2 style=\"margin:0 0 16px;font-size:20px;line-height:1.3\">", "</h2>"),
                };
                self.html.push_str(open);
                self.separated(gap, |w| w.inlines(block, at));
                self.html.push_str(close);
            }
            "paragraph" => {
                self.html.push_str(PARAGRAPH);
                self.separated(gap, |w| w.inlines(block, at));
                self.html.push_str("</p>");
            }
            "list" => self.separated(gap, |w| w.items(block, at)),
            "divider" => {
                self.html
                    .push_str("<hr style=\"margin:24px 0;border:0;border-top:1px solid #d9d9d9\">");
                self.separated(gap, |w| w.text.push_str("---"));
            }
            "button" => self.button(block, at, gap),
            "logo" => {
                let _ = write!(
                    self.html,
                    "{{% if tenant.brand.logoUrl %}}{PARAGRAPH}<img src=\"{{{{ tenant.brand.logoUrl }}}}\" \
                     alt=\"{{{{ tenant.name }}}}\" height=\"48\"></p>{{% endif %}}"
                );
            }
            "image" => self.image(block, at, gap),
            "if" => {
                let when = block.get("when").unwrap_or(&Value::Null);
                let condition = self.condition(when, &format!("{at}/when"));
                self.both(&format!("{{% if {condition} %}}"));
                self.blocks(children(block, "then"), &format!("{at}/then"), gap);
                if block.get("else").is_some() {
                    self.both("{% else %}");
                    self.blocks(children(block, "else"), &format!("{at}/else"), gap);
                }
                self.both("{% endif %}");
            }
            _ => {}
        }
    }

    fn items(&mut self, block: &'a Value, at: &str) {
        let tag = if block.get("ordered").and_then(Value::as_bool) == Some(true) {
            "ol"
        } else {
            "ul"
        };
        let _ = write!(self.html, "<{tag} style=\"margin:0 0 16px;padding:0 0 0 24px\">");
        for (index, item) in children(block, "items").iter().enumerate() {
            self.html.push_str("<li style=\"margin:0 0 4px\">");
            self.text.push_str(if index == 0 { "- " } else { "\n- " });
            self.inlines(item, &format!("{at}/items/{index}"));
            self.html.push_str("</li>");
        }
        let _ = write!(self.html, "</{tag}>");
    }

    /// A button; nothing at all when its address is not there (R32).
    fn button(&mut self, block: &'a Value, at: &str, gap: Gap) {
        let Some(address) = self.address(block, at) else {
            return;
        };
        let label = string(block, "label");
        self.check_text(label, &format!("{at}/label"));
        if let Some(there) = &address.there {
            self.both(&format!("{{% if {there} %}}"));
        }
        let _ = write!(
            self.html,
            "{PARAGRAPH}<a href=\"{}\"{{% if tenant.brand.primaryColor %}} style=\"display:inline-block;\
             padding:10px 16px;border-radius:4px;background-color:{{{{ tenant.brand.primaryColor }}}};\
             color:#ffffff;text-decoration:none\"{{% endif %}}>",
            address.html
        );
        html(&mut self.html, label);
        self.html.push_str("</a></p>");
        self.separated(gap, |w| {
            plain(&mut w.text, label);
            w.text.push_str(": ");
            w.text.push_str(&address.text);
        });
        if address.there.is_some() {
            self.both("{% endif %}");
        }
    }

    fn image(&mut self, block: &'a Value, at: &str, gap: Gap) {
        let alt = string(block, "alt");
        self.check_text(alt, &format!("{at}/alt"));
        let Some(src) = literal(string(block, "src"), &["https"]) else {
            self.link_invalid(
                &format!("{at}/src"),
                "An image's address is an https: URL without user information",
            );
            return;
        };
        let _ = write!(self.html, "{PARAGRAPH}<img src=\"");
        html(&mut self.html, &src);
        self.html.push_str("\" alt=\"");
        html(&mut self.html, alt);
        self.html.push('"');
        if let Some(width) = block.get("width").and_then(Value::as_u64) {
            let _ = write!(self.html, " width=\"{width}\"");
        }
        self.html
            .push_str(" style=\"display:block;max-width:100%;height:auto\"></p>");
        self.separated(gap, |w| plain(&mut w.text, alt));
    }

    fn inlines(&mut self, holder: &'a Value, at: &str) {
        for (index, inline) in children(holder, "content").iter().enumerate() {
            let at = format!("{at}/content/{index}");
            match string(inline, "type") {
                "text" => {
                    let text = string(inline, "text");
                    self.check_text(text, &format!("{at}/text"));
                    let marks: Vec<&str> = children(inline, "marks")
                        .iter()
                        .filter_map(|mark| tag(mark.as_str()?))
                        .collect();
                    for mark in &marks {
                        let _ = write!(self.html, "<{mark}>");
                    }
                    html(&mut self.html, text);
                    for mark in marks.iter().rev() {
                        let _ = write!(self.html, "</{mark}>");
                    }
                    plain(&mut self.text, text);
                }
                "lineBreak" => {
                    self.html.push_str("<br>");
                    self.text.push('\n');
                }
                "variable" => self.variable(inline, &at),
                "link" => self.link(inline, &at),
                _ => {}
            }
        }
    }

    /// A variable's value, else its fallback, else nothing (R29). The fallback is template text in
    /// an `else` branch: as the argument of `default` it would be escaped twice.
    fn variable(&mut self, inline: &'a Value, at: &str) {
        let name = string(inline, "name");
        self.kind(name, &format!("{at}/name"));
        self.both(&format!("{{% if {} %}}{{{{ {name} }}}}", there(name)));
        if let Some(fallback) = inline.get("fallback").and_then(Value::as_str) {
            self.check_text(fallback, &format!("{at}/fallback"));
            self.both("{% else %}");
            html(&mut self.html, fallback);
            plain(&mut self.text, fallback);
        }
        self.both("{% endif %}");
    }

    /// A link; its text alone when its address is not there (R32).
    fn link(&mut self, inline: &'a Value, at: &str) {
        let Some(address) = self.address(inline, at) else {
            return;
        };
        let (open, close) = match &address.there {
            Some(there) => (format!("{{% if {there} %}}"), "{% endif %}"),
            None => (String::new(), ""),
        };
        let _ = write!(self.html, "{open}<a href=\"{}\">{close}", address.html);
        let text = inline.get("text").unwrap_or(&Value::Null);
        match text.as_str() {
            Some(text) => {
                self.check_text(text, &format!("{at}/text"));
                html(&mut self.html, text);
                plain(&mut self.text, text);
            }
            None => {
                let name = string(text, "variable");
                self.kind(name, &format!("{at}/text/variable"));
                self.both(&format!("{{% if {} %}}{{{{ {name} }}}}{{% endif %}}", there(name)));
            }
        }
        let _ = write!(self.html, "{open}</a>{close}");
        // A link that shows its address shows it once.
        if inline.get("href") != Some(text) {
            let _ = write!(self.text, "{open} ({}){close}", address.text);
        }
    }

    fn condition(&mut self, when: &'a Value, at: &str) -> String {
        let name = string(when, "variable");
        let Some(kind) = self.kind(name, &format!("{at}/variable")) else {
            return String::new();
        };
        let there = there(name);
        let Some(equals) = when.get("equals") else {
            return match kind {
                Kind::Text => filled(name),
                Kind::Number => there,
                Kind::Boolean => format!("{there} and {name}"),
            };
        };
        let written = match (kind, equals) {
            // The schema leaves it only letters, digits, spaces, `_`, `.` and `-`.
            (Kind::Text, Value::String(text)) => Some(format!("'{text}'")),
            (Kind::Boolean, Value::Bool(value)) => Some(value.to_string()),
            (Kind::Number, Value::Number(number)) => number_literal(number),
            _ => None,
        };
        match written {
            Some(written) => format!("{there} and {name} == {written}"),
            // `1 == true` holds in the template engine, so a value of another type would be true
            // where the two are not the same.
            None => {
                self.errors.push(FieldError::new(
                    &format!("{at}/equals"),
                    "type",
                    format!("The value does not fit the variable '{name}'"),
                ));
                String::new()
            }
        }
    }

    /// What the value of `name` is; an error at `at` when it is not one a mail prints.
    fn kind(&mut self, name: &str, at: &str) -> Option<Kind> {
        let kind = self.kind_of(name);
        if kind.is_none() {
            self.errors.push(FieldError::new(
                at,
                "undeclaredVariable",
                format!("Variable '{name}' is not declared as a text, a number or a yes/no value"),
            ));
        }
        kind
    }

    fn kind_of(&self, name: &str) -> Option<Kind> {
        if RESERVED.contains(&name) {
            return Some(Kind::Text);
        }
        let declared = self.properties.get(name)?.get("type")?;
        let one = |kind: &Value| match kind.as_str() {
            Some("string") => Some(Kind::Text),
            Some("number" | "integer") => Some(Kind::Number),
            Some("boolean") => Some(Kind::Boolean),
            _ => None,
        };
        let Some(kinds) = declared.as_array() else {
            return one(declared);
        };
        // `["string", "null"]` is a string that may be null.
        let mut kinds = kinds.iter().filter(|kind| kind.as_str() != Some("null")).map(one);
        let first = kinds.next()??;
        kinds.all(|kind| kind == Some(first)).then_some(first)
    }

    /// The `href` of `holder`, or `None` with an error at it.
    fn address(&mut self, holder: &'a Value, at: &str) -> Option<Address> {
        let href = holder.get("href")?;
        if let Some(written) = href.as_str() {
            if let Some(url) = literal(written, &["https", "mailto"]) {
                let mut address = Address {
                    html: String::new(),
                    text: String::new(),
                    there: None,
                };
                html(&mut address.html, &url);
                plain(&mut address.text, &url);
                return Some(address);
            }
        } else {
            let name = string(href, "variable");
            if name == APP_URL || (!RESERVED.contains(&name) && self.kind_of(name) == Some(Kind::Text)) {
                return Some(Address {
                    html: format!("{{{{ {name} }}}}"),
                    text: format!("{{{{ {name} }}}}"),
                    there: Some(filled(name)),
                });
            }
        }
        self.link_invalid(
            &format!("{at}/href"),
            "An address is an https: or mailto: URL without user information, a declared text variable or tenant.appUrl",
        );
        None
    }

    fn link_invalid(&mut self, at: &str, detail: &str) {
        self.errors.push(FieldError::new(at, "messageLinkInvalid", detail));
    }

    /// U+0000 is in no HTML text and no stored JSON.
    fn check_text(&mut self, text: &str, at: &str) {
        if text.contains('\0') {
            self.errors.push(FieldError::new(
                at,
                "pattern",
                "A text cannot hold the character U+0000",
            ));
        }
    }
}

/// An address in both parts, and the test that it is there when it is a variable's.
struct Address {
    html: String,
    text: String,
    there: Option<String>,
}

fn children<'a>(node: &'a Value, member: &str) -> &'a [Value] {
    node.get(member)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Whether `block` prints something in the plain part whatever the values are.
fn always_prints(block: &Value) -> bool {
    match string(block, "type") {
        "logo" => false,
        "button" => block.get("href").is_some_and(Value::is_string),
        "if" => ["then", "else"]
            .iter()
            .all(|branch| children(block, branch).iter().any(always_prints)),
        _ => true,
    }
}

fn string<'a>(node: &'a Value, member: &str) -> &'a str {
    node.get(member).and_then(Value::as_str).unwrap_or_default()
}

fn tag(mark: &str) -> Option<&'static str> {
    Some(match mark {
        "bold" => "strong",
        "italic" => "em",
        "underline" => "u",
        "strike" => "s",
        _ => return None,
    })
}

/// The test that `name` has a value.
fn there(name: &str) -> String {
    format!("{name} is defined and {name} is not none")
}

/// The test that the text `name` has a value that is not empty.
fn filled(name: &str) -> String {
    format!("{} and {name} != ''", there(name))
}

/// A number of zero or more as the template engine reads it; `None` when it has none like it.
fn number_literal(number: &serde_json::Number) -> Option<String> {
    if let Some(whole) = number.as_u64() {
        return Some(whole.to_string());
    }
    let float = number.as_f64().filter(|float| float.is_finite() && *float >= 0.0)?;
    // `-` is no operator of a mail's template, and minus zero is zero.
    Some(if float == 0.0 {
        "0".to_owned()
    } else {
        format!("{float:?}")
    })
}

/// `written` as the URL it parses to, when it has one of `schemes`, somewhere to go and no user
/// information.
fn literal(written: &str, schemes: &[&str]) -> Option<String> {
    let url = Url::parse(written).ok()?;
    let goes = match url.scheme() {
        "mailto" => !url.path().is_empty(),
        _ => url.host_str().is_some_and(|host| !host.is_empty()),
    };
    (goes && schemes.contains(&url.scheme()) && url.username().is_empty() && url.password().is_none())
        .then(|| url.into())
}

/// Author text in HTML, an attribute's value included.
fn html(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '{' => out.push_str("&#123;"),
            // HTML reads a bare carriage return as a line feed.
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// Author text in the plain part: from its first `{` to its last it is one quoted literal.
fn plain(out: &mut String, text: &str) {
    let (Some(first), Some(last)) = (text.find('{'), text.rfind('{')) else {
        out.push_str(text);
        return;
    };
    out.push_str(&text[..first]);
    out.push_str("{{ '");
    for c in text[first..=last].chars() {
        if matches!(c, '\\' | '\'') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push_str("' }}");
    out.push_str(&text[last + 1..]);
}
