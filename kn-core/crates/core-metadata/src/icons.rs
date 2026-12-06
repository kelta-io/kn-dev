//! Icon names on metadata (kn-dev spec p8/14 R3, R4, C1). The one list of valid names is
//! kn-protocol `ui/icons/icon-names.json`, read by `core_views::icons` (kn-ui-core reads the same
//! function). Every member a config type's generated schema marks `x-kn-icon` (a field's `icon`
//! key, or the kn-protocol schema a JSON field embeds) is checked on every write by
//! [`IconCheck`], a validator of each config type that declares one, and by a config plan
//! (core-authz `config_plan`), with [`problems`].

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use core_model::{Collection, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::config::{self, ConfigTypes};
use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::schema::{Annotation, Found};
use crate::store::{Record, Tx};

pub use core_views::icons::{MAX_LENGTH, is_valid, is_well_formed};

/// The hook name in the binding snapshot.
pub const NAME: &str = "icon-check";

/// The field error code of an icon name that is not of the set (R4).
pub const ICON_UNKNOWN: &str = "iconUnknown";

/// The `iconUnknown` error of `name` at `field` (relative to `/data/attributes/`).
pub fn unknown(field: &str, name: &str) -> FieldError {
    let mut meta = Map::new();
    meta.insert("icon".into(), json!(name));
    FieldError::new(
        field,
        ICON_UNKNOWN,
        crate::messages::render(ICON_UNKNOWN, &[("value", name)]),
    )
    .with_meta(meta)
}

/// The `iconUnknown` errors of the walker's annotations `found` (pointers into the item). A
/// name that `before` (the stored item, on an update) holds at the same pointer is not judged
/// again: a write is refused only for the names it brings.
pub fn problems(found: &[Found], before: Option<&Value>) -> Vec<FieldError> {
    found
        .iter()
        .filter_map(|f| match &f.annotation {
            Annotation::Icon(name) if !is_valid(name) => Some((f.path.as_str(), name.as_str())),
            _ => None,
        })
        .filter(|(path, name)| before.and_then(|stored| stored.pointer(path)).and_then(Value::as_str) != Some(*name))
        .map(|(path, name)| unknown(path.trim_start_matches('/'), name))
        .collect()
}

/// The `iconUnknown` errors of `item` of config type `kind` (a record or an item form), against
/// `stored`, the same item as stored (an update or a plan's change): [`problems`] of its walk.
pub fn item_problems(
    types: &ConfigTypes,
    kind: &str,
    item: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
) -> Vec<FieldError> {
    let source = |_: &crate::schema::Ref, _: &str, _: &str| None;
    let found = config::walk(types, kind, item, &source);
    let stored = stored.map(|stored| Value::Object(stored.clone()));
    problems(&found, stored.as_ref())
}

/// The root attributes of each config type of `registry` that hold an icon member.
pub fn icon_attributes(registry: &SystemCollectionRegistry) -> BTreeMap<String, Vec<String>> {
    registry
        .collections()
        .iter()
        .filter(|c| crate::schema::is_config_type(c))
        .filter_map(|c| {
            let attributes =
                crate::schema::icon_attributes(&crate::schema::config_type_schema(c, config::CORE_PACKAGE));
            (!attributes.is_empty()).then(|| (c.name().to_owned(), attributes))
        })
        .collect()
}

/// The write check of R4: a validator of every config type whose schema marks an icon member.
#[derive(Default)]
pub struct IconCheck {
    types: OnceLock<Arc<ConfigTypes>>,
    attributes: OnceLock<BTreeMap<String, Vec<String>>>,
}

impl std::fmt::Debug for IconCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconCheck").finish_non_exhaustive()
    }
}

impl IconCheck {
    /// A check with nothing bound yet.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Binds the check as a validator of every config type of `registry` that marks an icon member.
    pub fn bind_validators(
        self: &Arc<Self>,
        builder: HooksBuilder,
        registry: &SystemCollectionRegistry,
    ) -> HooksBuilder {
        let attributes = self.attributes.get_or_init(|| icon_attributes(registry));
        attributes
            .keys()
            .fold(builder, |b, name| b.validator(name, NAME, self.clone()))
    }

    fn types(&self, context: &HookContext<'_>) -> Arc<ConfigTypes> {
        self.types
            .get_or_init(|| Arc::new(ConfigTypes::new(context.pipeline.registry_arc())))
            .clone()
    }
}

impl ValidatorHook for IconCheck {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let types = self.types(&context);
            Ok(item_problems(&types, context.collection.name(), after, before))
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update compares each written icon member with the stored one.
        self.attributes
            .get()
            .and_then(|attributes| attributes.get(collection.name()))
            .into_iter()
            .flatten()
            .map(|attribute| StoredRead::new(Trigger::Field(attribute.clone()), collection.name(), attribute))
            .collect()
    }
}

#[cfg(test)]
mod tests;
