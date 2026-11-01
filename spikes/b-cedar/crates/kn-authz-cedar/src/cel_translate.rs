//! CEL (Cerbos dialect, as custom rules and the visual editor produce it) → Cedar.
//!
//! **Error semantics.** A Cerbos rule condition that errors (missing attribute, no overload)
//! does not match, and CEL's `&&`/`||` absorb errors commutatively (`error || true` is
//! `true`). Cedar errors are not commutative (`error || true` errors) and a schema-validated
//! policy cannot read an optional attribute without `has`. So every boolean CEL expression `e`
//! is translated to a *pair* of error-free Cedar expressions: `T(e)` — "CEL evaluates `e` to
//! true" — and `F(e)` — "CEL evaluates `e` to false". "CEL errors" is neither. The policy
//! condition is `T(cond)`. For `&&`: `T = Ta && Tb`, `F = Fa || Fb`; for `||` the dual; for
//! `!` swap. An atom is defined only when every attribute it reads is present (`has`).
//!
//! Anything outside the translatable subset returns [`Untranslatable`]; the compiler then
//! routes the rule through the `cel` crate (see `cel_fallback`).

use std::collections::BTreeMap;

use cel::common::ast::{Expr, IdedExpr, LiteralValue, operators};
use serde_json::Value;

/// Cedar type of a record attribute, derived from the collection field type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldTy {
    Str,
    Bool,
    Long,
    Decimal,
    /// a string attribute (as CEL sees it) with a `datetime` shadow `"<name>@ts"` the host
    /// fills when the value is a valid RFC 3339 timestamp
    DateTimeStr,
}

impl FieldTy {
    pub fn from_kelta(ty: &str) -> FieldTy {
        match ty.to_ascii_uppercase().as_str() {
            "BOOLEAN" | "CHECKBOX" => FieldTy::Bool,
            // not AUTO_NUMBER: its values are formatted strings (prefix, zero padding); the
            // prod-clone half found 253 sampled values a Long could not hold
            "INTEGER" | "LONG" => FieldTy::Long,
            "DOUBLE" | "NUMBER" | "CURRENCY" | "PERCENT" | "DECIMAL" => FieldTy::Decimal,
            "DATETIME" | "TIMESTAMP" => FieldTy::DateTimeStr,
            // STRING, TEXT, EMAIL, PICKLIST, LOOKUP, DATE, AUTO_NUMBER, MULTI_PICKLIST (stringified by the
            // worker's toAttributeValue), ...
            _ => FieldTy::Str,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ty {
    Str,
    Bool,
    Long,
    Decimal,
    Datetime,
    Duration,
    StrSet,
}

#[derive(Debug, Clone)]
enum Lit {
    Str(String),
    Int(i64),
    Double(f64),
    Bool(bool),
    Null,
    List(Vec<Lit>),
    Map(Vec<(Lit, Lit)>),
}

#[derive(Debug, Clone)]
struct V {
    cedar: String,
    /// conditions under which reading the value cannot error
    def: Vec<String>,
    ty: Ty,
}

#[derive(Debug, Clone)]
enum Tv {
    Val(V),
    Lit(Lit),
    /// a constant map indexed by a symbolic string key (e.g. `C.perms[P.attr.profileId]`)
    Sym { entries: Vec<(String, Lit)>, key: V },
    /// reading it always errors in CEL (attribute that is never sent)
    Err,
}

/// Why a condition did not translate. `invalid` = the CEL itself is malformed or ill-typed
/// (Cerbos rejects the whole policy at check time); otherwise it is valid CEL outside the
/// Cedar-translatable subset and goes to the `cel` crate fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untranslatable {
    pub reason: String,
    pub invalid: bool,
}

pub struct Env<'a> {
    pub fields: &'a BTreeMap<String, FieldTy>,
    /// the record policy's `constants.local`
    pub constants: &'a Value,
    pub tenant: &'a str,
}

type R<T> = Result<T, Untranslatable>;

fn untr<T>(why: impl Into<String>) -> R<T> {
    Err(Untranslatable { reason: why.into(), invalid: false })
}

fn invalid<T>(why: impl Into<String>) -> R<T> {
    Err(Untranslatable { reason: why.into(), invalid: true })
}

/// `[a, b].contains(x)`, or `false` for an empty set (strict validation rejects `[]`).
fn set_contains(items: &[String], x: &str) -> String {
    if items.is_empty() { "false".into() } else { format!("[{}].contains({x})", items.join(", ")) }
}

pub fn cedar_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn like_pattern(prefix: bool, s: &str, suffix: bool) -> String {
    let mut out = String::from("\"");
    if prefix {
        out.push('*');
    }
    for c in s.chars() {
        match c {
            '*' => out.push_str("\\*"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    if suffix {
        out.push('*');
    }
    out.push('"');
    out
}

/// Cedar `decimal` literal for an f64, if representable exactly in 4 decimal places within
/// the i64 range Cedar decimals use.
pub fn decimal_lit(x: f64) -> Option<String> {
    let scaled = x * 10_000.0;
    if !scaled.is_finite() || scaled.abs() > 9.2e18 || (scaled - scaled.round()).abs() > 1e-6 {
        return None;
    }
    let s = scaled.round() as i64;
    let sign = if s < 0 { "-" } else { "" };
    let a = s.unsigned_abs();
    Some(format!("decimal(\"{sign}{}.{:04}\")", a / 10_000, a % 10_000))
}

fn conj(parts: impl IntoIterator<Item = String>) -> String {
    let v: Vec<String> = parts.into_iter().filter(|p| p != "true").collect();
    if v.iter().any(|p| p == "false") {
        return "false".into();
    }
    match v.len() {
        0 => "true".into(),
        1 => v.into_iter().next().unwrap_or_default(),
        _ => format!("({})", v.join(" && ")),
    }
}

fn disj(a: String, b: String) -> String {
    if a == "true" || b == "true" {
        return "true".into();
    }
    if a == "false" {
        return b;
    }
    if b == "false" {
        return a;
    }
    format!("({a} || {b})")
}

/// Cedar datetime literal for an RFC 3339 timestamp as CEL `timestamp()` accepts it, or None.
pub fn rfc3339_to_cedar(s: &str) -> Option<String> {
    // YYYY-MM-DDThh:mm:ss[.f+](Z|±hh:mm)
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b't') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| r.clone().all(|i| b[i].is_ascii_digit());
    if !(digits(0..4) && digits(5..7) && digits(8..10) && digits(11..13) && digits(14..16) && digits(17..19)) {
        return None;
    }
    let mut i = 19;
    let mut frac = String::new();
    if b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
        frac = s[start..i].to_string();
    }
    let ms = format!("{:0<3}", &frac[..frac.len().min(3)]);
    let rest = &s[i..];
    let offset = if rest == "Z" || rest == "z" {
        "Z".to_string()
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) && &rest[3..4] == ":" {
        format!("{}{}{}", &rest[0..1], &rest[1..3], &rest[4..6])
    } else {
        return None;
    };
    Some(format!("{}T{}.{}{}", &s[0..10], &s[11..19], ms, offset))
}

/// CEL duration string ("24h", "1h30m", "1.5h", "300ms", "-1s") → milliseconds.
pub fn cel_duration_ms(s: &str) -> Option<i64> {
    let (neg, mut rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let mut total_ns: f64 = 0.0;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let num_len = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        let num: f64 = rest[..num_len].parse().ok()?;
        rest = &rest[num_len..];
        let (unit_ns, ulen) = if rest.starts_with("ms") {
            (1e6, 2)
        } else if rest.starts_with("us") {
            (1e3, 2)
        } else if rest.starts_with("ns") {
            (1.0, 2)
        } else if rest.starts_with('h') {
            (3.6e12, 1)
        } else if rest.starts_with('m') {
            (6e10, 1)
        } else if rest.starts_with('s') {
            (1e9, 1)
        } else {
            return None;
        };
        total_ns += num * unit_ns;
        rest = &rest[ulen..];
    }
    let ms = total_ns / 1e6;
    if (ms - ms.round()).abs() > 1e-9 {
        return None; // sub-millisecond: Cedar durations are ms-precision
    }
    Some(if neg { -(ms.round() as i64) } else { ms.round() as i64 })
}

pub struct Translator<'a> {
    env: &'a Env<'a>,
    /// CEL constructs seen, for the inventory
    pub constructs: Vec<String>,
}

impl<'a> Translator<'a> {
    pub fn new(env: &'a Env<'a>) -> Self {
        Self { env, constructs: Vec::new() }
    }

