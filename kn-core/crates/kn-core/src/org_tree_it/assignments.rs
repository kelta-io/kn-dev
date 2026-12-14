//! Kn-dev spec p9/02 on the org tree: the step `create-root-assignments` (R4), the node events
//! of a status change or a move (R30, C7), the cutoff (R34, C17) and the node PAT job.

use core_identity_data::pats::{self, Limits, MintBinding};
use core_org_tree::node_events::{PAT_REVOKE_KIND, PatRevoke};

use super::*;

impl Fixture {
    /// An `ACTIVE` `INTERNAL` user, with a root assignment of `profile` when one is named.
    pub(super) async fn member(&self, t: &Tenant, email: &str, profile: Option<&str>) -> Uuid {
        let id = Uuid::now_v7();
        let tenant = t.scope.id().as_uuid();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
             VALUES ($1, $2, $3, 'INTERNAL', 'ACTIVE', now())",
        )
        .bind(id)
        .bind(tenant)
        .bind(email)
        .execute(&mut admin)
        .await
        .unwrap();
        if let Some(profile) = profile {
            sqlx::query(
                "SELECT kn_test.root_profile($1, $2, (SELECT id FROM profile WHERE tenant_id = $1 AND name = $3))",
            )
            .bind(tenant)
            .bind(id)
            .bind(profile)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        id
    }

    /// An assignment of `user` at `node` with the profile named `profile`, written as the platform.
    pub(super) async fn assignment(&self, t: &Tenant, user: Uuid, node: Uuid, profile: &str) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
             SELECT $1, $2, $3, $4, id FROM profile WHERE tenant_id = $2 AND name = $5",
        )
        .bind(id)
        .bind(t.scope.id().as_uuid())
        .bind(user)
        .bind(node)
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }

    /// The first admin's id.
    fn admin(t: &Tenant) -> Uuid {
        match t.actor {
            Actor::User { user_id, .. } => user_id,
            _ => unreachable!("a provisioned tenant's actor is its admin"),
        }
    }

    /// A live PAT of `owner`, bound as `binding`.
    async fn pat(&self, t: &Tenant, owner: Uuid, binding: MintBinding) -> Uuid {
        let queue = self.emitter.audit().unwrap();
        let audit = pats::Audit {
            queue,
            correlation_id: None,
            client: None,
        };
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
        let attributes = match json!({"name": format!("pat-{}", Uuid::now_v7()), "expiresAt": expires.to_string()}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        let mut tx = self
            .db
            .begin_tenant(&t.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let minted = pats::mint(
            &mut tx,
            &audit,
            owner,
            &t.actor,
            &attributes,
            Limits {
                max_live: 1000,
                max_lifetime_days: 30,
            },
            binding,
        )
        .await
        .unwrap();
        self.emitter.outbox().commit(tx, minted.pending).await.unwrap();
        minted.token.id
    }

    /// A PAT row's (node, assignment, revoked).
    async fn pat_row(&self, t: &Tenant, id: Uuid) -> (Option<Uuid>, Option<Uuid>, bool) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT org_node_id, org_assignment_id, revoked_at IS NOT NULL FROM personal_access_token \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(t.scope.id().as_uuid())
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    /// The tenant's root assignments, (user, profile, status).
    async fn roots(&self, t: &Tenant) -> BTreeSet<(Uuid, Uuid, String)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT user_id, profile_id, status FROM org_assignment WHERE tenant_id = $1 AND org_node_id = $1",
        )
        .bind(t.scope.id().as_uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
        .into_iter()
        .collect()
    }

    /// `statement` with `args`, as the platform.
    async fn sql(&self, statement: &'static str, args: &[Option<Uuid>]) {
        let mut admin = self.tdb.admin().await;
        let mut query = sqlx::query(statement);
        for arg in args {
            query = query.bind(*arg);
        }
        query.execute(&mut admin).await.unwrap();
    }

    /// The tenant's outbox subjects that start with `prefix`.
    async fn kinds(&self, t: &Tenant, prefix: &str) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT kind FROM outbox WHERE tenant_id = $1 AND starts_with(kind, $2) ORDER BY seq")
            .bind(t.scope.id().as_uuid())
            .bind(prefix)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// The tenant's queued jobs of `kind`, by payload.
    async fn jobs(&self, t: &Tenant, kind: &str) -> Vec<Value> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT payload FROM job_queue WHERE tenant_id = $1 AND kind = $2 ORDER BY created_at")
            .bind(t.scope.id().as_uuid())
            .bind(kind)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// The node's own `access_cutoff_at`, as text.
    async fn cutoff(&self, t: &Tenant, node: Uuid) -> Option<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT access_cutoff_at::text FROM org_node WHERE tenant_id = $1 AND id = $2")
            .bind(t.scope.id().as_uuid())
            .bind(node)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The node's cutoff through the closure: the latest of its own and its ancestors'.
    async fn effective_cutoff(&self, t: &Tenant, node: Uuid) -> bool {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM org_node_closure c JOIN org_node n \
               ON n.tenant_id = c.tenant_id AND n.id = c.ancestor_id \
             WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND n.access_cutoff_at IS NOT NULL)",
        )
        .bind(t.scope.id().as_uuid())
        .bind(node)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    /// The job workers with the node PAT job, as `service()` registers it.
    async fn workers(&self) -> kn_jobs::Workers {
        let tenants = TenantRegistry::new(self.db.clone());
        tenants.load().await.unwrap();
        let settings = crate::settings::over(&self.db, &tenants);
        settings.load().await.unwrap();
        let engines = core_jobs::engine::Engines {
            audit_queue: crate::testing::audit_queue_on(&self.db).await,
            monthly_quotas: core_settings::quota::monthly_keys(),
            module_jobs: None,
            types: Vec::new(),
            work: Vec::new(),
            handlers: vec![(
                PAT_REVOKE_KIND,
                Arc::new(PatRevoke::new(self.db.clone(), self.emitter.clone())) as Arc<dyn kn_jobs::Handler>,
            )],
        };
        core_jobs::engine::workers(self.db.clone(), tenants, settings, engines)
    }
}

