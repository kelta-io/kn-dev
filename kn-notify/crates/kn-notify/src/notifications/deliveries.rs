//! The delivery log across channels (kn-dev spec p10/13 R43, R44): a read of `notify.delivery_v`,
//! the view over `email_message`, `push_message` and `channel_message`. No rendered part,
//! variable, address or device token is a column of it, so none can be served.

use kn_db::TenantTx;
use serde_json::{Value, json};
use sqlx::Row as _;
use uuid::Uuid;

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// The most rows of a page.
pub const MAX_PAGE: i64 = 200;
/// The page size when none is asked.
pub const DEFAULT_PAGE: i64 = 20;

/// The filters of one read.
#[derive(Debug, Default)]
pub struct Query {
    /// A member's own deliveries only (the caller's id), else the filter's `recipient`.
    pub recipient: Option<Uuid>,
    /// Channel keys.
    pub channels: Option<Vec<String>>,
    /// Statuses.
    pub statuses: Option<Vec<String>>,
    /// Template keys.
    pub templates: Option<Vec<String>>,
    /// `createdAt >=`, epoch microseconds.
    pub from_us: Option<i64>,
    /// `createdAt <`, epoch microseconds.
    pub to_us: Option<i64>,
    /// Oldest first.
    pub ascending: bool,
    /// The cursor: `(created_us, id)` of the last row served.
    pub after: Option<(i64, Uuid)>,
    /// The page size.
    pub size: i64,
}

fn list_of(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}

impl Query {
    /// Reads the query string; an error is the member's pointer name and a text. A member
    /// (`reader` false) is always narrowed to themself and cannot filter on `recipient`.
    pub fn parse(query: &str, caller: Uuid, reader: bool) -> Result<Self, (String, &'static str)> {
        let mut found = Self {
            size: DEFAULT_PAGE,
            ..Self::default()
        };
        let mut asked: Option<Uuid> = None;
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            let bad = |text: &'static str| (name.to_string(), text);
            match name.as_ref() {
                "filter[channel]" => found.channels = Some(list_of(&value)),
                "filter[status]" => found.statuses = Some(list_of(&value)),
                "filter[templateKey]" => found.templates = Some(list_of(&value)),
                "filter[recipient]" => {
                    asked = Some(Uuid::parse_str(&value).map_err(|_| bad("A user id"))?);
                }
                "filter[createdAt][gte]" | "filter[createdAt][lt]" => {
                    let at = value
                        .parse::<jiff::Timestamp>()
                        .map_err(|_| bad("A date-time"))?;
                    if name.ends_with("[gte]") {
                        found.from_us = Some(at.as_microsecond());
                    } else {
                        found.to_us = Some(at.as_microsecond());
                    }
                }
                "sort" => match value.as_ref() {
                    "-createdAt" => found.ascending = false,
                    "createdAt" => found.ascending = true,
                    _ => return Err(bad("Sort by createdAt or -createdAt")),
                },
                "page[size]" => {
                    found.size = value
                        .parse::<i64>()
                        .ok()
                        .filter(|size| (1..=MAX_PAGE).contains(size))
                        .ok_or_else(|| bad("One to 200"))?;
                }
                "page[after]" => {
                    let (micros, id) = value.split_once('.').ok_or_else(|| bad("A cursor"))?;
                    found.after = Some((
                        micros.parse().map_err(|_| bad("A cursor"))?,
                        Uuid::parse_str(id).map_err(|_| bad("A cursor"))?,
                    ));
                }
                _ => return Err(bad("Unsupported parameter")),
            }
        }
        found.recipient = if reader { asked } else { Some(caller) };
        if !reader && asked.is_some_and(|asked| asked != caller) {
            // A member's filter on another user matches nothing, as the rest of the API does.
            found.recipient = Some(Uuid::nil());
        }
        Ok(found)
    }
}