    fn note(&mut self, c: &str) {
        if !self.constructs.iter().any(|x| x == c) {
            self.constructs.push(c.to_string());
        }
    }

    /// Translates a rule condition to the Cedar `when` expression `T(cond)`.
    pub fn translate(&mut self, source: &str) -> R<String> {
        let program = match cel::Program::compile(source) {
            Ok(p) => p,
            Err(e) => return invalid(format!("CEL parse error: {}", e.to_string().lines().next().unwrap_or(""))),
        };
        let root: IdedExpr = program.expression().clone();
        let (t, _f) = self.boolean(&root)?;
        Ok(t)
    }

    fn boolean(&mut self, e: &IdedExpr) -> R<(String, String)> {
        match &e.expr {
            Expr::Literal(LiteralValue::Boolean(b)) => {
                self.note("bool literal");
                let b = *b.inner();
                Ok((b.to_string(), (!b).to_string()))
            }
            Expr::Call(call) => {
                let f = call.func_name.as_str();
                match (f, call.target.as_deref(), call.args.as_slice()) {
                    (operators::LOGICAL_AND, None, [a, b]) => {
                        self.note("&&");
                        let (ta, fa) = self.boolean(a)?;
                        let (tb, fb) = self.boolean(b)?;
                        Ok((conj([ta, tb]), disj(fa, fb)))
                    }
                    (operators::LOGICAL_OR, None, [a, b]) => {
                        self.note("||");
                        let (ta, fa) = self.boolean(a)?;
                        let (tb, fb) = self.boolean(b)?;
                        Ok((disj(ta, tb), conj([fa, fb])))
                    }
                    (operators::LOGICAL_NOT, None, [a]) => {
                        self.note("!");
                        let (ta, fa) = self.boolean(a)?;
                        Ok((fa, ta))
                    }
                    (operators::CONDITIONAL, None, [c, a, b]) => {
                        self.note("?: (ternary)");
                        let (tc, fc) = self.boolean(c)?;
                        let (ta, fa) = self.boolean(a)?;
                        let (tb, fb) = self.boolean(b)?;
                        Ok((
                            disj(conj([tc.clone(), ta]), conj([fc.clone(), tb])),
                            disj(conj([tc, fa]), conj([fc, fb])),
                        ))
                    }
                    (operators::EQUALS, None, [a, b]) => {
                        self.note("==");
                        self.equality(a, b)
                    }
                    (operators::NOT_EQUALS, None, [a, b]) => {
                        self.note("!=");
                        let (t, f) = self.equality(a, b)?;
                        Ok((f, t))
                    }
                    (operators::LESS | operators::LESS_EQUALS | operators::GREATER | operators::GREATER_EQUALS, None, [a, b]) => {
                        self.note("< <= > >=");
                        self.ordering(f, a, b)
                    }
                    (operators::IN, None, [x, coll]) => {
                        self.note("in");
                        self.membership(x, coll)
                    }
                    ("contains" | "startsWith" | "endsWith", Some(target), [arg]) => {
                        self.note(&format!("string.{f}()"));
                        let t = self.value(target)?;
                        let a = self.value(arg)?;
                        match (t, a) {
                            (Tv::Val(v), Tv::Lit(Lit::Str(s))) if v.ty == Ty::Str => {
                                let pat = match f {
                                    "contains" => like_pattern(true, &s, true),
                                    "startsWith" => like_pattern(false, &s, true),
                                    _ => like_pattern(true, &s, false),
                                };
                                let cmp = format!("{} like {pat}", v.cedar);
                                Ok((conj(v.def.iter().cloned().chain([cmp.clone()])), conj(v.def.iter().cloned().chain([format!("!({cmp})")]))))
                            }
                            (Tv::Err, _) | (_, Tv::Err) => Ok(("false".into(), "false".into())),
                            _ => untr(format!("{f}() with a non-literal argument")),
                        }
                    }
                    ("hasIntersection", None, [a, b]) => {
                        self.note("hasIntersection()");
                        match (self.value(a)?, self.value(b)?) {
                            (Tv::Val(v), Tv::Lit(Lit::List(items))) if v.ty == Ty::StrSet => {
                                let strs: Vec<String> = items.iter().filter_map(|l| match l { Lit::Str(s) => Some(cedar_str(s)), _ => None }).collect();
                                if strs.is_empty() {
                                    return Ok(("false".into(), conj(v.def.iter().cloned())));
                                }
                                let cmp = format!("{}.containsAny([{}])", v.cedar, strs.join(", "));
                                Ok((conj(v.def.iter().cloned().chain([cmp.clone()])), conj(v.def.iter().cloned().chain([format!("!({cmp})")]))))
                            }
                            (Tv::Err, _) | (_, Tv::Err) => Ok(("false".into(), "false".into())),
                            _ => untr("hasIntersection() over non-literal lists"),
                        }
                    }
                    _ => {
                        // a bool-typed value in condition position
                        match self.value(e)? {
                            Tv::Val(v) if v.ty == Ty::Bool => {
                                self.note("bool attribute");
                                Ok((conj(v.def.iter().cloned().chain([v.cedar.clone()])), conj(v.def.iter().cloned().chain([format!("!{}", v.cedar)]))))
                            }
                            Tv::Lit(Lit::Bool(b)) => Ok((b.to_string(), (!b).to_string())),
                            Tv::Lit(other) => invalid(format!("non-bool literal {other:?} in a boolean position")),
                            Tv::Err => Ok(("false".into(), "false".into())),
                            _ => Ok(("false".into(), "false".into())),
                        }
                    }
                }
            }
            Expr::Select(sel) if sel.test => {
                self.note("has()");
                Ok(self.has(&sel.operand, &sel.field))
            }
            Expr::Comprehension(_) => {
                self.note("macro (all/exists/exists_one/map/filter)");
                untr("comprehension macro")
            }
            _ => match self.value(e)? {
                Tv::Val(v) if v.ty == Ty::Bool => {
                    self.note("bool attribute");
                    Ok((conj(v.def.iter().cloned().chain([v.cedar.clone()])), conj(v.def.iter().cloned().chain([format!("!{}", v.cedar)]))))
                }
                Tv::Lit(Lit::Bool(b)) => Ok((b.to_string(), (!b).to_string())),
                Tv::Lit(other) => invalid(format!("non-bool literal {other:?} in a boolean position")),
                _ => Ok(("false".into(), "false".into())),
            },
        }
    }

