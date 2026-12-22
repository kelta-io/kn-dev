//! `flows` and `flow-tools` against a real Postgres and the core process (spec p3/02): the field
//! checks answer `400`, the definition's problems `422` at their member, activation needs a
//! runnable flow, and a tenant writes only subflow tools.

use super::*;

fn passing() -> Value {
    json!({"startAt": "Prepare", "states": {
        "Prepare": {"type": "pass", "result": {"ok": true}, "next": "Done"},
        "Done": {"type": "succeed"}
    }})
}

fn flow(name: &str, attributes: Value) -> Value {
    let mut base = json!({
        "name": name,
        "displayName": "Flow",
        "trigger": {"type": "manual", "config": {}},
        "definition": passing(),
    });
    for (key, value) in attributes.as_object().unwrap() {
        base[key] = value.clone();
    }
    json!({"data": {"type": "flows", "attributes": base}})
}

/// `attributes` with `runAs` set to `email`.
fn with_run_as(attributes: &Value, email: &str) -> Value {
    let mut attributes = attributes.clone();
    attributes["runAs"] = json!(email);
    attributes
}

fn tool(attributes: Value) -> Value {
    json!({"data": {"type": "flow-tools", "attributes": attributes}})
}

fn problems(body: &Value) -> Vec<(String, String)> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            (
                error["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
                error["code"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

impl Harness {
    async fn flows(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let path = format!("/{}/api/{rest}", self.a.slug);
        self.call(method, &path, &self.a, Some(self.a.admin), body).await
    }

    /// A trigger type of tenant `a` that needs a run-as user, as a package would install it.
    async fn trigger_type_needing_run_as(&self) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO trigger_type (id, tenant_id, key, display_name, description, config_schema, \
             requires_run_as, run_state, since, updated_at) VALUES (gen_random_uuid(), $1, 'acted', \
             'Acted', 'Needs a run-as user.', '{\"type\": \"object\"}', true, '{\"type\": \"object\"}', \
             'p3/02', now())",
        )
        .bind(self.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    }
    /// A core tool of tenant `a` whose input names a flow by key, as a package would install it.
    async fn tool_naming_a_flow(&self) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO flow_tool (id, tenant_id, key, display_name, kind, input_schema, output_schema, \
             updated_at) VALUES (gen_random_uuid(), $1, 'test.notify', 'Notify', 'core', $2, '{\"type\": \"object\"}', \
             now())",
        )
        .bind(self.a.uuid())
        .bind(
            json!({"type": "object", "properties": {"target": {"type": "object", "properties": {
                "flow": {"type": "string", "x-kn-ref": {"type": "flows", "by": "key", "onDelete": "restrict"}}
            }}}}),
        )
        .execute(&mut admin)
        .await
        .unwrap();
    }
}

/// R1, R13, C4: a manual flow saves inactive by default, and each save is a version.
#[sqlx::test(migrations = false)]
async fn a_manual_flow_saves_and_each_save_is_a_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, made) = h.flows(Method::POST, "flows", Some(flow("greet", json!({})))).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["data"]["attributes"]["active"], json!(false));
    assert_eq!(made["data"]["attributes"]["stepLogging"], json!("full"));
    let id = made["data"]["id"].as_str().unwrap().to_owned();
    let patch = json!({"data": {"type": "flows", "id": id, "attributes": {"description": "Says hello"}}});
    let (status, body) = h.flows(Method::PATCH, &format!("flows/{id}"), Some(patch)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, history) = h.flows(Method::GET, &format!("flows/{id}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert!(history["data"].as_array().unwrap().len() >= 2, "{history}");
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("greet", json!({})))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/name".to_owned(), "unique".to_owned())]
    );
    let (status, body) = h
        .call(
            Method::GET,
            &format!("/{}/api/flows/{id}", h.b.slug),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// C3, C6: the trigger is a field check; the definition's problems are `422` at their member.
#[sqlx::test(migrations = false)]
async fn field_checks_answer_400_and_definition_checks_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let unknown = flow("a", json!({"trigger": {"type": "nightly", "config": {}}}));
    let (status, body) = h.flows(Method::POST, "flows", Some(unknown)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/trigger/type".to_owned(), "reference".to_owned())]
    );
    let config = flow(
        "a",
        json!({"trigger": {"type": "manual", "config": {"cron": "* * * * *"}}}),
    );
    let (status, body) = h.flows(Method::POST, "flows", Some(config)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/trigger/config/cron".to_owned(),
            "additionalProperties".to_owned()
        )]
    );
    let definition = json!({"startAt": "Call", "states": {
        "Call": {"type": "task", "tool": "nope.tool", "next": "Gone"},
        "Lost": {"type": "succeed"}
    }});
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(flow("a", json!({"definition": definition}))),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        problems(&body),
        [
            (
                "/data/attributes/definition/states/Call/next".to_owned(),
                "FLOW_TARGET_UNKNOWN".to_owned()
            ),
            (
                "/data/attributes/definition/states/Call/tool".to_owned(),
                "FLOW_TOOL_UNKNOWN".to_owned()
            ),
            (
                "/data/attributes/definition/states/Lost".to_owned(),
                "FLOW_STATE_UNREACHABLE".to_owned()
            ),
        ]
    );
    let (status, body) = h.flows(Method::GET, "flows", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The seeded flows (p8/25: `core-record-entry-assigned`) are not the refused write's.
    let stored: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|flow| flow["attributes"]["name"].as_str())
        .filter(|name| !name.starts_with("core-"))
        .collect();
    assert!(stored.is_empty(), "a refused write stores nothing: {stored:?}");
}