/// One row of the log.
pub struct Row {
    /// The delivery.
    pub id: Uuid,
    /// The channel key.
    pub channel: String,
    /// The status (R44).
    pub status: String,
    /// Why it was skipped.
    pub skip_reason: Option<String>,
    /// The provider's name.
    pub provider: Option<String>,
    /// The category.
    pub category: Option<String>,
    /// The template.
    pub template_key: String,
    /// The locale.
    pub locale: String,
    /// Attempts made.
    pub attempts: i32,
    /// The last error code.
    pub last_error: Option<String>,
    /// Epoch microseconds.
    pub created_us: i64,
    /// Epoch microseconds.
    pub sent_us: Option<i64>,
    /// Epoch microseconds.
    pub delivered_us: Option<i64>,
    /// The user it went to.
    pub recipient: Option<Uuid>,
    /// The notification it belongs to.
    pub notification: Option<Uuid>,
}

macro_rules! columns {
    () => {
        "id, channel, status, skip_reason, provider, category, template_key, locale, attempts, last_error, (extract(epoch from created_at)*1000000)::bigint AS created_us, (extract(epoch from sent_at)*1000000)::bigint AS sent_us, (extract(epoch from delivered_at)*1000000)::bigint AS delivered_us, recipient, notification_id"
    };
}

macro_rules! page_sql {
    ($cmp:literal, $order:literal) => {
        concat!(
            "SELECT ", columns!(), " FROM notify.delivery_v WHERE tenant_id=$1 AND NOT unlisted AND ($2::uuid IS NULL OR recipient=$2) AND ($3::text[] IS NULL OR channel = ANY($3)) AND ($4::text[] IS NULL OR status = ANY($4)) AND ($5::text[] IS NULL OR template_key = ANY($5)) AND ($6::bigint IS NULL OR (extract(epoch from created_at)*1000000)::bigint >= $6) AND ($7::bigint IS NULL OR (extract(epoch from created_at)*1000000)::bigint < $7) AND ($8::bigint IS NULL OR ((extract(epoch from created_at)*1000000)::bigint, id) ",
            $cmp, " ($8, $9)) ORDER BY created_at ", $order, ", id ", $order, " LIMIT $10"
        )
    };
}

fn row(row: &sqlx::postgres::PgRow) -> Result<Row, sqlx::Error> {
    Ok(Row {
        id: row.try_get("id")?,
        channel: row.try_get("channel")?,
        status: row.try_get("status")?,
        skip_reason: row.try_get("skip_reason")?,
        provider: row.try_get("provider")?,
        category: row.try_get("category")?,
        template_key: row.try_get("template_key")?,
        locale: row.try_get("locale")?,
        attempts: row.try_get("attempts")?,
        last_error: row.try_get("last_error")?,
        created_us: row.try_get("created_us")?,
        sent_us: row.try_get("sent_us")?,
        delivered_us: row.try_get("delivered_us")?,
        recipient: row.try_get("recipient")?,
        notification: row.try_get("notification_id")?,
    })
}

/// One page, one row more than asked so the caller knows whether there is a next.
pub async fn list(tx: &mut TenantTx<'_>, query: &Query) -> Result<Vec<Row>, Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = if query.ascending {
        page_sql!(">", "ASC")
    } else {
        page_sql!("<", "DESC")
    };
    let rows = sqlx::query(sql)
        .bind(tenant)
        .bind(query.recipient)
        .bind(query.channels.as_deref())
        .bind(query.statuses.as_deref())
        .bind(query.templates.as_deref())
        .bind(query.from_us)
        .bind(query.to_us)
        .bind(query.after.map(|(at, _)| at))
        .bind(query.after.map_or_else(Uuid::nil, |(_, id)| id))
        .bind(query.size + 1)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| row(r).map_err(Error::from)).collect()
}

/// One delivery; with `only` set, the caller's own (another user's is absent: `404`).
pub async fn one(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    only: Option<Uuid>,
) -> Result<Option<Row>, Error> {
    let tenant = tx.tenant().as_uuid();
    let found = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM notify.delivery_v WHERE tenant_id=$1 AND id=$2 AND NOT unlisted AND ($3::uuid IS NULL OR recipient=$3)"
    ))
    .bind(tenant)
    .bind(id)
    .bind(only)
    .fetch_optional(tx.conn())
    .await?;
    found
        .as_ref()
        .map(|r| row(r).map_err(Error::from))
        .transpose()
}

fn time(us: i64) -> Value {
    jiff::Timestamp::from_microsecond(us).map_or(Value::Null, |at| Value::String(at.to_string()))
}