    fn has(&mut self, operand: &IdedExpr, field: &str) -> (String, String) {
        match qualified(operand).as_deref() {
            Some(["R", "attr"]) => {
                if self.env.fields.contains_key(field) {
                    let h = format!("resource has {}", cedar_str(field));
                    (h.clone(), format!("!({h})"))
                } else if field == "tenantId" {
                    ("resource has tenantId".into(), "!(resource has tenantId)".into())
                } else if field == "collectionId" {
                    ("true".into(), "false".into())
                } else {
                    ("false".into(), "true".into())
                }
            }
            Some(["P", "attr"]) => match field {
                "profileId" | "tenantId" | "userId" => ("true".into(), "false".into()),
                "geoCountry" | "groups" | "profileName" => {
                    let h = format!("principal has {}", cedar_str(field));
                    (h.clone(), format!("!({h})"))
                }
                _ => ("false".into(), "true".into()),
            },
            _ => ("false".into(), "false".into()),
        }
    }

    fn equality(&mut self, a: &IdedExpr, b: &IdedExpr) -> R<(String, String)> {
        let va = self.value(a)?;
        let vb = self.value(b)?;
        match (va, vb) {
            (Tv::Err, _) | (_, Tv::Err) => Ok(("false".into(), "false".into())),
            (Tv::Lit(x), Tv::Lit(y)) => {
                let eq = lit_eq(&x, &y);
                Ok((eq.to_string(), (!eq).to_string()))
            }
            (Tv::Val(v), Tv::Lit(l)) | (Tv::Lit(l), Tv::Val(v)) => {
                match coerce(&l, &v.ty) {
                    Coerced::Expr(lit) => {
                        let cmp = format!("{} == {lit}", v.cedar);
                        Ok((conj(v.def.iter().cloned().chain([cmp.clone()])), conj(v.def.iter().cloned().chain([format!("!({cmp})")]))))
                    }
                    // heterogeneous equality: different types are unequal, not an error
                    Coerced::NeverEqual => Ok(("false".into(), conj(v.def.iter().cloned()))),
                    Coerced::Untranslatable(why) => untr(why),
                }
            }
            (Tv::Val(x), Tv::Val(y)) => {
                let defs: Vec<String> = x.def.iter().chain(y.def.iter()).cloned().collect();
                if x.ty == y.ty {
                    let cmp = format!("{} == {}", x.cedar, y.cedar);
                    Ok((conj(defs.iter().cloned().chain([cmp.clone()])), conj(defs.into_iter().chain([format!("!({cmp})")]))))
                } else if matches!((&x.ty, &y.ty), (Ty::Long, Ty::Decimal) | (Ty::Decimal, Ty::Long)) {
                    untr("== between an integer and a decimal attribute")
                } else {
                    Ok(("false".into(), conj(defs)))
                }
            }
            _ => untr("== over a symbolic constant map"),
        }
    }

