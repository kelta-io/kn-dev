//! The kernel: the six collections declared in Rust (spec p1/03 → Kernel contract). The five
//! existing ones keep today's API definitions field for field (R23,
//! `SYS/CoreSystemCollections.java:25-219`) except where the spec says otherwise: `tenants` and
//! `users` keep only the fields C31 lists; `edition`, `locale` and `timezone` carry no value list
//! or default (C32); `collections.systemCollection` is system-maintained (C23); `fields` gains
//! `immutable` and `columnName` (spec p1/07 Q6). `field-types` is new (C6).
//!
//! Every other system collection is a package file (C1).

use core_catalogs::{StorageType, ValidationRules};
use serde_json::{Value, json};

use crate::spec::{
    AgentAccess, AgentReason, AgentWrite, CollectionSpec, FieldSpec, FlowAccess, Kind, ModuleWrite, ReferenceSpec,
    Tenancy,
};

/// `tenants`, the self-scoped collection of tenants.
pub const TENANTS: &str = "tenants";
/// `users`.
pub const USERS: &str = crate::spec::USERS;
/// `profiles`.
pub const PROFILES: &str = "profiles";
/// `collections`: the definition rows of every collection.
pub const COLLECTIONS: &str = "collections";
/// `fields`: the definition rows of every field.
pub const FIELDS: &str = "fields";
/// `field-types`: the catalog.
pub const FIELD_TYPES: &str = "field-types";

/// The kernel collections, in the order `migrate` writes their definition rows.
pub fn collections() -> Vec<CollectionSpec> {
    vec![
        tenants(),
        users(),
        profiles(),
        collections_collection(),
        fields(),
        field_types(),
    ]
}

/// A kernel collection's agent tag (kn-dev spec p8/04 R7).
fn agent(read: bool, write: AgentWrite, reason: Option<AgentReason>, detail: Option<&str>) -> Option<AgentAccess> {
    Some(AgentAccess {
        read,
        write,
        reason,
        detail: detail.map(str::to_owned),
    })
}

/// Builder shorthands for the declarations below.
trait Build: Sized {
    fn required(self) -> Self;
    fn max(self, n: u32) -> Self;
    fn pattern(self, p: &str) -> Self;
    fn default_value(self, v: Value) -> Self;
    fn one_of(self, values: &[&str]) -> Self;
    fn describe(self, d: &str) -> Self;
    fn references(self, collection: &str, relationship: &str) -> Self;
    fn inverse(self, name: &str) -> Self;
    fn unique(self) -> Self;
    fn system_maintained(self) -> Self;
    fn by_key(self, collection: &str) -> Self;
    fn derived(self) -> Self;
    fn schema(self, id: &str) -> Self;
    fn replace_on_change(self) -> Self;
    fn filled(self) -> Self;
    fn access(self) -> Self;
    fn widget(self, w: &str) -> Self;
    fn icon(self) -> Self;
}

impl Build for FieldSpec {
    fn required(mut self) -> Self {
        self.required = Some(true);
        self
    }
    fn max(mut self, n: u32) -> Self {
        self.validation.get_or_insert_with(ValidationRules::default).max_length = Some(n);
        self
    }
    fn pattern(mut self, p: &str) -> Self {
        self.validation.get_or_insert_with(ValidationRules::default).pattern = Some(p.to_owned());
        self
    }
    fn default_value(mut self, v: Value) -> Self {
        self.default = Some(v);
        self
    }
    fn one_of(mut self, values: &[&str]) -> Self {
        self.enum_values = Some(values.iter().map(|v| (*v).to_owned()).collect());
        self
    }
    fn describe(mut self, d: &str) -> Self {
        self.description = Some(d.to_owned());
        self
    }
    /// The editor's control for the attribute (`x-kn-widget`), as a package field's `widget`.
    fn widget(mut self, w: &str) -> Self {
        self.widget = Some(w.to_owned());
        self
    }
    fn references(mut self, collection: &str, relationship: &str) -> Self {
        self.reference = Some(ReferenceSpec {
            relationship_name: Some(relationship.to_owned()),
            ..ReferenceSpec::to_collection(collection)
        });
        self
    }
    /// Spec p2/03: the to-many relationship this reference gives its target.
    fn inverse(mut self, name: &str) -> Self {
        if let Some(reference) = self.reference.as_mut() {
            reference.inverse_name = Some(name.to_owned());
        }
        self
    }
    fn unique(mut self) -> Self {
        self.unique = true;
        self
    }
    fn system_maintained(mut self) -> Self {
        self.system_maintained = true;
        self
    }
    fn by_key(mut self, collection: &str) -> Self {
        self.reference = Some(ReferenceSpec::to_collection(collection));
        self
    }
    fn derived(mut self) -> Self {
        self.derived = true;
        self
    }
    fn schema(mut self, id: &str) -> Self {
        self.schema = Some(id.to_owned());
        self
    }
    fn replace_on_change(mut self) -> Self {
        self.replace_on_change = true;
        self
    }
    fn filled(mut self) -> Self {
        self.filled = true;
        self
    }
    fn access(mut self) -> Self {
        self.access = crate::spec::Access::Always(true);
        self
    }
    /// Kn-dev spec p8/14 R4: the value is an icon name of the set.
    fn icon(mut self) -> Self {
        self.icon = true;
        self
    }
}

