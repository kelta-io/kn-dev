//! An inert HTML reader (the same tokenizer as `@kn/blocks`' `html.ts`): tags become a tree,
//! entities are decoded, comments, doctypes and the raw-text elements with their content are
//! dropped. Unclosed elements close at the end; a stray closing tag is ignored. Elements nested
//! deeper than [`MAX_NESTING`] are unwrapped, so no input recurses without bound.

/// One node of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Node {
    /// An element: lower-case tag, its attributes (the first of a name wins), its children.
    Element {
        tag: String,
        attributes: Vec<(String, String)>,
        children: Vec<Node>,
    },
    /// Text, entities decoded.
    Text(String),
}

impl Node {
    /// The value of attribute `name` of an element.
    pub(crate) fn attribute(attributes: &[(String, String)], name: &str) -> Option<String> {
        attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }
}

/// The deepest elements nest; a deeper start tag is ignored and its content joins its parent.
pub(crate) const MAX_NESTING: usize = 128;

/// Elements without content.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

/// Elements whose content is not markup; it is dropped with them.
const RAW: [&str; 9] = [
    "script", "style", "textarea", "title", "noscript", "iframe", "template", "xmp", "noembed",
];

/// The named entities decoded; any other `&name;` stays as written.
fn named(name: &str) -> Option<char> {
    match name.to_ascii_lowercase().as_str() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => None,
    }
}

/// Decodes the named entities above and numeric references (`&#…;`, `&#x…;`): 1 to 7 decimal or
/// 1 to 6 hex digits; zero, a surrogate or a value above U+10FFFF is U+FFFD.
pub(crate) fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        match reference(rest) {
            Some((len, decoded)) => {
                match decoded {
                    Some(c) => out.push(c),
                    None => out.push_str(&rest[..len]),
                }
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The reference at the start of `s` (which starts with `&`): its length and its character, or
/// `None` for a well-formed named reference that is not decoded. `None` when no reference starts
/// here.
fn reference(s: &str) -> Option<(usize, Option<char>)> {
    let body = &s[1..];
    if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let digits = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
        if !(1..=6).contains(&digits) || hex.as_bytes().get(digits) != Some(&b';') {
            return None;
        }
        let code = u32::from_str_radix(&hex[..digits], 16).ok()?;
        return Some((digits + 4, Some(code_point(code))));
    }
    if let Some(dec) = body.strip_prefix('#') {
        let digits = dec.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=7).contains(&digits) || dec.as_bytes().get(digits) != Some(&b';') {
            return None;
        }
        let code: u32 = dec[..digits].parse().ok()?;
        return Some((digits + 3, Some(code_point(code))));
    }
    let letters = body.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letters == 0 || body.as_bytes().get(letters) != Some(&b';') {
        return None;
    }
    Some((letters + 2, named(&body[..letters])))
}

fn code_point(code: u32) -> char {
    match code {
        0 => '\u{fffd}',
        c => char::from_u32(c).unwrap_or('\u{fffd}'),
    }
}

/// JavaScript's `\s`: Unicode white space and U+FEFF.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The tag at the start of `s` (which starts with `<`): `(closing, name, attribute source, length)`.
/// `<`, an optional `/`, a name (an ASCII letter, then letters, digits or `-`), then anything up to
/// `>` with quoted runs skipped whole.
fn tag(s: &str) -> Option<(bool, String, &str, usize)> {
    let bytes = s.as_bytes();
    let mut at = 1;
    let closing = bytes.get(at) == Some(&b'/');
    if closing {
        at += 1;
    }
    let start = at;
    if !bytes.get(at).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    while bytes.get(at).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-') {
        at += 1;
    }
    let name = s[start..at].to_ascii_lowercase();
    let attributes_start = at;
    loop {
        match bytes.get(at)? {
            b'>' => return Some((closing, name, &s[attributes_start..at], at + 1)),
            quote @ (b'"' | b'\'') => {
                let close = s[at + 1..].find(*quote as char)?;
                at += close + 2;
            }
            _ => at += 1,
        }
    }
}