    fn ordering(&mut self, op: &str, a: &IdedExpr, b: &IdedExpr) -> R<(String, String)> {
        let va = self.value(a)?;
        let vb = self.value(b)?;
        let (x, y) = match (va, vb) {
            (Tv::Err, _) | (_, Tv::Err) => return Ok(("false".into(), "false".into())),
            (Tv::Lit(x), Tv::Lit(y)) => {
                return match lit_cmp(&x, &y) {
                    Some(o) => {
                        let r = apply_ord(op, o);
                        Ok((r.to_string(), (!r).to_string()))
                    }
                    None => Ok(("false".into(), "false".into())),
                };
            }
            (Tv::Val(v), Tv::Lit(l)) => (v.clone(), lit_as_val(&l, &v.ty)?),
            (Tv::Lit(l), Tv::Val(v)) => (lit_as_val(&l, &v.ty)?, v.clone()),
            (Tv::Val(x), Tv::Val(y)) => (x, y),
            _ => return untr("ordering over a symbolic constant map"),
        };
        let defs: Vec<String> = x.def.iter().chain(y.def.iter()).cloned().collect();
        let cmp = match (&x.ty, &y.ty) {
            (Ty::Long, Ty::Long) | (Ty::Datetime, Ty::Datetime) | (Ty::Duration, Ty::Duration) => {
                let o = match op {
                    operators::LESS => "<",
                    operators::LESS_EQUALS => "<=",
                    operators::GREATER => ">",
                    _ => ">=",
                };
                format!("{} {o} {}", x.cedar, y.cedar)
            }
            (Ty::Decimal, Ty::Decimal) => {
                let m = match op {
                    operators::LESS => "lessThan",
                    operators::LESS_EQUALS => "lessThanOrEqual",
                    operators::GREATER => "greaterThan",
                    _ => "greaterThanOrEqual",
                };
                format!("{}.{m}({})", x.cedar, y.cedar)
            }
            (Ty::Str, Ty::Str) => return untr("string ordering (Cedar has no string <)"),
            (Ty::Long, Ty::Decimal) | (Ty::Decimal, Ty::Long) => return untr("ordering between integer and decimal values"),
            // no overload in CEL: the comparison errors
            _ => return Ok(("false".into(), "false".into())),
        };
        Ok((conj(defs.iter().cloned().chain([cmp.clone()])), conj(defs.into_iter().chain([format!("!({cmp})")]))))
    }