/// C12: the limits are settings; the tenant's value applies.
#[sqlx::test(migrations = false)]
async fn the_state_limit_is_a_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let body = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "flows.definition.max-states", "value": 1}}});
    let (status, answer) = h.flows(Method::POST, "admin/setting-values", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("big", json!({})))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let error = &body["errors"][0];
    assert_eq!(error["code"], json!("FLOW_LIMIT_EXCEEDED"), "{body}");
    assert_eq!(
        error["source"]["pointer"],
        json!("/data/attributes/definition"),
        "{body}"
    );
    assert_eq!(error["meta"]["limit"], json!(1), "{body}");
    assert_eq!(error["meta"]["setting"], json!("flows.definition.max-states"), "{body}");
}

/// C7: activation of a flow whose trigger type needs a run-as user.
#[sqlx::test(migrations = false)]
async fn refused_without_run_as_when_the_trigger_needs_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.trigger_type_needing_run_as().await;
    let acted = json!({"trigger": {"type": "acted", "config": {}}, "active": true});
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("acted", acted.clone()))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/runAs".to_owned(), "required".to_owned())]
    );
    let nobody = json!({"trigger": {"type": "acted", "config": {}}, "runAs": "nobody@tenant-a.example.com"});
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("acted", nobody))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/runAs".to_owned(), "reference".to_owned())]
    );
    let other = json!({"trigger": {"type": "acted", "config": {}}, "runAs": "admin@tenant-b.example.com"});
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("acted", other))).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "another tenant's user is no user here: {body}"
    );
    let runner = h.user(&h.a, "runner@tenant-a.example.com", "Standard User").await;
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2",
        h.a.uuid(),
        runner,
    )
    .await;
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(flow("acted", with_run_as(&acted, "runner@tenant-a.example.com"))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/runAs".to_owned(), "runAsInactive".to_owned())]
    );
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(flow("acted", with_run_as(&acted, "admin@tenant-a.example.com"))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let manual = flow("manual", json!({"active": true}));
    let (status, body) = h.flows(Method::POST, "flows", Some(manual)).await;
    assert_eq!(status, StatusCode::CREATED, "manual needs no run-as user: {body}");
}

/// Spec p3/13 C5: `layout` is kn-protocol `flow-layout.v1`; a layout outside it is `400` at its
/// pointer with the schema's constraint code, and a valid one is stored as sent.
#[sqlx::test(migrations = false)]
async fn a_layout_outside_its_schema_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let far = json!({"layout": {"version": 1, "positions": {"/states/Done": {"x": 2_000_000, "y": 0}}}});
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("laid", far))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/layout/positions/~1states~1Done/x".to_owned(),
            "maxValue".to_owned()
        )]
    );
    let layout = json!({"version": 1, "positions": {
        "/states/Prepare": {"x": 0, "y": 0},
        "/states/Done": {"x": 0, "y": 120.5}
    }});
    let (status, body) = h
        .flows(Method::POST, "flows", Some(flow("laid", json!({"layout": layout}))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["layout"], layout);
}