/// The `deliveries` resource (R43): no rendered part, variable, address or token.
pub fn resource(row: &Row, slug: &str) -> Value {
    json!({
        "type": "deliveries",
        "id": row.id,
        "attributes": {
            "channel": row.channel,
            "status": row.status,
            "skipReason": row.skip_reason,
            "provider": row.provider,
            "category": row.category,
            "templateKey": row.template_key,
            "locale": row.locale,
            "attempts": row.attempts,
            "lastError": row.last_error,
            "createdAt": time(row.created_us),
            "sentAt": row.sent_us.map_or(Value::Null, time),
            "deliveredAt": row.delivered_us.map_or(Value::Null, time),
        },
        "relationships": {
            "recipient": {"data": row.recipient.map(|id| json!({"type": "users", "id": id}))},
            "notification": {"data": row.notification.map(|id| json!({"type": "notifications-send", "id": id}))},
        },
        "links": {"self": format!("/{slug}/api/notify/deliveries/{}", row.id)},
    })
}

/// The page's resources and the cursor of the next page, if the read found one more row.
pub fn resources(rows: &[Row], slug: &str, size: i64) -> (Vec<Value>, Option<String>) {
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let page = &rows[..rows.len().min(size)];
    let next = (rows.len() > size)
        .then(|| {
            page.last()
                .map(|last| format!("{}.{}", last.created_us, last.id))
        })
        .flatten();
    (page.iter().map(|r| resource(r, slug)).collect(), next)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// R43: a member is narrowed to themself and cannot look at another user; a reader may.
    #[test]
    fn a_member_sees_only_their_own() {
        let me = Uuid::now_v7();
        let other = Uuid::now_v7();
        let member = Query::parse(&format!("filter[recipient]={other}"), me, false).unwrap();
        assert_eq!(member.recipient, Some(Uuid::nil()));
        assert_eq!(Query::parse("", me, false).unwrap().recipient, Some(me));
        assert_eq!(
            Query::parse(&format!("filter[recipient]={other}"), me, true)
                .unwrap()
                .recipient,
            Some(other)
        );
        assert_eq!(Query::parse("", me, true).unwrap().recipient, None);
    }

    /// R43: the filters, sort and cursor read; anything else is refused at its name.
    #[test]
    fn filters_sort_and_cursor() {
        let me = Uuid::now_v7();
        let id = Uuid::now_v7();
        let query = Query::parse(
            &format!("filter[channel]=sms,push&filter[status]=SENT&sort=createdAt&page[size]=5&page[after]=12.{id}"),
            me,
            true,
        )
        .unwrap();
        assert_eq!(
            query.channels,
            Some(vec!["sms".to_owned(), "push".to_owned()])
        );
        assert!(query.ascending);
        assert_eq!(query.size, 5);
        assert_eq!(query.after, Some((12, id)));
        for bad in [
            "page[size]=0",
            "page[size]=201",
            "sort=status",
            "nope=1",
            "page[after]=x",
            "filter[createdAt][gte]=yesterday",
        ] {
            assert!(Query::parse(bad, me, true).is_err(), "{bad}");
        }
    }

    /// R43: one row more than asked makes the next cursor; the resource has no content member.
    #[test]
    fn paging_and_no_content() {
        let make = |n: i64| Row {
            id: Uuid::now_v7(),
            channel: "sms".into(),
            status: "SENT".into(),
            skip_reason: None,
            provider: Some("texting".into()),
            category: Some("account".into()),
            template_key: "a.b".into(),
            locale: "en".into(),
            attempts: 1,
            last_error: None,
            created_us: n,
            sent_us: Some(n),
            delivered_us: None,
            recipient: Some(Uuid::now_v7()),
            notification: Some(Uuid::now_v7()),
        };
        let rows = [make(3), make(2), make(1)];
        let (data, next) = resources(&rows, "acme", 2);
        assert_eq!(data.len(), 2);
        assert_eq!(next, Some(format!("2.{}", rows[1].id)));
        assert!(resources(&rows[..2], "acme", 2).1.is_none());
        let attributes = data[0]["attributes"].as_object().unwrap();
        for forbidden in [
            "payload",
            "variables",
            "to",
            "address",
            "token",
            "text",
            "body",
            "title",
            "subject",
        ] {
            assert!(!attributes.contains_key(forbidden), "{forbidden}");
        }
    }
}