    fn membership(&mut self, x: &IdedExpr, coll: &IdedExpr) -> R<(String, String)> {
        let vx = self.value(x)?;
        let vc = self.value(coll)?;
        match (vx, vc) {
            (Tv::Err, _) | (_, Tv::Err) => Ok(("false".into(), "false".into())),
            (Tv::Lit(l), Tv::Lit(Lit::List(items))) => {
                let r = items.iter().any(|i| lit_eq(&l, i));
                Ok((r.to_string(), (!r).to_string()))
            }
            (Tv::Lit(l), Tv::Lit(Lit::Map(entries))) => {
                let r = entries.iter().any(|(k, _)| lit_eq(&l, k));
                Ok((r.to_string(), (!r).to_string()))
            }
            (Tv::Val(v), Tv::Lit(container)) => {
                let items: Vec<Lit> = match container {
                    Lit::List(items) => items,
                    Lit::Map(entries) => entries.into_iter().map(|(k, _)| k).collect(),
                    _ => return Ok(("false".into(), "false".into())),
                };
                let mut lits = Vec::new();
                for i in &items {
                    match coerce(i, &v.ty) {
                        Coerced::Expr(e) => lits.push(e),
                        Coerced::NeverEqual => {}
                        Coerced::Untranslatable(why) => return untr(why),
                    }
                }
                let cmp = set_contains(&lits, &v.cedar);
                Ok((conj(v.def.iter().cloned().chain([cmp.clone()])), conj(v.def.iter().cloned().chain([format!("!({cmp})")]))))
            }
            (Tv::Lit(Lit::Str(s)), Tv::Val(set)) if set.ty == Ty::StrSet => {
                let cmp = format!("{}.contains({})", set.cedar, cedar_str(&s));
                Ok((conj(set.def.iter().cloned().chain([cmp.clone()])), conj(set.def.iter().cloned().chain([format!("!({cmp})")]))))
            }
            (Tv::Val(v), Tv::Val(set)) if set.ty == Ty::StrSet && v.ty == Ty::Str => {
                let defs: Vec<String> = v.def.iter().chain(set.def.iter()).cloned().collect();
                let cmp = format!("{}.contains({})", set.cedar, v.cedar);
                Ok((conj(defs.iter().cloned().chain([cmp.clone()])), conj(defs.into_iter().chain([format!("!({cmp})")]))))
            }
            // `key in C.map` with a symbolic key is folded by value(); here: lit in Sym(list values)
            (Tv::Lit(l), Tv::Sym { entries, key }) => {
                let mut yes = Vec::new();
                let mut no = Vec::new();
                for (k, val) in &entries {
                    match val {
                        Lit::List(items) => {
                            if items.iter().any(|i| lit_eq(&l, i)) {
                                yes.push(cedar_str(k));
                            } else {
                                no.push(cedar_str(k));
                            }
                        }
                        Lit::Map(m) => {
                            if m.iter().any(|(mk, _)| lit_eq(&l, mk)) {
                                yes.push(cedar_str(k));
                            } else {
                                no.push(cedar_str(k));
                            }
                        }
                        _ => {}
                    }
                }
                let t = set_contains(&yes, &key.cedar);
                let f = set_contains(&no, &key.cedar);
                Ok((conj(key.def.iter().cloned().chain([t])), conj(key.def.iter().cloned().chain([f]))))
            }
            _ => untr("membership shape"),
        }
    }

    fn value(&mut self, e: &IdedExpr) -> R<Tv> {
        match &e.expr {
            Expr::Literal(l) => Ok(Tv::Lit(match l {
                LiteralValue::Boolean(b) => Lit::Bool(*b.inner()),
                LiteralValue::Int(i) => Lit::Int(*i.inner()),
                LiteralValue::UInt(u) => match i64::try_from(*u.inner()) {
                    Ok(i) => Lit::Int(i),
                    Err(_) => return untr("uint literal beyond i64"),
                },
                LiteralValue::Double(d) => Lit::Double(*d.inner()),
                LiteralValue::String(s) => Lit::Str(s.inner().to_string()),
                LiteralValue::Null => Lit::Null,
                LiteralValue::Bytes(_) => return untr("bytes literal"),
            })),
            Expr::List(list) => {
                self.note("list literal");
                let mut items = Vec::new();
                for el in &list.elements {
                    match self.value(el)? {
                        Tv::Lit(l) => items.push(l),
                        _ => return untr("list literal with non-literal elements"),
                    }
                }
                Ok(Tv::Lit(Lit::List(items)))
            }
            Expr::Map(map) => {
                self.note("map literal");
                let mut entries = Vec::new();
                for entry in &map.entries {
                    match &entry.expr {
                        cel::common::ast::EntryExpr::MapEntry(me) => {
                            let k = self.value(&me.key)?;
                            let v = self.value(&me.value)?;
                            match (k, v) {
                                (Tv::Lit(k), Tv::Lit(v)) => entries.push((k, v)),
                                _ => return untr("map literal with non-literal entries"),
                            }
                        }
                        _ => return untr("struct literal"),
                    }
                }
                Ok(Tv::Lit(Lit::Map(entries)))
            }
            Expr::Select(sel) if !sel.test => self.select(e, sel),
            Expr::Ident(name) => untr(format!("bare identifier {name}")),
            Expr::Call(call) => self.call(call),
            Expr::Comprehension(_) => {
                self.note("macro (all/exists/exists_one/map/filter)");
                untr("comprehension macro")
            }
            _ => untr("expression kind"),
        }
    }