/// Spec p3/13 C10, D6: whether a flow declares `inputSchema` is its trigger type's
/// `inputSchemaAllowed`; `manual` allows it, a type that supplies the input refuses it.
#[sqlx::test(migrations = false)]
async fn input_schema_follows_the_trigger_type(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.trigger_type_needing_run_as().await;
    let schema = json!({"type": "object", "properties": {"amount": {"type": "number"}}});
    let acted = json!({"trigger": {"type": "acted", "config": {}}, "inputSchema": schema});
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("acted", acted))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/inputSchema".to_owned(),
            "inputSchemaNotAllowed".to_owned()
        )]
    );
    let manual = flow("manual", json!({"inputSchema": schema}));
    let (status, body) = h.flows(Method::POST, "flows", Some(manual)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C9, C11: a subflow tool names an existing flow with an input schema; the flow is kept while
/// the tool names it; an active flow may call it (slice p3/03); packages own every other kind.
#[sqlx::test(migrations = false)]
async fn subflow_tool_names_an_existing_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("child", json!({})))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let child = body["data"]["id"].as_str().unwrap().to_owned();

    let core = tool(json!({"key": "tenant.core", "displayName": "Core", "kind": "core",
        "inputSchema": {"type": "object"}, "outputSchema": {"type": "object"}}));
    let (status, body) = h.flows(Method::POST, "flow-tools", Some(core)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let refused = tool(
        json!({"key": "child.run", "displayName": "Child", "kind": "flow", "flow": "child",
        "inputSchema": {"type": "object"}}),
    );
    let (status, body) = h.flows(Method::POST, "flow-tools", Some(refused)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [
            ("/data/attributes/key".to_owned(), "toolKeyReserved".to_owned()),
            (
                "/data/attributes/inputSchema".to_owned(),
                "toolSchemaFromFlow".to_owned()
            ),
            ("/data/attributes/flow".to_owned(), "flowInputSchemaMissing".to_owned()),
        ]
    );
    let missing = tool(json!({"key": "tenant.gone", "displayName": "Gone", "kind": "flow", "flow": "gone"}));
    let (status, body) = h.flows(Method::POST, "flow-tools", Some(missing)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [("/data/attributes/flow".to_owned(), "reference".to_owned())]
    );

    let schema = json!({"data": {"type": "flows", "id": child, "attributes": {
        "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}}}});
    let (status, body) = h.flows(Method::PATCH, &format!("flows/{child}"), Some(schema)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let subflow = tool(json!({"key": "tenant.child", "displayName": "Child", "kind": "flow", "flow": "child"}));
    let (status, body) = h.flows(Method::POST, "flow-tools", Some(subflow)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let calls = |active: bool, parameters: Value| {
        flow(
            "parent",
            json!({"active": active, "definition": {"startAt": "Call", "states": {
                "Call": {"type": "task", "tool": "tenant.child", "parameters": parameters, "end": true}
            }}}),
        )
    };
    let (status, body) = h
        .flows(Method::POST, "flows", Some(calls(false, json!({"name": 7}))))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/definition/states/Call/parameters/name".to_owned(),
            "FLOW_PARAMETERS_INVALID".to_owned()
        )]
    );
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(calls(true, json!({"name.$": "$.input.name"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "subflow tools run since p3/03: {body}");

    let unset = json!({"data": {"type": "flows", "id": child, "attributes": {"inputSchema": null}}});
    let (status, body) = h.flows(Method::PATCH, &format!("flows/{child}"), Some(unset)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/inputSchema".to_owned(),
            "flowInputSchemaMissing".to_owned()
        )]
    );
    let (status, body) = h.flows(Method::DELETE, &format!("flows/{child}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("IN_USE"), "{body}");
}

/// R12: a member reads and writes no flow; every API caller reads the trigger types.
#[sqlx::test(migrations = false)]
async fn flows_need_manage_workflows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let path = format!("/{}/api/flows", h.a.slug);
    let (status, body) = h.call(Method::GET, &path, &h.a, Some(member), None).await;
    assert!(
        [StatusCode::FORBIDDEN, StatusCode::NOT_FOUND].contains(&status),
        "{status} {body}"
    );
    let (status, body) = h
        .call(Method::POST, &path, &h.a, Some(member), Some(flow("mine", json!({}))))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let types = format!("/{}/api/trigger-types?filter[key]=manual", h.a.slug);
    let (status, body) = h.call(Method::GET, &types, &h.a, Some(member), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["requiresRunAs"], json!(false), "{body}");
}

/// C2, C3: a literal parameter that the tool's `inputSchema` marks `x-kn-ref` is a reference: a
/// missing target is `400 reference` at its pointer, and the target is kept while the flow names
/// it. A query in its place, at any depth, waits for the run.
#[sqlx::test(migrations = false)]
async fn literal_parameters_are_references(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.tool_naming_a_flow().await;
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("target", json!({})))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let target = body["data"]["id"].as_str().unwrap().to_owned();
    let calling = |parameters: Value| {
        json!({"definition": {"startAt": "T", "states": {
            "T": {"type": "task", "tool": "test.notify", "parameters": parameters, "end": true}
        }}})
    };
    let missing = calling(json!({"target": {"flow": "nowhere"}}));
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("caller", missing))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        problems(&body),
        [(
            "/data/attributes/definition/states/T/parameters/target/flow".to_owned(),
            "reference".to_owned()
        )]
    );
    let query = calling(json!({"target": {"flow.$": "$.input.flow"}}));
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("asking", query))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let literal = calling(json!({"target": {"flow": "target"}}));
    let (status, body) = h.flows(Method::POST, "flows", Some(flow("caller", literal))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.flows(Method::DELETE, &format!("flows/{target}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("IN_USE"), "{body}");
}

/// p3/06 C16 (spec p2/31 R21, R49): `runAs` is an access attribute, since a run acts with that
/// user's permissions, so a PAT sets or changes it only with the tenant's consent.
#[sqlx::test(migrations = false)]
async fn run_as_is_an_access_attribute(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = api_path(&h.a, "flows");
    let refused = (StatusCode::FORBIDDEN, "DESTRUCTIVE_NEEDS_SESSION");
    let plain = flow("plain", json!({}));
    let (status, body) = super::apply_prereqs::pat(&h, Method::POST, &path, &h.a, h.a.admin, Some(plain)).await;
    assert_eq!(status, StatusCode::CREATED, "no access change: {body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let acting = flow("acting", json!({"runAs": "admin@tenant-a.example.com"}));
    let (status, body) = super::apply_prereqs::pat(&h, Method::POST, &path, &h.a, h.a.admin, Some(acting)).await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let change = json!({"data": {"type": "flows", "id": id, "attributes": {"runAs": "admin@tenant-a.example.com"}}});
    let item = format!("{path}/{id}");
    let (status, body) =
        super::apply_prereqs::pat(&h, Method::PATCH, &item, &h.a, h.a.admin, Some(change.clone())).await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let (status, body) = h.flows(Method::PATCH, &format!("flows/{id}"), Some(change)).await;
    assert_eq!(status, StatusCode::OK, "a session sets it: {body}");
}

/// p3/06 C17 (c), C7, D15: a flow that runs as another user needs the writer's profile to give
/// every grant that user's profile gives, on a create and on any later edit; the writer itself and
/// the same profile always pass. A writer who cannot read users writes no flow.
#[sqlx::test(migrations = false)]
async fn running_as_another_user_needs_their_rights(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": "Flow Author"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    // Kn-dev spec p8/23 R11: a record action may name a flow, so a flow write reads record
    // actions too, which needs `VIEW_SETUP`.
    for permission in ["MANAGE_WORKFLOWS", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let flows = h.collection_id(&h.a, "flows").await;
    let object = json!({"profileId": profile, "collectionId": flows,
        "canCreate": true, "canRead": true, "canEdit": true});
    let (status, body) = h.post(&h.a, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The flow checks read users' email, status and profile, and the message templates a task
    // names (spec p2/24 §1, kn-dev spec p3/10 C8): a writer who cannot read both writes no flow.
    for readable in ["users", "message-templates"] {
        let collection = h.collection_id(&h.a, readable).await;
        let (status, body) = h
            .post(
                &h.a,
                admin,
                "profile-object-permissions",
                json!({"profileId": profile, "collectionId": collection, "canRead": true}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let author = h.user(&h.a, "author@tenant-a.example.com", "Flow Author").await;
    h.user(&h.a, "peer@tenant-a.example.com", "Flow Author").await;
    let path = format!("/{}/api/flows", h.a.slug);
    let as_author = |body: Value| h.call(Method::POST, &path, &h.a, Some(author), Some(body));
    let refused = [("/data/attributes/runAs".to_owned(), "runAsNotPermitted".to_owned())];
    let blind = h.blind_author("flows").await;
    let (status, body) = h
        .call(Method::POST, &path, &h.a, Some(blind), Some(flow("blind", json!({}))))
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "MANAGE_WORKFLOWS without users read: {body}"
    );

    let (status, body) = as_author(flow("as-admin", json!({"runAs": "admin@tenant-a.example.com"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(problems(&body), refused);
    let (status, body) = as_author(flow("as-self", json!({"runAs": "author@tenant-a.example.com"}))).await;
    assert_eq!(status, StatusCode::CREATED, "the writer itself: {body}");
    let (status, body) = as_author(flow("as-peer", json!({"runAs": "peer@tenant-a.example.com"}))).await;
    assert_eq!(status, StatusCode::CREATED, "the same profile: {body}");

    // The admin's profile covers the author's; an edit by the author of a flow that runs as the
    // admin is refused even when it leaves `runAs` alone.
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(flow("admins", json!({"runAs": "admin@tenant-a.example.com"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let admins = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .flows(
            Method::POST,
            "flows",
            Some(flow("authors", json!({"runAs": "author@tenant-a.example.com"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let edit = json!({"data": {"type": "flows", "id": admins, "attributes": {"description": "Changed"}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("{path}/{admins}"),
            &h.a,
            Some(author),
            Some(edit),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(problems(&body), refused);
}
