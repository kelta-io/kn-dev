//! Held service grants follow the catalog (kn-dev spec p4/03 C9): a `servicePrincipal` profile's
//! grant compiles only while the grantable rule admits it. The rule reads the compiled catalog and
//! definitions, so a catalog or definition change that makes a held grant ungrantable withdraws it
//! at the next compile on every pod (rule 3), with no write. The compile counts each grant it
//! withholds (`kn_module_grants_withheld_total`).
//!
//! The rule (the same one core-modules' plan checks, `core_modules::installs::grants::check`): a
//! system permission is grantable unless its catalog entry sets `serviceGrantable: false`, a system
//! collection's `writePermission` names it, or its `dataActions` holds `create`, `edit` or
//! `delete`. On a system collection, an object grant keeps `read` only.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use opentelemetry::metrics::Counter;
use uuid::Uuid;

use crate::access::{Action, CatalogEntry};
use crate::compiler::{CollectionInput, ProfileInput};

/// What a service profile may hold in this compile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grantable {
    /// System permissions no service profile holds.
    pub not_grantable: BTreeSet<String>,
    /// System collections: an object grant on one keeps `read` only.
    pub system_collections: BTreeSet<Uuid>,
}

impl Grantable {
    /// The rule over the compiled `catalog`, the names flagged `serviceGrantable: false` and the
    /// served `collections`.
    pub fn of(catalog: &[CatalogEntry], flagged: &BTreeSet<String>, collections: &[CollectionInput]) -> Self {
        let mut not_grantable = flagged.clone();
        for entry in catalog {
            if entry
                .data_actions
                .iter()
                .any(|action| matches!(action, Action::Create | Action::Edit | Action::Delete))
            {
                not_grantable.insert(entry.name.clone());
            }
        }
        let mut system_collections = BTreeSet::new();
        for collection in collections.iter().filter(|c| c.access.system) {
            // A system collection `writableBy: modules` (kn-dev spec p4/13 C2) is the one system
            // collection a module's principal writes: `writers` is set only for it.
            if collection.access.writers.is_some() {
                continue;
            }
            system_collections.insert(collection.id);
            not_grantable.extend(collection.access.write_permission.iter().flatten().cloned());
        }
        Self {
            not_grantable,
            system_collections,
        }
    }

    /// The rule of a delegation profile (kn-dev spec p5/01 C2): only the names flagged
    /// `delegationGrantable: false` (and every `platformOnly` one) are withheld. Object grants
    /// keep what the plan admitted, `SYSTEM_COLLECTION_WRITE` included.
    pub fn delegation(not_delegable: &BTreeSet<String>) -> Self {
        Self {
            not_grantable: not_delegable.clone(),
            system_collections: BTreeSet::new(),
        }
    }

    /// Withholds from `profile` what the rule refuses; how many grants it withheld.
    pub fn withhold(&self, profile: &mut ProfileInput) -> u64 {
        let before = profile.permissions.len();
        profile.permissions.retain(|name| !self.not_grantable.contains(name));
        let mut withheld = (before - profile.permissions.len()) as u64;
        for (collection, crud) in &mut profile.objects {
            if !self.system_collections.contains(collection) {
                continue;
            }
            for flag in [&mut crud.create, &mut crud.edit, &mut crud.delete] {
                if *flag {
                    *flag = false;
                    withheld += 1;
                }
            }
        }
        withheld
    }
}

/// Counts `n` withheld grants.
pub(crate) fn count(n: u64) {
    static WITHHELD: OnceLock<Counter<u64>> = OnceLock::new();
    if n == 0 {
        return;
    }
    WITHHELD
        .get_or_init(|| {
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.module.grants_withheld")
                .with_description("Service grants the compile withheld as ungrantable (kn-dev spec p4/03 C9).")
                .build()
        })
        .add(n, &[]);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::access::{CollectionAccess, Crud};

    fn entry(name: &str, actions: &[Action]) -> CatalogEntry {
        CatalogEntry {
            name: name.to_owned(),
            platform_only: false,
            data_actions: actions.iter().copied().collect(),
            copies: Vec::new(),
        }
    }

    fn collection(id: Uuid, name: &str, system: bool, write: Option<&[&str]>) -> CollectionInput {
        CollectionInput {
            id,
            access: CollectionAccess {
                name: name.to_owned(),
                system,
                read_only: false,
                read_permission: None,
                write_permission: write.map(|w| w.iter().map(|s| (*s).to_owned()).collect()),
                create_permission: None,
                writers: None,
            },
            owner: None,
            config: false,
            closed: false,
        }
    }

    const ALL: Crud = Crud {
        create: true,
        read: true,
        edit: true,
        delete: true,
    };

    /// C9: a held grant compiles only while grantable: the catalog's flag, a system collection's
    /// `writePermission` and a write data action each withhold it; a system collection keeps its
    /// object `read`; a user collection keeps every action.
    #[test]
    fn service_grants_compile_only_while_grantable() {
        let users = Uuid::now_v7();
        let invoices = Uuid::now_v7();
        let catalog = vec![
            entry("MANAGE_MODULES", &[]),
            entry("MANAGE_ROWS", &[]),
            entry("WRITE_ALL", &[Action::Read, Action::Edit]),
            entry("VIEW_ALL", &[Action::Read]),
            entry("API_ACCESS", &[]),
        ];
        let flagged: BTreeSet<String> = ["MANAGE_MODULES".to_owned()].into();
        let collections = vec![
            collection(users, "users", true, Some(&["MANAGE_ROWS"])),
            collection(invoices, "invoices", false, Some(&["VIEW_ALL"])),
        ];
        let rule = Grantable::of(&catalog, &flagged, &collections);
        let mut profile = ProfileInput::default();
        for name in ["MANAGE_MODULES", "MANAGE_ROWS", "WRITE_ALL", "VIEW_ALL", "API_ACCESS"] {
            profile.permissions.insert(name.to_owned());
        }
        profile.objects.insert(users, ALL);
        profile.objects.insert(invoices, ALL);
        assert_eq!(rule.withhold(&mut profile), 3 + 3);
        assert_eq!(
            profile.permissions,
            ["API_ACCESS".to_owned(), "VIEW_ALL".to_owned()].into()
        );
        assert_eq!(
            profile.objects[&users],
            Crud {
                create: false,
                read: true,
                edit: false,
                delete: false
            }
        );
        assert_eq!(profile.objects[&invoices], ALL);
        // A user collection's writePermission withholds nothing: only a system one's does.
        assert!(!rule.not_grantable.contains("VIEW_ALL"));
        // Nothing left to withhold.
        assert_eq!(rule.withhold(&mut profile), 0);
    }
}