    fn select(&mut self, whole: &IdedExpr, sel: &cel::common::ast::SelectExpr) -> R<Tv> {
        if let Some(path) = qualified(whole) {
            match path.as_slice() {
                ["R", "attr", f] => {
                    self.note("R.attr.<field>");
                    let f = *f;
                    if f == "collectionId" {
                        return Ok(Tv::Val(V { cedar: "resource.collectionId".into(), def: vec![], ty: Ty::Str }));
                    }
                    if f == "tenantId" {
                        return Ok(Tv::Val(V { cedar: "resource.tenantId".into(), def: vec!["resource has tenantId".into()], ty: Ty::Str }));
                    }
                    return Ok(match self.env.fields.get(f) {
                        Some(ty) => {
                            let ty = match ty {
                                FieldTy::Str | FieldTy::DateTimeStr => Ty::Str,
                                FieldTy::Bool => Ty::Bool,
                                FieldTy::Long => Ty::Long,
                                FieldTy::Decimal => Ty::Decimal,
                            };
                            Tv::Val(V { cedar: format!("resource[{}]", cedar_str(f)), def: vec![format!("resource has {}", cedar_str(f))], ty })
                        }
                        None => Tv::Err,
                    });
                }
                ["R", "id"] => {
                    self.note("R.id");
                    return Ok(Tv::Val(V { cedar: "resource[\"$id\"]".into(), def: vec![], ty: Ty::Str }));
                }
                ["R", "kind"] => return Ok(Tv::Lit(Lit::Str("record".into()))),
                ["R", "scope"] => return Ok(Tv::Lit(Lit::Str(self.env.tenant.into()))),
                ["P", "id"] => {
                    self.note("P.id");
                    return Ok(Tv::Val(V { cedar: "principal.email".into(), def: vec![], ty: Ty::Str }));
                }
                ["P", "roles"] => return Ok(Tv::Lit(Lit::List(vec![Lit::Str("user".into())]))),
                ["P", "attr", a] => {
                    self.note(&format!("P.attr.{a}"));
                    return Ok(match *a {
                        "profileId" | "tenantId" | "userId" => Tv::Val(V { cedar: format!("principal.{a}"), def: vec![], ty: Ty::Str }),
                        "geoCountry" | "profileName" => Tv::Val(V { cedar: format!("principal.{a}"), def: vec![format!("principal has {a}")], ty: Ty::Str }),
                        "groups" => Tv::Val(V { cedar: "principal.groups".into(), def: vec!["principal has groups".into()], ty: Ty::StrSet }),
                        _ => Tv::Err,
                    });
                }
                ["C", rest @ ..] if !rest.is_empty() => {
                    self.note("C.<constant>");
                    let mut v = self.env.constants.clone();
                    for seg in rest {
                        v = v.get(*seg).cloned().unwrap_or(Value::Null);
                    }
                    return Ok(match json_lit(&v) {
                        Some(l) => Tv::Lit(l),
                        None => Tv::Err,
                    });
                }
                _ => {}
            }
        }
        // select on a computed value (e.g. C.perms[key].read)
        match self.value(&sel.operand)? {
            Tv::Lit(Lit::Map(entries)) => Ok(entries
                .into_iter()
                .find(|(k, _)| matches!(k, Lit::Str(s) if *s == sel.field))
                .map(|(_, v)| Tv::Lit(v))
                .unwrap_or(Tv::Err)),
            Tv::Sym { entries, key } => {
                let mapped = entries
                    .into_iter()
                    .filter_map(|(k, v)| match v {
                        Lit::Map(m) => m.into_iter().find(|(mk, _)| matches!(mk, Lit::Str(s) if *s == sel.field)).map(|(_, mv)| (k, mv)),
                        _ => None,
                    })
                    .collect();
                Ok(Tv::Sym { entries: mapped, key })
            }
            Tv::Err => Ok(Tv::Err),
            _ => untr("field selection on a computed value"),
        }
    }