fn field(name: &str, type_key: &str) -> FieldSpec {
    FieldSpec::new(name, type_key)
}

fn collection(name: &str, display_name: &str, table: &str, kind: Kind, fields: Vec<FieldSpec>) -> CollectionSpec {
    CollectionSpec {
        tree_scope: None,
        range_keys: Vec::new(),
        tree_reads: None,
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        description: None,
        table: table.to_owned(),
        read_only: false,
        module_write: None,
        package_rows: None,
        writable_by: None,
        native_write: None,
        analytics_exposable: false,
        apply_after: Vec::new(),
        field_grants: true,
        tenancy: Tenancy::Tenant,
        kind,
        display_field: None,
        natural_key: None,
        natural_key_separator: None,
        immutable_fields: Vec::new(),
        list_omit: Vec::new(),
        owner: None,
        read_permission: None,
        write_permission: None,
        personal_field: None,
        personal_read: None,
        node_field: None,
        sharing: None,
        grants: false,
        read_through: None,
        flow_access: FlowAccess::None,
        agent: None,
        icon: None,
        deprecated: false,
        id_prefix: None,
        fields,
    }
}

/// What a write of setup metadata needs (spec p1/08 Q9: today's gateway gate on `collections`,
/// `fields` and `field-types`): one of these.
pub const CUSTOMIZE: [&str; 2] = ["CUSTOMIZE_APPLICATION", "MODIFY_ALL_DATA"];
/// What a `users` read needs until Phase 2 adds object grants (spec p1/06 C19, p1/08 Q9).
pub const USERS_READ: [&str; 3] = ["VIEW_ALL_DATA", "MODIFY_ALL_DATA", "MANAGE_USERS"];
/// What a `users` or `profiles` write needs (spec p1/06 R15, p1/08 Q9).
pub const USERS_WRITE: [&str; 2] = ["MANAGE_USERS", "MODIFY_ALL_DATA"];

fn names(names: &[&str]) -> Option<Vec<String>> {
    Some(names.iter().map(|n| (*n).to_owned()).collect())
}

/// The `users.email` pattern (spec p1/06 C13).
pub const EMAIL_PATTERN: &str = r"^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$";
/// The `users.username` pattern (spec p1/06 C14).
pub const USERNAME_PATTERN: &str = "^[A-Za-z0-9._@+-]+$";

const ACTIVE: &str = "Whether the record is active; inactive rows are ignored by the runtime.";
const DESCRIPTION: &str = "Free-text description of what this record is for.";
const DISPLAY_NAME: &str = "Label shown in the UI instead of the raw name.";