// --- R4: create-root-assignments ---

/// R4: every user with a profile gets a root assignment of it, an `ACTIVE` one; a user without a
/// profile gets none.
#[sqlx::test(migrations = false)]
async fn root_assignments_follow_the_roots(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut expected = Vec::new();
    for t in f.tenants() {
        let with = f.member(&t, "with@example.com", Some("Standard User")).await;
        f.member(&t, "without@example.com", None).await;
        let roots = f.roots(&t).await;
        assert_eq!(roots.len(), 2, "the admin's and the member's: {roots:?}");
        assert!(roots.iter().any(|(user, _, _)| *user == with));
        f.sql("SELECT kn_test.pre_slice($1)", &[Some(t.scope.id().as_uuid())])
            .await;
        assert!(f.roots(&t).await.is_empty());
        expected.push(roots);
    }
    let lines = std::sync::Mutex::new(Vec::new());
    let out = |line: &str| lines.lock().unwrap().push(line.to_owned());
    crate::migrate::org_tree::create_root_assignments(&f.db, &out)
        .await
        .unwrap();
    for (t, roots) in f.tenants().iter().zip(expected) {
        assert_eq!(f.roots(t).await, roots, "{:?}", t.mode);
    }
    let lines = lines.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.contains("\"assignments\":2")), "{lines:?}");
}

/// R4: a tenant without a root fails the step, naming it; the others still get theirs.
#[sqlx::test(migrations = false)]
async fn refuses_a_tenant_without_a_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.sql("SELECT kn_test.pre_slice($1)", &[Some(t.scope.id().as_uuid())])
            .await;
    }
    for statement in [
        "DELETE FROM org_node_closure WHERE tenant_id = $1",
        "DELETE FROM org_node WHERE tenant_id = $1",
    ] {
        f.sql(statement, &[Some(f.a.root)]).await;
    }
    let out = |_: &str| {};
    let failures = crate::migrate::org_tree::create_root_assignments(&f.db, &out)
        .await
        .unwrap_err();
    let text = format!("{failures:?}");
    assert!(text.contains(&f.a.root.to_string()), "{text}");
    assert!(f.roots(&f.a).await.is_empty());
    assert_eq!(f.roots(&f.b).await.len(), 1, "the other tenant's admin");
}

