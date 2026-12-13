//! `kn-core events dead` (spec p1/05, p2/11): the dead letters of the work consumers. A replay
//! publishes the message unchanged, with its id and digest, so the writer treats it as the original
//! event; each replay and discard writes a `security` line. Rows are read one tenant at a time
//! (rule 4), the platform's in one labelled transaction.
//!
//! A module delivery's row (kn-dev spec p4/05 C18) is replayed and discarded by the functions the
//! API routes use, `core_modules::dead`: the replay is an outbox row committed with the delete, so
//! the running core's relay publishes it to the install's subject with `Kn-Delivery-Id` kept, a new
//! `Nats-Msg-Id` and `Kn-Replayed-At`.

use std::io::Write;
use std::time::Duration;

use async_nats::HeaderMap;
use core_tenancy::registry::read_all;
use kn_db::{Db, TenantScope};
use kn_nats::{Nats, NatsOptions};
use kn_service::BoxError;
use serde_json::Value;
use uuid::Uuid;

use crate::cli::DeadCommand;

const PLATFORM_TX: &str = "events-dead";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

const LIST: &str = "SELECT id, subject, event_id, deliveries, last_error, created_at::text FROM event_dead_letter \
     ORDER BY created_at, id LIMIT $1";
const LIST_PLATFORM: &str = "SELECT id, subject, event_id, deliveries, last_error, created_at::text \
     FROM platform_event_dead_letter ORDER BY created_at, id LIMIT $1";
const FIND: &str = "SELECT subject, headers, payload FROM event_dead_letter WHERE id = $1";
const IS_MODULE: &str = "SELECT tenant_module_id IS NOT NULL FROM event_dead_letter WHERE id = $1";
const FIND_PLATFORM: &str = "SELECT subject, headers, payload FROM platform_event_dead_letter WHERE id = $1";
const DELETE: &str = "DELETE FROM event_dead_letter WHERE id = $1";
const DELETE_PLATFORM: &str = "DELETE FROM platform_event_dead_letter WHERE id = $1";

type Row = (Uuid, String, Option<Uuid>, i32, String, String);
type Found = (String, Value, Vec<u8>);

/// Every tenant's scope, oldest first.
async fn scopes(db: &Db) -> Result<Vec<TenantScope>, BoxError> {
    let mut tx = db.begin_platform(PLATFORM_TX).await?;
    let tenants = read_all(&mut tx).await?;
    tx.commit().await?;
    Ok(tenants.iter().map(|tenant| tenant.scope()).collect())
}

/// Lists the rows; answers whether the command did what it asked.
async fn list(db: &Db, limit: i64, out: &mut dyn Write) -> Result<bool, BoxError> {
    let mut rows: Vec<(String, Row)> = Vec::new();
    let mut tx = db.begin_platform(PLATFORM_TX).await?;
    let platform: Vec<Row> = sqlx::query_as(LIST_PLATFORM).bind(limit).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    rows.extend(platform.into_iter().map(|row| ("-".to_owned(), row)));
    for scope in scopes(db).await? {
        let mut tx = db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
            .await?;
        let found: Vec<Row> = sqlx::query_as(LIST).bind(limit).fetch_all(tx.conn()).await?;
        tx.commit().await?;
        rows.extend(found.into_iter().map(|row| (scope.id().to_string(), row)));
    }
    rows.sort_by(|(_, a), (_, b)| (&a.5, a.0).cmp(&(&b.5, b.0)));
    rows.truncate(usize::try_from(limit).unwrap_or(0));
    writeln!(out, "id\ttenant\tsubject\tevent\tdeliveries\tcreated_at\treason")?;
    for (tenant, (id, subject, event, deliveries, error, created)) in &rows {
        let event = event.map_or_else(|| "-".to_owned(), |e| e.to_string());
        writeln!(
            out,
            "{id}\t{tenant}\t{subject}\t{event}\t{deliveries}\t{created}\t{error}"
        )?;
    }
    Ok(true)
}

/// Where a dead letter lives.
enum Home {
    Platform,
    Tenant(TenantScope),
}

