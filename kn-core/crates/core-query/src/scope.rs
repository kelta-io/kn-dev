//! A caller's read scope on a collection (spec p2/02 → Terms): what the list path's read
//! decision admits. Every read path applies it: the list adds its conditions to the query's
//! filters, a `GET` and a re-read add them to the id lookup, and the realtime check evaluates
//! them in memory on an event's images ([`crate::eval`]).

use crate::grammar::Condition;

/// What a caller may read of one collection, once the access stage admitted the read.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ReadScope {
    /// Every record.
    #[default]
    All,
    /// The records matching every condition (ANDed, as the list grammar's filters are): an
    /// access hook narrowed the read.
    Rows(Vec<Condition>),
}

impl ReadScope {
    /// The conditions a read adds to its own: none for [`ReadScope::All`].
    pub fn conditions(&self) -> &[Condition] {
        match self {
            ReadScope::All => &[],
            ReadScope::Rows(conditions) => conditions,
        }
    }

    /// `true` for [`ReadScope::All`].
    pub fn is_all(&self) -> bool {
        matches!(self, ReadScope::All)
    }
}