/// R4: a PAT without a binding is bound to its owner's root assignment, or revoked when the
/// owner has none.
#[sqlx::test(migrations = false)]
async fn pats_are_bound_or_revoked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        let admin = Fixture::admin(&t);
        let member = f.member(&t, "member@example.com", Some("System Administrator")).await;
        let kept = f.pat(&t, admin, MintBinding::Root).await;
        let lost = f.pat(&t, member, MintBinding::Root).await;
        let tenant = t.scope.id().as_uuid();
        f.sql("SELECT kn_test.pre_slice($1)", &[Some(tenant)]).await;
        f.sql(
            "SELECT kn_test.raw_profile($1, $2, $3)",
            &[Some(tenant), Some(member), None],
        )
        .await;
        assert_eq!(f.pat_row(&t, kept).await, (None, None, false));
        let out = |_: &str| {};
        crate::migrate::org_tree::create_root_assignments(&f.db, &out)
            .await
            .unwrap();
        let root = f
            .roots(&t)
            .await
            .into_iter()
            .find(|(user, _, _)| *user == admin)
            .unwrap();
        let mut db = f.tdb.admin().await;
        let root_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1",
        )
        .bind(tenant)
        .bind(root.0)
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(
            f.pat_row(&t, kept).await,
            (Some(tenant), Some(root_id), false),
            "{:?}",
            t.mode
        );
        assert!(f.pat_row(&t, lost).await.2, "{:?}", t.mode);
    }
}

/// R4: a second run writes nothing and prints nothing.
#[sqlx::test(migrations = false)]
async fn create_root_assignments_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.member(&t, "member@example.com", Some("Standard User")).await;
        f.sql("SELECT kn_test.pre_slice($1)", &[Some(t.scope.id().as_uuid())])
            .await;
    }
    let lines = std::sync::Mutex::new(Vec::new());
    let out = |line: &str| lines.lock().unwrap().push(line.to_owned());
    crate::migrate::org_tree::create_root_assignments(&f.db, &out)
        .await
        .unwrap();
    let first: Vec<_> = futures::future::join_all(f.tenants().iter().map(|t| f.roots(t))).await;
    assert_eq!(lines.lock().unwrap().len(), 2);
    crate::migrate::org_tree::create_root_assignments(&f.db, &out)
        .await
        .unwrap();
    let second: Vec<_> = futures::future::join_all(f.tenants().iter().map(|t| f.roots(t))).await;
    assert_eq!(first, second);
    assert_eq!(lines.lock().unwrap().len(), 2, "a second run writes nothing");
}

// --- R30, R34, C7, C17: node events and the cutoff ---

/// R30, C7: a status change emits `kn.inval.org-node.<id>`; a suspension also enqueues the node's
/// PAT job and stamps the cutoff. A rename emits nothing.
#[sqlx::test(migrations = false)]
async fn status_change_enqueues_a_node_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        let subject = format!("kn.inval.org-node.{region}");
        f.update(&t, NODES, region, json!({"name": "Northern"})).await.unwrap();
        assert!(f.kinds(&t, &subject).await.is_empty(), "{:?}", t.mode);
        assert_eq!(f.cutoff(&t, region).await, None);
        f.update(&t, NODES, region, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        assert_eq!(
            f.kinds(&t, &subject).await,
            std::slice::from_ref(&subject),
            "{:?}",
            t.mode
        );
        assert!(f.cutoff(&t, region).await.is_some());
        let jobs = f.jobs(&t, PAT_REVOKE_KIND).await;
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert_eq!(jobs[0]["nodeId"], json!(region));
        let cutoff = f.cutoff(&t, region).await;
        f.update(&t, NODES, region, json!({"status": "ACTIVE"})).await.unwrap();
        assert_eq!(f.kinds(&t, &subject).await.len(), 2, "a resume is a change too");
        assert_eq!(f.cutoff(&t, region).await, cutoff, "never cleared");
        assert_eq!(f.jobs(&t, PAT_REVOKE_KIND).await.len(), 1, "a resume revokes nothing");
    }
}