/// `tenants` (table `tenant`, self-scoped). Kept fields: C31. Read-only through the generic API
/// (spec p1/06 C2: the platform tenant API writes it) and its slug never changes (C5).
fn tenants() -> CollectionSpec {
    CollectionSpec {
        id_prefix: Some("tnt".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(
            true,
            AgentWrite::Never,
            Some(AgentReason::Platform),
            Some("The platform tenant API writes it; read-only here."),
        ),
        tenancy: Tenancy::SelfScoped,
        read_only: true,
        field_grants: false,
        immutable_fields: vec!["slug".into()],
        list_omit: Vec::new(),
        display_field: Some("slug".into()),
        natural_key: Some(vec!["slug".into()]),
        ..collection(
            TENANTS,
            "Tenants",
            "tenant",
            Kind::Config,
            vec![
                field("slug", "STRING")
                    .required()
                    .unique()
                    .max(63)
                    .pattern("^[a-z][a-z0-9-]{1,61}[a-z0-9]$")
                    .describe("URL slug the tenant is reached at."),
                field("name", "STRING")
                    .required()
                    .max(200)
                    .describe("Display name of the tenant organization."),
                // No value list and no default in code: slice p1/04 checks it against the `tier`
                // registry and fills it from `tenancy.default-tier` (C32, Q24).
                field("edition", "STRING")
                    .required()
                    // P2/06 tier codes permit up to64 characters.
                    .max(64)
                    .describe("Licensed platform edition, which sets the tenant's feature ceiling."),
                field("status", "STRING")
                    .required()
                    .max(20)
                    .default_value(json!("PROVISIONING"))
                    .one_of(&["PROVISIONING", "ACTIVE", "SUSPENDED", "DECOMMISSIONED"])
                    .describe("Provisioning state of the tenant."),
                field("parentTenantId", "LOOKUP")
                    .references(TENANTS, "Parent Tenant")
                    .describe("Parent tenant, set on sandboxes cloned from a production tenant."),
            ],
        )
    }
}

/// `users` (table `platform_user`; kind data, Q6). Kept fields: C31.
fn users() -> CollectionSpec {
    CollectionSpec {
        id_prefix: Some("usr".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(
            true,
            AgentWrite::Plan,
            None,
            Some("Identity administration (security area): an agent drafts plans a person approves."),
        ),
        display_field: Some("email".into()),
        natural_key: Some(vec!["email".into()]),
        read_permission: names(&USERS_READ),
        write_permission: names(&USERS_WRITE),
        immutable_fields: vec!["tenantId".into(), "userType".into()],
        list_omit: Vec::new(),
        // Spec p3/06 C12, D2: flows look users up; `users` has its own invitation path.
        flow_access: FlowAccess::Read,
        ..collection(
            USERS,
            "Users",
            "platform_user",
            Kind::Data,
            vec![
                field("tenantId", "LOOKUP")
                    .references(TENANTS, "Tenant")
                    .describe("Tenant that owns this record."),
                // Unique per tenant and stored lower-cased (spec p1/06 R12, R13, C13): the users
                // hooks trim and lower-case it before validation. Null exactly on a `SERVICE` row
                // (kn-dev spec p4/02 C14): the `service-users` hook requires it on every other.
                field("email", "STRING")
                    .unique()
                    .max(320)
                    .pattern(EMAIL_PATTERN)
                    .describe("Email address. Null for a module's service principal."),
                // `SERVICE` is the module host's alone (kn-dev spec p4/02 C14): the `service-users`
                // hook answers any other writer as if the list were INTERNAL and PORTAL.
                field("userType", "STRING")
                    .required()
                    .max(20)
                    .default_value(json!("INTERNAL"))
                    .one_of(&["INTERNAL", "PORTAL", "SERVICE"])
                    .describe(
                        "INTERNAL for staff users, PORTAL for external/portal users, SERVICE for a module install's \
                         service principal (read-only).",
                    ),
                // ASCII only, so "ignoring case" means the same in Rust and in Postgres `lower()`
                // (spec p1/06 C14).
                field("username", "STRING")
                    .max(100)
                    .pattern(USERNAME_PATTERN)
                    .describe("Login name, when distinct from the email address."),
                field("firstName", "STRING").max(100).describe("Given name."),
                field("lastName", "STRING").max(100).describe("Family name."),
                field("status", "STRING")
                    .required()
                    .max(20)
                    .default_value(json!("ACTIVE"))
                    .one_of(&["ACTIVE", "INACTIVE", "LOCKED", "PENDING_ACTIVATION", "ANONYMIZED"])
                    .describe(
                        "Account state: ACTIVE, INACTIVE, LOCKED, PENDING_ACTIVATION or ANONYMIZED (personal data \
                         erased, terminal; set only by POST /api/admin/users/{id}/anonymize).",
                    ),
                // No default in code: slice p1/04 fills them from `users.locale.default` and
                // `users.timezone.default` (C32, Q24).
                field("locale", "STRING").max(10).describe("Locale code (e.g. en_US)."),
                field("timezone", "STRING")
                    .max(50)
                    .describe("IANA timezone name (e.g. America/New_York)."),
                field("profileId", "LOOKUP")
                    .references(PROFILES, "Profile")
                    .describe("Profile this row applies to."),
                field("managerId", "LOOKUP")
                    .references(USERS, "Manager")
                    .describe("This user's manager, used by role-hierarchy sharing and approvals."),
                // Written only by core's login recording and, later, MFA enrolment (spec p1/06 C15).
                field("lastLoginAt", "DATETIME")
                    .system_maintained()
                    .describe("When the user last signed in."),
                field("loginCount", "INTEGER")
                    .system_maintained()
                    .default_value(json!(0))
                    .describe("Number of successful sign-ins."),
                field("mfaEnabled", "BOOLEAN")
                    .system_maintained()
                    .default_value(json!(false))
                    .describe("Whether multi-factor authentication is enrolled for this user."),
                // Written only by the module host (kn-dev spec p4/02 C16).
                field("retiredAt", "DATETIME")
                    .system_maintained()
                    .describe("When a service principal's install was uninstalled; it never becomes active again."),
                // Written only by core's internal email-verification stamp and JIT provisioning when the
                // ID token said `email_verified: true`; a trigger clears it in any write that changes
                // `email` (kn-dev spec p5/03 C9).
                field("emailVerifiedAt", "DATETIME")
                    .system_maintained()
                    .describe("When the user's current email address was verified; empty while it is not."),
                // Written only by core's internal portal-signup routes (kn-dev spec p5/11 → Self-signup):
                // a signup user's link end; a trigger clears it in any write that sets `status`
                // `ACTIVE`.
                field("signupPendingUntil", "DATETIME").system_maintained().describe(
                    "When a self-signup's pending account expires unless its link is redeemed; empty otherwise.",
                ),
            ],
        )
    }
}

/// `profiles` (table `profile`). Read-only in Phase 1 (spec p1/06 C25): the core package installs
/// them; Phase 2 adds the editor.
fn profiles() -> CollectionSpec {
    CollectionSpec {
        id_prefix: Some("prf".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(true, AgentWrite::Plan, None, Some("Profiles and permissions (security area): an agent drafts plans a person approves.")),
        // Spec p2/04 lifts Phase 1's `readOnly` (spec p1/06 C25): built-in profiles are guarded
        // by core-authz's `profiles` hooks instead (C5).
        display_field: Some("name".into()),
        write_permission: names(&USERS_WRITE),
        // Administrative grant editing stays outside record restrictions (spec p2/24 Q2).
        field_grants: false,
        ..collection(
            PROFILES,
            "Profiles",
            "profile",
            Kind::Config,
            vec![
                field("name", "STRING")
                    .required()
                    .max(255)
                    .unique()
                    .describe("Human-readable name."),
                field("description", "STRING").describe(DESCRIPTION),
                field("isSystem", "BOOLEAN")
                    .default_value(json!(false))
                    .system_maintained()
                    .describe("Whether the row ships with the platform and cannot be deleted."),
                // Written only by the module host (kn-dev spec p4/02 C15).
                field("servicePrincipal", "BOOLEAN")
                    .default_value(json!(false))
                    .system_maintained()
                    .describe(
                        "Whether the profile is a module install's service profile, which only its module changes.",
                    ),
                // Kn-dev spec p5/01 C6: an install's delegated grants, held by no user.
                field("delegation", "BOOLEAN")
                    .default_value(json!(false))
                    .system_maintained()
                    .describe(
                        "Whether the profile holds what a module install may use for a caller (its delegated grants). Held by no user; only its module changes it.",
                    ),
                // Kn-dev spec p5/14 C5: a delegation profile's record actions on every user
                // collection, which the bundle compiles into the delegation side.
                field("delegatedUserCollections", "JSON").system_maintained().describe(
                    "On a delegation profile: the record actions its module may use for a caller on every collection that is not a system collection, including collections created later (permissions.delegated.userCollections). Null otherwise; only its module changes it.",
                ),
                // Kn-dev spec p5/16 C6: a delegation profile passes the permission check of every
                // direct module action whose permission is delegation-grantable. It never enters
                // the profile's permissions.
                field("delegatedDirectActions", "BOOLEAN")
                    .system_maintained()
                    .default_value(json!(false))
                    .describe(
                        "On a delegation profile: whether its module may call, for a caller, every module action whose module lets users call it directly and whose permission is delegation-grantable, never one the caller may not call (permissions.delegated.directActions). Only its module changes it.",
                    ),
                // Kn-dev spec p8/06 R3: the system permissions a delegation profile holds for reads
                // only. Never in the profile's permissions: a write check never reads it.
                field("delegatedReadOnlySystem", "JSON").system_maintained().describe(
                    "On a delegation profile: the system permissions its module may use for a caller on reads only, never on a write (permissions.delegated.readOnlySystem). Each decision keeps only those the permission catalog still marks delegationReadable. Null otherwise; only its module changes it.",
                ),
                // Kn-dev spec p9/07 R5: the ceiling of a node admin bound with this profile.
                field("assignableProfiles", "JSON")
                    .schema(crate::protocol::ASSIGNABLE_PROFILES_SCHEMA_ID)
                    .default_value(json!([]))
                    .describe(
                        "The profiles a binding below the tenant's root holding this profile may grant: names, sorted on write. A grant passes only when the granted profile is listed, its system permissions are within this profile's and its own list within this one.",
                    ),
                // Kn-dev spec p10/19 R11: what marks a write by this profile's holders as a touch.
                field("touchMode", "STRING")
                    .max(20)
                    .one_of(&["none", "writes", "reads-and-writes"])
                    .default_value(json!("none"))
                    .describe(
                        "Whether the audit log records a touch for what this profile's holders do: none, their record writes, or their record reads and writes (one entry per window per record).",
                    ),
            ],
        )
    }
}

/// `collections` (table `collection`).
fn collections_collection() -> CollectionSpec {
    CollectionSpec {
        id_prefix: Some("col".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(true, AgentWrite::Direct, None, Some("Through the config tools, as the delegated setup grant allows (spec p5/15).")),
        // Kn-dev spec p4/03 C7: a module package defines user collections as the admin.
        module_write: Some(ModuleWrite::User),
        package_rows: None,
        immutable_fields: vec!["idPrefix".into()],
        display_field: Some("name".into()),
        write_permission: names(&CUSTOMIZE),
        ..collection(
            COLLECTIONS,
            "Collections",
            "collection",
            Kind::Config,
            vec![
                field("name", "STRING")
                    .required()
                    .unique()
                    .max(100)
                    .describe("API name of the collection; it forms the path /api/<name>."),
                // Kn-dev spec p10/09 R7-R9.
                field("idPrefix", "STRING")
                    .required()
                    .unique()
                    .max(3)
                    .pattern("^[a-z]{3}$")
                    .describe(
                        "The prefix of the collection's wire ids (`<prefix>_<22 characters>`): three lowercase \
                         letters, unique in the tenant over every collection, set at creation, never changed.",
                    ),
                field("displayName", "STRING").max(100).describe(DISPLAY_NAME),
                field("description", "STRING").max(500).describe(DESCRIPTION),
                // Kn-dev spec p8/14 R10.
                field("icon", "STRING").max(50).icon().describe(
                    "The collection's icon, a name of the icon set: drawn beside its records' header, reference \
                     chips, related lists and menu links without an icon of their own.",
                ),
                // Kn-dev spec p10/15 R27, R28.
                field("deprecated", "BOOLEAN").default_value(json!(false)).describe(
                    "Whether the collection is deprecated: its operations are marked deprecated in the tenant's \
                     OpenAPI document and the definition serves the flag. Nothing else changes.",
                ),
                // Kn-dev spec p8/27 R10.
                field("inNewMenu", "BOOLEAN").default_value(json!(false)).describe(
                    "Whether the collection is offered in the app's New menu: a button beside search that opens \
                     the create page. Off unless an admin turns it on; a system collection cannot be on.",
                ),
                // Kn-dev spec p9/03 R13, R14: where the collection's rows sit in the org tree.
                field("treeScope", "STRING")
                    .max(10)
                    .default_value(json!("node"))
                    .one_of(&["node", "tenant", "root", "root-write"])
                    .describe(
                        "Where the collection's records sit in the org tree: node (each record belongs to a node and \
                         a binding reads its reach), tenant (shared data every node reads and only the root writes), \
                         root (system collections: only a root binding reaches them), or root-write (system collections: \
                         every binding reads under its grants; shared record writes require a root binding, and personal \
                         routes may write the caller's own rows).",
                    ),
                // Filled by `core_metadata::tree_scope::normalize`: a tree that omits it keeps the
                // stored value (spec p2/31 R12), so an apply converges.
                field("treeReads", "STRING").max(20).one_of(&["down", "down-and-up"]).filled().describe(
                    "On a node collection: down (a node reads its own and its descendants' records) or \
                     down-and-up (also its ancestors' records, read-only). Null on any non-node collection.",
                ),
                // Platform-set (spec p1/07 C19): the API may send only the stored value, and a
                // revert leaves it out (spec p1/03 → History contract).
                field("path", "STRING")
                    .max(255)
                    .system_maintained()
                    .describe("API path the collection's records are served at."),
                field("active", "BOOLEAN").default_value(json!(true)).describe(ACTIVE),
                // System-maintained here (C23): packages own system definitions.
                field("systemCollection", "BOOLEAN")
                    .default_value(json!(false))
                    .system_maintained()
                    .describe("Whether the collection is platform metadata rather than tenant data."),
                field("currentVersion", "INTEGER")
                    .required()
                    .default_value(json!(1))
                    .system_maintained()
                    .describe("Version number of the collection's current schema."),
                field("displayFieldId", "LOOKUP")
                    .references(FIELDS, "Display Field")
                    .describe("Field used as the record's display label."),
                field("adapterConfig", "JSON").describe("JSON storage-adapter configuration."),
                field("trackHistory", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether each write of a record of this collection also writes a version (spec p2/30). Turning it off keeps the versions already written."),
                field("captureGeo", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether request-origin geo is stamped onto records."),
                // Spec p2/05 → Unique constraints contract.
                field("uniqueConstraints", "JSON")
                    .default_value(json!([]))
                    .schema(crate::protocol::UNIQUE_CONSTRAINTS_SCHEMA_ID)
                    .describe(
                        "Composite unique keys: a list of {\"fields\": [names]} whose values together must be unique.",
                    ),
                // Kn-dev spec p2/48.
                field("rangeKeys", "JSON")
                    .default_value(json!([]))
                    .schema(crate::protocol::RANGE_KEYS_SCHEMA_ID)
                    .describe(
                        "Range keys: a list of {\"key\": [names], \"from\": name, \"to\": name} whose records may not \
                         cover overlapping dates.",
                    ),
                // Kn-dev spec p10/04 R1.
                field("ledger", "JSON")
                    .schema(crate::protocol::LEDGER_SCHEMA_ID)
                    .describe(
                        "Ledger: {\"account\", \"amount\", \"effectiveDate\", \"dimensions\"} names the fields of an \
                         append-only ledger of entries posted in balanced groups; empty when the collection is not a ledger.",
                    ),
                // Kn-dev spec p10/08 R13.
                field("erasureDeleteAllowed", "BOOLEAN").default_value(json!(true)).describe(
                    "Whether an erasure may delete the collection's records; false anonymizes them instead. A ledger \
                     is always false.",
                ),
                // Kn-dev spec p8/23 R1, R8.
                field("relatedLists", "JSON")
                    .default_value(json!([]))
                    .schema(crate::protocol::RELATED_LISTS_SCHEMA_ID)
                    .describe(
                        "The related lists of the collection's default record page, in order: each a reference field \
                         of a child collection that targets this one, with its columns, sort and row limit. A reverse \
                         reference is no related list until it is listed here.",
                    ),
                field("keyFields", "JSON")
                    .default_value(json!([]))
                    .schema(crate::protocol::KEY_FIELDS_SCHEMA_ID)
                    .describe(
                        "The fields the default record page's header shows after the title and the stage badge, in \
                         order: at most 6 active fields of the collection that are not of a long type.",
                    ),
                // Kn-dev spec p8/25 R9.
                field("composer", "JSON")
                    .default_value(json!([]))
                    .schema(crate::protocol::COMPOSER_SCHEMA_ID)
                    .describe(
                        "What the collection's records take from the composer: `note`, `task` and `file`, each at \
                         most once. An entry of a type that is not listed is refused; existing entries stay readable.",
                    ),
                field("ownerField", "STRING").max(100).access().describe(
                    "Field holding the owning user's id (a lookup to users, or createdBy); empty when records are \
                     not owned.",
                ),
                // Spec p2/25 §7, C18: the exact enum. An unknown value answers
                // `INVALID_OWNER_SCOPE` (R11), from core-metadata's owner rules.
                field("ownerScope", "STRING")
                    .max(10)
                    .default_value(json!("NONE"))
                    .one_of(&["NONE", "PORTAL", "ALL"])
                    .access()
                    .describe(
                        "Who sees and changes only their own records: NONE, PORTAL (portal members) or ALL \
                         (everyone without View/Modify All Data).",
                    ),
                field("ownerScopeReads", "BOOLEAN").default_value(json!(true)).access().describe(
                    "Whether owner scoping also hides other people's records from reads; false keeps reads open and \
                     limits only writes.",
                ),
                // Kn-dev spec p4/12 C32: package-only; core-metadata's `writable_by` rule refuses any
                // other writer, and core-authz clamps every other caller's grant to read.
                field("writableBy", "STRING").max(10).one_of(&["module", "modules"]).access().describe(
                    "Who may write the collection's records beyond the grants: module (only the install \
                     principals of the module whose package created the collection). Set by a module's \
                     package only. modules is core's own package's (kn-dev spec p4/13 C2) and is refused \
                     here whoever writes.",
                ),
                // Spec p3/06 C12: a package sets its collections' in their definition.
                field("flowAccess", "STRING")
                    .max(5)
                    .default_value(json!("write"))
                    .one_of(&["write", "read", "none"])
                    .access()
                    .describe(
                        "Which record tools of a flow may use the records: write (create, update, delete, query and \
                         aggregate), read (query and aggregate) or none. A system collection takes its package's.",
                    ),
            ],
        )
    }
}

/// `fields` (table `field`). `immutable` and `columnName` are added for slice p1/07 (spec
/// p1/07 Q6).
fn fields() -> CollectionSpec {
    CollectionSpec {
        id_prefix: Some("fld".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(
            true,
            AgentWrite::Direct,
            None,
            Some("Through the config tools, as the delegated setup grant allows (spec p5/15)."),
        ),
        // Kn-dev spec p4/03 C7: and their fields.
        module_write: Some(ModuleWrite::User),
        package_rows: None,
        display_field: Some("name".into()),
        natural_key: Some(vec!["collectionId".into(), "name".into()]),
        natural_key_separator: Some(".".into()),
        immutable_fields: vec!["collectionId".into(), "columnName".into()],
        list_omit: Vec::new(),
        write_permission: names(&CUSTOMIZE),
        ..collection(
            FIELDS,
            "Fields",
            "field",
            Kind::Config,
            vec![
                field("collectionId", "MASTER_DETAIL")
                    .required()
                    .references(COLLECTIONS, "Collection")
                    .inverse(FIELDS)
                    .describe("Collection this row belongs to."),
                field("name", "STRING")
                    .required()
                    .max(100)
                    .describe("API name of the field, as it appears in JSON:API attributes."),
                field("displayName", "STRING").max(100).describe(DISPLAY_NAME),
                // JSON:API forbids an attribute named `type` (spec p2/40 R6): the field is
                // `fieldType`, on the column `type` it always had. Spec p2/08: a reference to
                // the catalog entry by its key.
                FieldSpec {
                    column: Some("type".into()),
                    ..field("fieldType", "STRING")
                }
                .required()
                .max(50)
                .by_key(FIELD_TYPES)
                .replace_on_change()
                .describe("Field type, e.g. STRING, INTEGER, DATETIME, LOOKUP, FORMULA."),
                field("required", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether a value must be supplied."),
                // Kn-dev spec p8/13: a BOOLEAN formula over the record; the field applies while it is true.
                field("applicableWhen", "STRING")
                    .max(1_048_576)
                    .widget("formula.boolean")
                    .describe(
                        "BOOLEAN formula over the record: while it is true the field applies (shown, and required if \
                     required); while it is false or blank the field does not apply and must be empty.",
                    ),
                field("uniqueConstraint", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether values must be unique across the collection."),
                // Spec p2/08: derived (p1/07 C17), as the three below.
                field("indexed", "BOOLEAN")
                    .default_value(json!(false))
                    .derived()
                    .describe("Whether a database index is maintained on the column."),
                field("defaultValue", "JSON").describe("Value applied when none is supplied."),
                field("referenceTarget", "STRING")
                    .max(100)
                    .derived()
                    .describe("Name of the collection a relationship field points at."),
                field("fieldOrder", "INTEGER")
                    .filled()
                    .describe("Ordinal position of the field within the collection."),
                field("active", "BOOLEAN").default_value(json!(true)).describe(ACTIVE),
                FieldSpec {
                    schema: Some(
                        "https://schemas.kelta.io/kn-protocol/schemas/metadata/picklist-options.v1.schema.json".into(),
                    ),
                    ..field("picklist", "JSON")
                        .describe("Field-owned options or a shared global source, with optional dependency.")
                },
                FieldSpec {
                    schema: Some("https://schemas.kelta.io/kn-protocol/schemas/metadata/formula.v1.schema.json".into()),
                    ..field("formula", "JSON")
                        .describe("Nonblank formula source and immutable logical return type; never a stored output.")
                },
                FieldSpec {
                    schema: Some("https://schemas.kelta.io/kn-protocol/schemas/metadata/rollup.v1.schema.json".into()),
                    ..field("rollup", "JSON")
                        .describe("What a rollup field aggregates over its master-detail children.")
                },
                // Kn-dev spec p8/16: the formula and lookups write stage 6c stores the value from.
                FieldSpec {
                    schema: Some(crate::protocol::DERIVE_SCHEMA_ID.into()),
                    ..field("derive", "JSON").describe(
                        "A derived value: a formula over the record with named one-hop lookups of a field of the \
                         record a reference points to. Stored on create and whenever a write supplies a source.",
                    )
                },
                // Kn-dev spec p10/03 R2: a MONEY field's currency rule and bounds.
                FieldSpec {
                    schema: Some(crate::protocol::MONEY_FIELD_SCHEMA_ID.into()),
                    ..field("money", "JSON").describe(
                        "A MONEY field's currency (fixed to one code, or variable over an allowed list) and, for a \
                         fixed currency, its bounds in minor units.",
                    )
                },
                // Kn-dev spec p8/14 R17: how the field's value shows.
                FieldSpec {
                    schema: Some(crate::protocol::FIELD_DISPLAY_SCHEMA_ID.into()),
                    ..field("display", "JSON").describe(
                        "How the field's value shows: a value format, a fixed icon, a value-to-flag binding, ordered \
                         display rules (BOOLEAN formulas giving an icon and a tone) and an alignment.",
                    )
                },
                FieldSpec {
                    schema: Some(
                        "https://schemas.kelta.io/kn-protocol/schemas/metadata/auto-number.v1.schema.json".into(),
                    ),
                    ..field("autoNumber", "JSON").describe("The format of an auto-number field's numbers.")
                },
                field("constraints", "JSON").describe("JSON validation constraints for the field."),
                field("description", "STRING")
                    .max(500)
                    .describe("One-line explanation of the field, surfaced by the schema endpoint."),
                field("fieldTypeConfig", "JSON")
                    .describe("JSON type-specific settings (currency code, formula, rollup, masking)."),
                field("relationshipType", "STRING")
                    .max(20)
                    .derived()
                    .describe("LOOKUP (nullable, set null on delete) or MASTER_DETAIL (required, cascade)."),
                field("relationshipName", "STRING")
                    .max(100)
                    .describe("Human-readable name of the relationship."),
                // Spec p2/03 → Inverse name contract.
                field("inverseName", "STRING").max(100).describe(
                    "Name of the to-many relationship this reference field gives its target collection, listing the \
                     records that reference a target record.",
                ),
                field("cascadeDelete", "BOOLEAN")
                    .default_value(json!(false))
                    .derived()
                    .describe("Whether deleting the parent deletes referencing records."),
                field("referenceCollectionId", "LOOKUP")
                    .references(COLLECTIONS, "Reference Collection")
                    .replace_on_change()
                    .describe("Id of the collection a relationship field points at."),
                // Kn-dev spec p2/42 C4.
                field("hierarchical", "BOOLEAN").default_value(json!(false)).describe(
                    "Whether a LOOKUP on its own collection is a tree: the ancestorsOf and descendantOf filters, \
                     the cycle check on writes and the tree picker.",
                ),
                field("trackHistory", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether value changes are recorded in field history."),
                // Kn-dev spec p10/15 R27, R28.
                field("deprecated", "BOOLEAN").default_value(json!(false)).describe(
                    "Whether the field is deprecated: its property is marked deprecated in the tenant's OpenAPI \
                     document and the definition serves the flag. The API is unchanged.",
                ),
                field("systemMaintained", "BOOLEAN")
                    .default_value(json!(false))
                    .describe(
                        "Whether only flows and other internal paths may set or change the value; an API write that \
                     sets or changes it is rejected with 400.",
                    ),
                field("searchable", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether the field's values are indexed for full-text search."),
                // Spec p1/07 Q6: a tenant's own field may be immutable (C8), and its column is
                // written once by the field hook on create.
                field("immutable", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether an update may resend the stored value but never change it."),
                field("columnName", "STRING")
                    .max(63)
                    .system_maintained()
                    .describe("Column that stores the field's values; set when the field is created."),
                // Spec p2/21: fixed at creation; `secret` implies it.
                field("encrypted", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether the stored value is ciphertext. Set when the field is created, never changed."),
                field("classification", "STRING")
                    .one_of(&["pii", "sensitive", "secret"])
                    .describe(
                        "pii, sensitive or secret. A secret is encrypted and never served; it is fixed at creation.",
                    ),
                // Kn-dev spec p10/08 R1, R4: read when an erasure runs, so they change after creation.
                field("erasureAction", "STRING").one_of(&["clear", "replace", "keep"]).describe(
                    "What an erasure does to the value: clear, replace or keep. Blank: clear for a classified field, keep \
                     for any other.",
                ),
                field("erasureReplacement", "STRING").max(200).describe(
                    "The value replace writes; {id} is the record id. Only with erasureAction replace.",
                ),
            ],
        )
    }
}

/// `field-types` (table `field_type`): the catalog. Core and module rows are read-only; a tenant
/// writes its own `CUSTOM_` rows (spec p2/05 → Tenant field types contract, its hooks).
fn field_types() -> CollectionSpec {
    let storage_types: Vec<&str> = StorageType::ALL.iter().map(|t| t.as_str()).collect();
    CollectionSpec {
        id_prefix: Some("fty".into()),
        // Kn-dev spec p8/04 R7.
        agent: agent(true, AgentWrite::Direct, None, Some("Tenant CUSTOM_ field types, through the config tools (spec p5/15).")),
        description: Some(
            "The field types a field can have: storage, type rules, companions, aliases, renderer and search.".into(),
        ),

        display_field: Some("displayName".into()),
        natural_key: Some(vec!["key".into()]),
        write_permission: names(&CUSTOMIZE),
        // A catalog other code merges into definitions (spec p2/24 → Field-governed collections).
        field_grants: false,
        ..collection(
            FIELD_TYPES,
            "Field Types",
            "field_type",
            Kind::Config,
            vec![
                field("key", "STRING")
                    .required()
                    .unique()
                    .max(50)
                    .pattern("^[A-Z][A-Z0-9_]*$")
                    .describe("The catalog key a field's type names."),
                field("displayName", "STRING").required().max(100).describe("Label."),
                field("description", "STRING")
                    .max(500)
                    .describe("What the type is for."),
                field("computed", "BOOLEAN")
                    .required()
                    .default_value(json!(false))
                    .describe("Logical computed type without physical storage."),
                field("platformDerived", "BOOLEAN")
                    .required()
                    .system_maintained()
                    .default_value(json!(false))
                    .describe("The platform derives the value: it stays out of record history (spec p2/30)."),
                field("storageType", "STRING")
                    .one_of(&storage_types)
                    .replace_on_change()
                    .describe("The storage type the field type is built on."),
                field("storageConfig", "JSON")
                    .replace_on_change()
                    .describe("Storage parameters: maxLength, bits, precision, scale, dimension, many."),
                field("validation", "JSON").describe(
                    "Type rules every value meets, under the field's own: pattern, minLength, maxLength, minValue, \
                     maxValue.",
                ),
                field("companions", "JSON").describe(
                    "Extra columns a field of the type stores beside its value, each served as <field>_<suffix>.",
                ),
                field("unique", "BOOLEAN")
                    .default_value(json!(false))
                    .describe("Whether every field of the type has a unique index."),
                field("schema", "JSON").describe("On a json type: a JSON Schema every value meets."),
                field("codec", "STRING")
                    .one_of(&["rich-text"])
                    .describe("On a json type without a schema: the value codec that imports, checks, serves and gives the text of its values."),
                field("aliases", "JSON").describe("Input names accepted for this key."),
                field("relationship", "STRING")
                    .one_of(&["LOOKUP", "MASTER_DETAIL"])
                    .describe("The relationship of a reference entry."),
                field("renderer", "STRING").max(100).describe("UI control key."),
                field("formatter", "STRING").max(100).describe("Formatter key."),
                field("masking", "JSON").describe("Masking default."),
                field("search", "STRING")
                    .one_of(&["none", "fulltext", "exact"])
                    .describe("Search behavior."),
                field("behavior", "STRING")
                    .one_of(&["none", "defined-values"])
                    .describe("The one behavior code recognises in a type; none when absent."),
                field("active", "BOOLEAN").default_value(json!(true)).describe(ACTIVE),
            ],
        )
    }
}

#[cfg(test)]
mod tests;
