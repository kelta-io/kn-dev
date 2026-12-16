//! The closed column type list (kn-dev spec p10/17 R4): each storage type maps to one, and a type
//! the catalog adds later is refused until this list grows (the failure is closed).

use core_catalogs::storage::StorageType;
use kn_db::ColumnType;

/// Why a field has no analytics column type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// bytes, vector, a many-valued array, float or money: no type in the list.
    NoType,
    /// JSON, which needs `allowJson` (R4, R9).
    JsonNeedsOptIn,
}

/// The facts of a field's storage the mapping reads.
#[derive(Clone, Copy, Debug)]
pub struct StorageFacts {
    /// The storage type.
    pub storage: StorageType,
    /// A many-valued field (an array column).
    pub many: bool,
    /// `numeric` precision.
    pub precision: u8,
    /// `numeric` scale.
    pub scale: u8,
}

/// The column type of a field (R4), or why it has none.
pub fn column_type(facts: StorageFacts, allow_json: bool) -> Result<ColumnType, Unsupported> {
    if facts.many {
        return Err(Unsupported::NoType);
    }
    match facts.storage {
        StorageType::String | StorageType::Text => Ok(ColumnType::Text),
        StorageType::Integer => Ok(ColumnType::BigInt),
        StorageType::Decimal => ColumnType::numeric(facts.precision, facts.scale).map_err(|_| Unsupported::NoType),
        StorageType::Boolean => Ok(ColumnType::Boolean),
        StorageType::Date => Ok(ColumnType::Date),
        StorageType::Datetime => Ok(ColumnType::Timestamptz),
        StorageType::Uuid | StorageType::Reference => Ok(ColumnType::Uuid),
        StorageType::Json if allow_json => Ok(ColumnType::Jsonb),
        StorageType::Json => Err(Unsupported::JsonNeedsOptIn),
        StorageType::Float | StorageType::Vector | StorageType::Bytes | StorageType::Money => Err(Unsupported::NoType),
    }
}

/// The name of a type in `_columns.data_type`.
pub fn type_name(ty: ColumnType) -> String {
    ty.sql().into_owned()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn facts(storage: StorageType) -> StorageFacts {
        StorageFacts {
            storage,
            many: false,
            precision: 18,
            scale: 4,
        }
    }

    /// Spec p10/17 R4: the mapping is closed; every storage type has an answer, and the ones the
    /// list lacks are refused.
    #[test]
    fn mapping_is_closed() {
        let mapped: Vec<(StorageType, Result<String, Unsupported>)> = StorageType::ALL
            .iter()
            .map(|s| (*s, column_type(facts(*s), false).map(type_name)))
            .collect();
        for (storage, answer) in &mapped {
            match storage {
                StorageType::String | StorageType::Text => assert_eq!(answer.as_deref(), Ok("text")),
                StorageType::Integer => assert_eq!(answer.as_deref(), Ok("bigint")),
                StorageType::Decimal => assert_eq!(answer.as_deref(), Ok("numeric(18,4)")),
                StorageType::Boolean => assert_eq!(answer.as_deref(), Ok("boolean")),
                StorageType::Date => assert_eq!(answer.as_deref(), Ok("date")),
                StorageType::Datetime => assert_eq!(answer.as_deref(), Ok("timestamp with time zone")),
                StorageType::Uuid | StorageType::Reference => assert_eq!(answer.as_deref(), Ok("uuid")),
                StorageType::Json => assert_eq!(answer, &Err(Unsupported::JsonNeedsOptIn)),
                StorageType::Float | StorageType::Vector | StorageType::Bytes | StorageType::Money => {
                    assert_eq!(answer, &Err(Unsupported::NoType), "{storage:?}");
                }
            }
        }
        assert_eq!(column_type(facts(StorageType::Json), true), Ok(ColumnType::Jsonb));
        let many = StorageFacts {
            many: true,
            ..facts(StorageType::String)
        };
        assert_eq!(column_type(many, false), Err(Unsupported::NoType));
    }
}