/// R34: a move under a suspended node stamps the moved node's cutoff; a move under an active one
/// does not.
#[sqlx::test(migrations = false)]
async fn a_move_under_a_suspended_node_stamps_the_cutoff(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let north = f.node(&t, "North", "region", t.root).await;
        let south = f.node(&t, "South", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", north).await;
        let east = f.node(&t, "East", "region", t.root).await;
        f.update(&t, NODES, south, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        f.update(&t, NODES, site, json!({"parent": east.to_string()}))
            .await
            .unwrap();
        assert_eq!(f.cutoff(&t, site).await, None, "{:?}", t.mode);
        f.update(&t, NODES, site, json!({"parent": south.to_string()}))
            .await
            .unwrap();
        assert!(f.cutoff(&t, site).await.is_some(), "{:?}", t.mode);
        let subject = format!("kn.inval.org-node.{site}");
        assert_eq!(f.kinds(&t, &subject).await.len(), 2, "each move");
        let jobs = f.jobs(&t, PAT_REVOKE_KIND).await;
        assert!(jobs.iter().any(|j| j["nodeId"] == json!(site)), "{jobs:?}");
    }
}

/// R34, C17: a node's cutoff reaches every node below it through the closure, one moved in later
/// included, and the node's PAT job revokes the PATs bound below it.
#[sqlx::test(migrations = false)]
async fn the_cutoff_is_inherited_through_the_closure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let north = f.node(&t, "North", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", north).await;
        let team = f.node(&t, "Ops", "team", site).await;
        let other = f.node(&t, "South", "region", t.root).await;
        let member = f.member(&t, "member@example.com", Some("Standard User")).await;
        let at_team = f.assignment(&t, member, team, "Standard User").await;
        let at_other = f.assignment(&t, member, other, "Standard User").await;
        let below = f.pat(&t, member, MintBinding::Assignment(at_team)).await;
        let beside = f.pat(&t, member, MintBinding::Assignment(at_other)).await;
        f.update(&t, NODES, north, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        assert!(f.effective_cutoff(&t, team).await, "{:?}", t.mode);
        assert!(!f.effective_cutoff(&t, other).await);
        assert_eq!(f.cutoff(&t, team).await, None, "stamped once, on the suspended node");
        let workers = f.workers().await;
        while workers.run_once().await.unwrap() {}
        assert!(f.pat_row(&t, below).await.2, "{:?}", t.mode);
        assert!(!f.pat_row(&t, beside).await.2, "{:?}", t.mode);
        assert!(f.jobs(&t, PAT_REVOKE_KIND).await.is_empty(), "the job completed");
    }
}

/// C7: the node PAT job revokes in batches of `BATCH`, each its own transaction, and completes
/// after the last.
#[sqlx::test(migrations = false)]
async fn node_pat_revoke_runs_in_batches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.b.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let count = usize::try_from(core_org_tree::node_events::BATCH).unwrap() + 3;
    let mut tokens = Vec::new();
    for i in 0..count {
        let member = f.member(&t, &format!("m{i}@example.com"), Some("Standard User")).await;
        let at = f.assignment(&t, member, north, "Standard User").await;
        tokens.push(f.pat(&t, member, MintBinding::Assignment(at)).await);
    }
    f.update(&t, NODES, north, json!({"status": "SUSPENDED"}))
        .await
        .unwrap();
    let workers = f.workers().await;
    while workers.run_once().await.unwrap() {}
    let mut admin = f.tdb.admin().await;
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_access_token WHERE tenant_id = $1 AND org_node_id = $2 AND revoked_at IS NULL",
    )
    .bind(t.scope.id().as_uuid())
    .bind(north)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(live, 0);
    assert_eq!(tokens.len(), count);
    assert!(f.jobs(&t, PAT_REVOKE_KIND).await.is_empty());
}
