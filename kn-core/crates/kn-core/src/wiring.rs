//! The core's metadata wiring, explicit and in one place (agent guide rule 6, spec p1/03 C21):
//! the system-collection registry built from the kernel and the embedded core package, the
//! declared platform resources, and every hook bound to a collection by name.
//!
//! A later slice adds its platform resources to [`platform_resources`] and its hooks to
//! [`bind`]; nothing is discovered. Startup refuses a binding whose name is neither a
//! collection nor a declared platform resource.

use std::collections::BTreeSet;

use core_metadata::guards::SystemDefinitionGuard;
use core_metadata::hooks::{Hooks, HooksBuilder, is_bindable};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{PlatformResource, SystemCollectionRegistry};

/// The platform resources the core declares (spec p1/03 → Terms). Slice p1/03 declares none;
/// slice p1/04 adds `setting-definitions`, `setting-platform-values` and `tiers`.
pub fn platform_resources() -> Vec<PlatformResource> {
    Vec::new()
}

/// The first path segments under `/api/` of the core routes: no collection may take one
/// (package check 2).
pub fn reserved_segments() -> Vec<String> {
    let segments: BTreeSet<String> = crate::routes::routes()
        .table()
        .iter()
        .filter_map(|route| route.path.strip_prefix("/api/"))
        .filter_map(|rest| rest.split('/').next())
        .filter(|segment| !segment.starts_with('{'))
        .map(str::to_owned)
        .collect();
    segments.into_iter().collect()
}

/// The registry of the kernel and the embedded core package, checked (package checks 1 to 7
/// and 9). Every problem is listed. Regex patterns use the default backtrack limit until slice
/// p1/04 serves `metadata.validation.regex-backtrack-limit`.
pub fn registry() -> Result<SystemCollectionRegistry, Vec<String>> {
    let package = core_model::package::core()?;
    let registry = SystemCollectionRegistry::build(
        package,
        platform_resources(),
        &reserved_segments(),
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )?;
    let problems = core_metadata::checks::package_problems(&registry);
    if problems.is_empty() {
        Ok(registry)
    } else {
        Err(problems)
    }
}

/// Every hook binding of the core, in registration order. Slice p1/04 adds its defaults and
/// validator hooks here (C32); slice p1/07 its field and collection hooks.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    SystemDefinitionGuard::bind(builder)
}

/// The core's hooks over `registry`: refused when a binding names neither a collection nor a
/// declared platform resource (C21).
pub fn hooks(registry: &SystemCollectionRegistry) -> Result<Hooks, Vec<String>> {
    bind(Hooks::builder()).build(&|name| is_bindable(registry, name))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use core_metadata::error::{FieldError, WriteError};
    use core_metadata::hooks::{HookContext, ValidatorHook};
    use core_metadata::store::{Record, Tx};
    use core_model::FieldSpec;
    use futures::future::BoxFuture;

    use super::*;

    struct Nothing;

    impl ValidatorHook for Nothing {
        fn validate<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _before: Option<&'a Record>,
            _after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// The embedded core package passes every check the build can run (C10).
    #[test]
    fn core_registry_builds() {
        let registry = registry().unwrap();
        assert!(registry.get("profiles").is_some());
    }

    /// C21: every binding, as startup registers it.
    #[test]
    fn bindings() {
        let hooks = hooks(&registry().unwrap()).unwrap();
        insta::assert_snapshot!(hooks.bindings().join("\n"));
    }

    /// C21: a name that is neither a collection nor a platform resource refuses startup.
    #[test]
    fn startup_refuses_unknown_binding() {
        let registry = registry().unwrap();
        let problems = match bind(Hooks::builder())
            .validator("groups", "typo", Arc::new(Nothing))
            .build(&|name| is_bindable(&registry, name))
        {
            Ok(_) => panic!("an unknown binding was accepted"),
            Err(problems) => problems,
        };
        assert_eq!(
            problems,
            ["hook bound to groups, which is neither a collection nor a platform resource"]
        );
    }

    /// C21: a declared platform resource is a valid binding name.
    #[test]
    fn binding_accepts_declared_platform_resource() {
        let resource = PlatformResource {
            name: "test-tiers".into(),
            table: "test_tier".into(),
            natural_key: vec!["code".into()],
            fields: vec![FieldSpec::new("code", "STRING")],
            check: None,
        };
        let package = core_model::package::core().unwrap();
        let registry =
            SystemCollectionRegistry::build(package, vec![resource], &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
        bind(Hooks::builder())
            .validator("test-tiers", "tiers", Arc::new(Nothing))
            .build(&|name| is_bindable(&registry, name))
            .unwrap();
    }
}
