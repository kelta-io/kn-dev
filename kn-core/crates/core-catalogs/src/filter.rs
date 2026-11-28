//! Filter operators (spec p1/08 R13, R14, R14a): their names and aliases, and which storage
//! types each applies to. The matrix is per storage type, a closed set; a field type gets its
//! row through its storage type (spec p1/03 field-type catalog).

use crate::{Codec, StorageType};

/// A filter operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Operator {
    /// `eq`: equal.
    Eq,
    /// `neq`: not equal; never matches a null value.
    Neq,
    /// `gt`.
    Gt,
    /// `gte`.
    Gte,
    /// `lt`.
    Lt,
    /// `lte`.
    Lte,
    /// `isnull`: `true` matches null, `false` non-null.
    IsNull,
    /// `contains`: case-sensitive substring.
    Contains,
    /// Exact array overlap.
    ContainsAny,
    /// Every operand is an array element.
    ContainsAll,
    /// `starts`: case-sensitive prefix.
    Starts,
    /// `ends`: case-sensitive suffix.
    Ends,
    /// `icontains`.
    IContains,
    /// `istarts`.
    IStarts,
    /// `iends`.
    IEnds,
    /// `ieq`: case-insensitive equality.
    IEq,
    /// `in`: any listed value.
    In,
}

/// The operators in the order today's messages list them (R16).
pub const ACCEPTED: &str = "eq, neq, gt, lt, gte, lte, isnull, contains, starts, ends, icontains, istarts, iends, ieq, in, containsAny, containsAll";

/// What an operator does to its field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// `eq`, `neq`, `in`, `isnull`: every type.
    Equality,
    /// `gt`, `gte`, `lt`, `lte`: numbers, dates, times and text.
    Ordering,
    /// The substring and case-insensitive operators: text, picklists and `JSON` text.
    Text,
}

impl Operator {
    /// Every operator.
    pub const ALL: [Operator; 17] = [
        Operator::Eq,
        Operator::Neq,
        Operator::Gt,
        Operator::Gte,
        Operator::Lt,
        Operator::Lte,
        Operator::IsNull,
        Operator::Contains,
        Operator::Starts,
        Operator::Ends,
        Operator::IContains,
        Operator::IStarts,
        Operator::IEnds,
        Operator::IEq,
        Operator::In,
        Operator::ContainsAny,
        Operator::ContainsAll,
    ];

    /// The operator a filter names: a short form or one of today's long-form aliases, in any
    /// case (R13).
    pub fn parse(name: &str) -> Option<Self> {
        let op = match name.to_ascii_lowercase().as_str() {
            "eq" | "equals" => Operator::Eq,
            "neq" | "not_equals" => Operator::Neq,
            "gt" | "greater_than" => Operator::Gt,
            "gte" | "greater_than_or_equal" => Operator::Gte,
            "lt" | "less_than" => Operator::Lt,
            "lte" | "less_than_or_equal" => Operator::Lte,
            "isnull" => Operator::IsNull,
            "contains" => Operator::Contains,
            "containsany" => Operator::ContainsAny,
            "containsall" => Operator::ContainsAll,
            "starts" | "starts_with" => Operator::Starts,
            "ends" | "ends_with" => Operator::Ends,
            "icontains" => Operator::IContains,
            "istarts" => Operator::IStarts,
            "iends" => Operator::IEnds,
            "ieq" => Operator::IEq,
            "in" | "any" => Operator::In,
            _ => return None,
        };
        Some(op)
    }