    fn call(&mut self, call: &cel::common::ast::CallExpr) -> R<Tv> {
        let f = call.func_name.as_str();
        match (f, call.target.as_deref(), call.args.as_slice()) {
            (operators::INDEX, None, [m, k]) => {
                self.note("index [ ]");
                let vm = self.value(m)?;
                let vk = self.value(k)?;
                match (vm, vk) {
                    (Tv::Lit(Lit::Map(entries)), Tv::Lit(key)) => Ok(entries.into_iter().find(|(ek, _)| lit_eq(ek, &key)).map(|(_, v)| Tv::Lit(v)).unwrap_or(Tv::Err)),
                    (Tv::Lit(Lit::Map(entries)), Tv::Val(key)) if key.ty == Ty::Str => {
                        let entries = entries.into_iter().filter_map(|(k, v)| match k { Lit::Str(s) => Some((s, v)), _ => None }).collect();
                        Ok(Tv::Sym { entries, key })
                    }
                    (Tv::Err, _) | (_, Tv::Err) => Ok(Tv::Err),
                    _ => untr("index into a non-constant value"),
                }
            }
            ("double", None, [x]) => {
                self.note("double()");
                match self.value(x)? {
                    Tv::Val(v) if v.ty == Ty::Decimal => Ok(Tv::Val(v)),
                    Tv::Lit(Lit::Double(d)) => Ok(Tv::Lit(Lit::Double(d))),
                    Tv::Lit(Lit::Int(i)) => Ok(Tv::Lit(Lit::Double(i as f64))),
                    Tv::Err => Ok(Tv::Err),
                    Tv::Val(v) if v.ty == Ty::Str => untr("double() of a string attribute (CEL parses it)"),
                    _ => untr("double() of a non-decimal value"),
                }
            }
            ("int", None, [x]) => {
                self.note("int()");
                match self.value(x)? {
                    Tv::Val(v) if v.ty == Ty::Long => Ok(Tv::Val(v)),
                    Tv::Lit(Lit::Int(i)) => Ok(Tv::Lit(Lit::Int(i))),
                    Tv::Lit(Lit::Double(d)) if d.is_finite() => Ok(Tv::Lit(Lit::Int(d.trunc() as i64))),
                    Tv::Err => Ok(Tv::Err),
                    _ => untr("int() of a non-integer value"),
                }
            }
            ("timestamp", None, [x]) => {
                self.note("timestamp()");
                match self.value(x)? {
                    Tv::Lit(Lit::Str(s)) => Ok(match rfc3339_to_cedar(&s) {
                        Some(c) => Tv::Val(V { cedar: format!("datetime({})", cedar_str(&c)), def: vec![], ty: Ty::Datetime }),
                        None => Tv::Err,
                    }),
                    Tv::Val(v) if v.ty == Ty::Str => {
                        // only a DATETIME field has the datetime shadow
                        let name = v.cedar.strip_prefix("resource[").and_then(|s| s.strip_suffix(']')).map(|s| s.trim_matches('"').to_string());
                        match name {
                            Some(n) if self.env.fields.get(&n) == Some(&FieldTy::DateTimeStr) => {
                                let shadow = cedar_str(&format!("{n}@ts"));
                                Ok(Tv::Val(V { cedar: format!("resource[{shadow}]"), def: vec![format!("resource has {shadow}")], ty: Ty::Datetime }))
                            }
                            _ => untr("timestamp() of a non-DATETIME attribute"),
                        }
                    }
                    Tv::Err => Ok(Tv::Err),
                    _ => untr("timestamp() of a computed value"),
                }
            }
            ("duration", None, [x]) => {
                self.note("duration()");
                match self.value(x)? {
                    Tv::Lit(Lit::Str(s)) => match cel_duration_ms(&s) {
                        Some(ms) => Ok(Tv::Val(V { cedar: format!("duration(\"{ms}ms\")"), def: vec![], ty: Ty::Duration })),
                        None => untr("duration literal beyond ms precision"),
                    },
                    _ => untr("duration() of a non-literal"),
                }
            }
            ("now", None, []) => {
                self.note("now()");
                Ok(Tv::Val(V { cedar: "context.now".into(), def: vec![], ty: Ty::Datetime }))
            }
            (operators::SUBSTRACT | operators::ADD | operators::MULTIPLY, None, [a, b]) => {
                self.note("arithmetic + - *");
                let va = self.value(a)?;
                let vb = self.value(b)?;
                let (x, y) = match (va, vb) {
                    (Tv::Err, _) | (_, Tv::Err) => return Ok(Tv::Err),
                    (Tv::Val(x), Tv::Val(y)) => (x, y),
                    (Tv::Val(x), Tv::Lit(Lit::Int(i))) => (x, V { cedar: i.to_string(), def: vec![], ty: Ty::Long }),
                    (Tv::Lit(Lit::Int(i)), Tv::Val(y)) => (V { cedar: i.to_string(), def: vec![], ty: Ty::Long }, y),
                    _ => return untr("arithmetic shape"),
                };
                let def: Vec<String> = x.def.iter().chain(y.def.iter()).cloned().collect();
                match (f, &x.ty, &y.ty) {
                    (_, Ty::Long, Ty::Long) => {
                        let o = match f { operators::ADD => "+", operators::SUBSTRACT => "-", _ => "*" };
                        Ok(Tv::Val(V { cedar: format!("({} {o} {})", x.cedar, y.cedar), def, ty: Ty::Long }))
                    }
                    (operators::SUBSTRACT, Ty::Datetime, Ty::Datetime) => Ok(Tv::Val(V { cedar: format!("{}.durationSince({})", x.cedar, y.cedar), def, ty: Ty::Duration })),
                    (_, Ty::Str, Ty::Str) => untr("string concatenation"),
                    _ => untr("arithmetic on non-integer values"),
                }
            }
            (operators::DIVIDE | operators::MODULO, _, _) => {
                self.note("arithmetic / %");
                untr("division/modulo (Cedar has neither)")
            }
            ("size", _, _) => {
                self.note("size()");
                untr("size() (Cedar has no string/collection length)")
            }
            ("matches", _, _) => {
                self.note("matches() (regex)");
                untr("regular expression")
            }
            (name, Some(_), _) => {
                self.note(&format!("method .{name}()"));
                untr(format!("method {name}()"))
            }
            (name, None, _) => {
                self.note(&format!("function {name}()"));
                untr(format!("function {name}()"))
            }
        }
    }
}

enum Coerced {
    Expr(String),
    NeverEqual,
    Untranslatable(String),
}

fn coerce(l: &Lit, ty: &Ty) -> Coerced {
    match (l, ty) {
        (Lit::Str(s), Ty::Str) => Coerced::Expr(cedar_str(s)),
        (Lit::Bool(b), Ty::Bool) => Coerced::Expr(b.to_string()),
        (Lit::Int(i), Ty::Long) => Coerced::Expr(i.to_string()),
        (Lit::Double(d), Ty::Long) => {
            if d.fract() == 0.0 && d.abs() < 9.0e18 {
                Coerced::Expr((*d as i64).to_string())
            } else {
                Coerced::NeverEqual
            }
        }
        (Lit::Int(i), Ty::Decimal) => match decimal_lit(*i as f64) {
            Some(d) => Coerced::Expr(d),
            None => Coerced::Untranslatable("integer literal outside the decimal range".into()),
        },
        (Lit::Double(d), Ty::Decimal) => match decimal_lit(*d) {
            Some(d) => Coerced::Expr(d),
            None => Coerced::Untranslatable("number literal beyond 4 decimal places".into()),
        },
        (Lit::Str(s), Ty::Datetime) => match rfc3339_to_cedar(s) {
            Some(_) => Coerced::NeverEqual,
            None => Coerced::NeverEqual,
        },
        _ => Coerced::NeverEqual,
    }
}

fn lit_as_val(l: &Lit, ty: &Ty) -> R<V> {
    match coerce(l, ty) {
        Coerced::Expr(e) => Ok(V { cedar: e, def: vec![], ty: ty.clone() }),
        Coerced::NeverEqual => {
            // ordering across incompatible types: CEL has no overload, the comparison errors
            Ok(V { cedar: "false".into(), def: vec!["false".into()], ty: ty.clone() })
        }
        Coerced::Untranslatable(why) => untr(why),
    }
}

fn lit_eq(a: &Lit, b: &Lit) -> bool {
    match (a, b) {
        (Lit::Str(x), Lit::Str(y)) => x == y,
        (Lit::Bool(x), Lit::Bool(y)) => x == y,
        (Lit::Int(x), Lit::Int(y)) => x == y,
        (Lit::Double(x), Lit::Double(y)) => x == y,
        (Lit::Int(x), Lit::Double(y)) | (Lit::Double(y), Lit::Int(x)) => (*x as f64) == *y,
        (Lit::Null, Lit::Null) => true,
        (Lit::List(x), Lit::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| lit_eq(a, b)),
        _ => false,
    }
}

fn lit_cmp(a: &Lit, b: &Lit) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Lit::Str(x), Lit::Str(y)) => Some(x.cmp(y)),
        (Lit::Int(x), Lit::Int(y)) => Some(x.cmp(y)),
        (Lit::Double(x), Lit::Double(y)) => x.partial_cmp(y),
        (Lit::Int(x), Lit::Double(y)) => (*x as f64).partial_cmp(y),
        (Lit::Double(x), Lit::Int(y)) => x.partial_cmp(&(*y as f64)),
        _ => None,
    }
}