/// The attributes of a start tag's source: `name`, `name=value`, `name="value"`, `name='value'`;
/// names lower-cased, values' entities decoded, the first of a name kept.
fn attributes(source: &str) -> Vec<(String, String)> {
    let name_char = |c: char| !(js_space(c) || matches!(c, '"' | '\'' | '<' | '>' | '/' | '='));
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        if !name_char(first) {
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
        let name = rest[..end].to_lowercase();
        rest = &rest[end..];
        let (value, after) = value(rest).unwrap_or((String::new(), rest));
        rest = after;
        if !name.is_empty() && !out.iter().any(|(n, _)| *n == name) {
            out.push((name, decode_entities(&value)));
        }
    }
    out
}

/// `\s*=\s*` and a value after an attribute name: the value and the rest, or `None`.
fn value(rest: &str) -> Option<(String, &str)> {
    let after_space = rest.trim_start_matches(js_space);
    let after_equals = after_space.strip_prefix('=')?.trim_start_matches(js_space);
    let mut chars = after_equals.chars();
    match chars.next()? {
        quote @ ('"' | '\'') => {
            let inner = &after_equals[1..];
            let close = inner.find(quote)?;
            Some((inner[..close].to_owned(), &inner[close + 1..]))
        }
        _ => {
            let unquoted = |c: char| !(js_space(c) || matches!(c, '"' | '\'' | '=' | '<' | '>' | '`'));
            let end = after_equals.find(|c: char| !unquoted(c)).unwrap_or(after_equals.len());
            (end > 0).then(|| (after_equals[..end].to_owned(), &after_equals[end..]))
        }
    }
}

/// Where `</name` starts in `html` at or after `from`, ASCII case-insensitively.
fn raw_end(html: &str, from: usize, name: &str) -> Option<usize> {
    let needle = format!("</{name}");
    let hay = html.as_bytes();
    (from..=hay.len().checked_sub(needle.len())?)
        .find(|&i| hay[i..i + needle.len()].eq_ignore_ascii_case(needle.as_bytes()))
}

/// An open element while the tree is built.
struct Open {
    tag: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
}

/// Reads `html` into a tree.
pub(crate) fn parse(html: &str) -> Vec<Node> {
    let mut root: Vec<Node> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let mut text = String::new();
    fn children<'a>(root: &'a mut Vec<Node>, stack: &'a mut [Open]) -> &'a mut Vec<Node> {
        match stack.last_mut() {
            Some(open) => &mut open.children,
            None => root,
        }
    }
    fn flush(root: &mut Vec<Node>, stack: &mut [Open], text: &mut String) {
        if !text.is_empty() {
            let decoded = decode_entities(text);
            children(root, stack).push(Node::Text(decoded));
            text.clear();
        }
    }
    fn close(root: &mut Vec<Node>, stack: &mut Vec<Open>, to: usize) {
        while stack.len() > to {
            let Some(open) = stack.pop() else { break };
            let node = Node::Element {
                tag: open.tag,
                attributes: open.attributes,
                children: open.children,
            };
            children(root, stack).push(node);
        }
    }
    let mut at = 0;
    while at < html.len() {
        let Some(offset) = html[at..].find('<') else {
            text.push_str(&html[at..]);
            break;
        };
        let open = at + offset;
        text.push_str(&html[at..open]);
        let rest = &html[open..];
        if rest.starts_with("<!--") {
            at = html[open + 4..]
                .find("-->")
                .map_or(html.len(), |end| open + 4 + end + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            at = html[open..].find('>').map_or(html.len(), |end| open + end + 1);
            continue;
        }
        let Some((closing, name, source, len)) = tag(rest) else {
            // A `<` that starts no tag is text.
            text.push('<');
            at = open + 1;
            continue;
        };
        flush(&mut root, &mut stack, &mut text);
        at = open + len;
        if closing {
            if let Some(index) = stack.iter().rposition(|o| o.tag == name) {
                close(&mut root, &mut stack, index);
            }
            continue;
        }
        if RAW.contains(&name.as_str()) {
            at = raw_end(html, at, &name)
                .and_then(|close| html[close..].find('>').map(|end| close + end + 1))
                .unwrap_or(html.len());
            continue;
        }
        let attributes = attributes(source);
        let void = VOID.contains(&name.as_str()) || source.trim_end_matches(js_space).ends_with('/');
        if void {
            children(&mut root, &mut stack).push(Node::Element {
                tag: name,
                attributes,
                children: Vec::new(),
            });
        } else if stack.len() < MAX_NESTING {
            stack.push(Open {
                tag: name,
                attributes,
                children: Vec::new(),
            });
        }
    }
    flush(&mut root, &mut stack, &mut text);
    close(&mut root, &mut stack, 0);
    root
}