    /// The short form.
    pub fn as_str(self) -> &'static str {
        match self {
            Operator::Eq => "eq",
            Operator::Neq => "neq",
            Operator::Gt => "gt",
            Operator::Gte => "gte",
            Operator::Lt => "lt",
            Operator::Lte => "lte",
            Operator::IsNull => "isnull",
            Operator::Contains => "contains",
            Operator::ContainsAny => "containsAny",
            Operator::ContainsAll => "containsAll",
            Operator::Starts => "starts",
            Operator::Ends => "ends",
            Operator::IContains => "icontains",
            Operator::IStarts => "istarts",
            Operator::IEnds => "iends",
            Operator::IEq => "ieq",
            Operator::In => "in",
        }
    }

    /// Its family.
    pub fn family(self) -> Family {
        match self {
            Operator::Eq | Operator::Neq | Operator::In | Operator::IsNull => Family::Equality,
            Operator::Gt | Operator::Gte | Operator::Lt | Operator::Lte => Family::Ordering,
            Operator::ContainsAny
            | Operator::ContainsAll
            | Operator::Contains
            | Operator::Starts
            | Operator::Ends
            | Operator::IContains
            | Operator::IStarts
            | Operator::IEnds
            | Operator::IEq => Family::Text,
        }
    }

    /// One matrix drives grammar, collection metadata, controls and SDK consumers.
    pub fn applies_to_column(self, storage: StorageType, many: bool) -> bool {
        if many {
            return matches!(storage, StorageType::String | StorageType::Text)
                && matches!(
                    self,
                    Self::Eq | Self::Neq | Self::IsNull | Self::Contains | Self::ContainsAny | Self::ContainsAll
                );
        }
        self.applies_to(storage)
    }

    /// Whether it filters a field whose type has `storage`, `many` and `codec`: the codec's rule
    /// when there is one (kn-dev spec ops/ui-portability Q2), else [`Self::applies_to_column`].
    pub fn applies_to_field(self, storage: StorageType, many: bool, codec: Option<Codec>) -> bool {
        match codec {
            Some(codec) => codec.filters(self),
            None => self.applies_to_column(storage, many),
        }
    }

    /// Wire operand shape generated for client controls.
    pub fn operand(self, many: bool) -> &'static str {
        match self {
            Self::IsNull => "boolean",
            Self::Eq | Self::Neq | Self::ContainsAny | Self::ContainsAll if many => "string-array",
            Self::Contains if many => "string",
            Self::In => "values",
            _ => "value",
        }
    }

    /// Whether it applies to a field of `storage` (R14a). `id` is a `Uuid`.
    pub fn applies_to(self, storage: StorageType) -> bool {
        use StorageType as S;
        if matches!(self, Self::ContainsAny | Self::ContainsAll) {
            return false;
        }
        match self.family() {
            // Vector and bytes have no Phase 1 field type and no comparison: only isnull.
            Family::Equality => self == Operator::IsNull || !matches!(storage, S::Vector | S::Bytes),
            Family::Ordering => matches!(
                storage,
                S::Integer | S::Float | S::Decimal | S::Date | S::Datetime | S::String | S::Text
            ),
            Family::Text => matches!(storage, S::String | S::Text | S::Json),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R13: short forms and long-form aliases, in any case; the accepted list names them all.
    #[test]
    fn names_and_aliases() {
        for op in Operator::ALL {
            assert_eq!(Operator::parse(op.as_str()), Some(op));
            assert_eq!(Operator::parse(&op.as_str().to_uppercase()), Some(op));
            assert!(ACCEPTED.split(", ").any(|n| n == op.as_str()), "{op:?} is listed");
        }
        for (alias, op) in [
            ("equals", Operator::Eq),
            ("NOT_EQUALS", Operator::Neq),
            ("greater_than", Operator::Gt),
            ("greater_than_or_equal", Operator::Gte),
            ("less_than", Operator::Lt),
            ("Less_Than_Or_Equal", Operator::Lte),
            ("starts_with", Operator::Starts),
            ("ends_with", Operator::Ends),
            ("any", Operator::In),
        ] {
            assert_eq!(Operator::parse(alias), Some(op), "{alias}");
        }
        assert_eq!(Operator::parse("like"), None);
        assert_eq!(ACCEPTED.split(", ").count(), Operator::ALL.len());
    }
}