fn apply_ord(op: &str, o: std::cmp::Ordering) -> bool {
    use std::cmp::Ordering::*;
    match op {
        operators::LESS => o == Less,
        operators::LESS_EQUALS => o != Greater,
        operators::GREATER => o == Greater,
        _ => o != Less,
    }
}

fn json_lit(v: &Value) -> Option<Lit> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => Lit::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Lit::Int(i),
            None => Lit::Double(n.as_f64()?),
        },
        Value::String(s) => Lit::Str(s.clone()),
        Value::Array(a) => Lit::List(a.iter().filter_map(json_lit).collect()),
        Value::Object(o) => Lit::Map(o.iter().filter_map(|(k, v)| json_lit(v).map(|l| (Lit::Str(k.clone()), l))).collect()),
    })
}

fn qualified(e: &IdedExpr) -> Option<Vec<&str>> {
    let mut segs = Vec::new();
    let mut cur = e;
    loop {
        match &cur.expr {
            Expr::Ident(name) => {
                segs.push(name.as_str());
                segs.reverse();
                return Some(segs);
            }
            Expr::Select(s) if !s.test => {
                segs.push(s.field.as_str());
                cur = &s.operand;
            }
            _ => return None,
        }
    }
}

/// Every CEL construct an expression uses (for the inventory), even when untranslatable.
pub fn constructs(source: &str) -> Vec<String> {
    let fields = BTreeMap::new();
    let constants = Value::Null;
    let env = Env { fields: &fields, constants: &constants, tenant: "" };
    let mut t = Translator::new(&env);
    let _ = t.translate(source);
    t.constructs
}

/// The reference generator emits `R.attr.collectionId == "<c>" && <cel>` without parentheses.
/// `&&` binds tighter than `||` and `?:`, so a condition whose top-level operator is one of
/// those is not confined to its collection: `guard && a || b` matches `b` in every collection.
pub fn escapes_collection_guard(source: &str) -> bool {
    match cel::Program::compile(source) {
        Ok(p) => matches!(&p.expression().expr, Expr::Call(c)
            if c.target.is_none() && (c.func_name == operators::LOGICAL_OR || c.func_name == operators::CONDITIONAL)),
        Err(_) => false,
    }
}