async fn locate(db: &Db, id: Uuid) -> Result<Option<(Home, Found)>, BoxError> {
    let mut tx = db.begin_platform(PLATFORM_TX).await?;
    let found: Option<Found> = sqlx::query_as(FIND_PLATFORM).bind(id).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    if let Some(found) = found {
        return Ok(Some((Home::Platform, found)));
    }
    for scope in scopes(db).await? {
        let mut tx = db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
            .await?;
        let found: Option<Found> = sqlx::query_as(FIND).bind(id).fetch_optional(tx.conn()).await?;
        tx.commit().await?;
        if let Some(found) = found {
            return Ok(Some((Home::Tenant(scope), found)));
        }
    }
    Ok(None)
}

async fn delete(db: &Db, home: &Home, id: Uuid) -> Result<(), BoxError> {
    match home {
        Home::Platform => {
            let mut tx = db.begin_platform(PLATFORM_TX).await?;
            sqlx::query(DELETE_PLATFORM).bind(id).execute(tx.conn()).await?;
            tx.commit().await?;
        }
        Home::Tenant(scope) => {
            let mut tx = db
                .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
                .await?;
            sqlx::query(DELETE).bind(id).execute(tx.conn()).await?;
            tx.commit().await?;
        }
    }
    Ok(())
}

async fn publish(nats: &kn_config::Nats, binary: &'static str, found: Found) -> Result<(), BoxError> {
    let (subject, headers, payload) = found;
    let mut map = HeaderMap::new();
    if let Value::Object(entries) = headers {
        for (name, value) in entries {
            if let Value::String(value) = value {
                map.insert(name.as_str(), value.as_str());
            }
        }
    }
    let connection = Nats::connect(nats, binary, NatsOptions::default())?;
    connection.wait_connected(CONNECT_TIMEOUT).await?;
    let sent = connection
        .jetstream()
        .publish_with_headers(subject, map, payload.into())
        .await;
    let acked = match sent {
        Ok(ack) => ack.await.map(drop).map_err(BoxError::from),
        Err(e) => Err(BoxError::from(e)),
    };
    if let Err(error) = connection.drain(DRAIN_TIMEOUT).await {
        tracing::warn!(%error, "NATS drain failed");
    }
    acked
}

/// Whether row `id` of `scope` is a module delivery's (kn-dev spec p4/05 C16).
async fn is_module(db: &Db, scope: &TenantScope, id: Uuid) -> Result<bool, BoxError> {
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
        .await?;
    let found: Option<bool> = sqlx::query_scalar(IS_MODULE).bind(id).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    Ok(found.unwrap_or(false))
}

/// C18: the module delivery enqueued on core's outbox with the row's delete, in one transaction.
async fn replay_module(db: &Db, scope: &TenantScope, id: Uuid) -> Result<(), BoxError> {
    let outbox = kn_outbox::Outbox::new();
    outbox.load(db).await?;
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
        .await?;
    let pending = core_modules::dead::replay(&mut tx, &outbox, id).await?;
    let receipt = pending.receipt;
    outbox.commit(tx, vec![receipt]).await?;
    Ok(())
}

/// `events dead …`: `true` when it did what it asked.
pub async fn run(
    db: &Db,
    nats: &kn_config::Nats,
    binary: &'static str,
    command: DeadCommand,
    out: &mut dyn Write,
) -> Result<bool, BoxError> {
    match command {
        DeadCommand::List { limit } => list(db, limit, out).await,
        DeadCommand::Replay { id } => {
            let Some((home, found)) = locate(db, id).await? else {
                writeln!(out, "no dead letter {id}")?;
                return Ok(false);
            };
            if let Home::Tenant(scope) = &home
                && is_module(db, scope, id).await?
            {
                replay_module(db, scope, id).await?;
            } else {
                publish(nats, binary, found).await?;
                delete(db, &home, id).await?;
            }
            tracing::info!(target: "security", action = "event.dead-letter.replay", %id, "dead letter replayed");
            writeln!(out, "replayed {id}")?;
            Ok(true)
        }
        DeadCommand::Discard { id } => {
            let Some((home, _)) = locate(db, id).await? else {
                writeln!(out, "no dead letter {id}")?;
                return Ok(false);
            };
            match &home {
                Home::Tenant(scope) if is_module(db, scope, id).await? => {
                    let mut tx = db
                        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit_writer/dead"))
                        .await?;
                    core_modules::dead::discard(&mut tx, id).await?;
                    tx.commit().await?;
                }
                _ => delete(db, &home, id).await?,
            }
            tracing::info!(target: "security", action = "event.dead-letter.discard", %id, "dead letter discarded");
            writeln!(out, "discarded {id}")?;
            Ok(true)
        }
    }
}
