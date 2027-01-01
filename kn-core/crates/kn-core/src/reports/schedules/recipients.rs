//! Whom a schedule reaches (kn-dev spec p11/06 R2 to R4, R14): who may be named, the people behind a
//! profile and an org node at each run, where each of them works, and what is known of them before
//! anything is read.

use std::collections::BTreeMap;

use core_api::error::ApiError;
use core_authz::sharing::{self, Person};
use core_identity_data::assignments::{self, Working};
use kn_db::TenantTx;
use uuid::Uuid;

use super::super::rules::{self, REPORTS};
use super::super::{Records, internal};
use super::form::{Data, Recipient};
use super::store::{self, Schedule};

/// One who gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Who {
    User(Uuid),
    Address(String),
    Chat(String),
}

/// One who gets it, where they work for this one (R4).
#[derive(Clone, Debug)]
pub(super) struct Reached {
    pub(super) who: Who,
    pub(super) node: Option<Uuid>,
    pub(super) assignment: Option<Uuid>,
    profile: Option<Uuid>,
    internal: bool,
    /// Whether they are a member no more.
    gone: bool,
    /// Node before profile before name.
    rank: u8,
}

impl Reached {
    fn outside(who: Who) -> Reached {
        Reached {
            who,
            node: None,
            assignment: None,
            profile: None,
            internal: false,
            gone: false,
            rank: 0,
        }
    }

    fn working(person: &Working, rank: u8) -> Reached {
        Reached {
            who: Who::User(person.user_id),
            node: Some(person.node_id),
            assignment: Some(person.assignment_id),
            profile: Some(person.profile_id),
            internal: !person.portal,
            gone: false,
            rank,
        }
    }

    pub(super) fn user(&self) -> Option<Uuid> {
        match self.who {
            Who::User(user) => Some(user),
            _ => None,
        }
    }
}

/// Whose schedule it is, and where they made it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Owner {
    pub(super) user: Uuid,
    pub(super) node: Uuid,
    pub(super) assignment: Option<Uuid>,
}

/// The places of `recipients` that the caller of `tx` may not name: a share would refuse them too
/// (R2). `tx` is bound where they work.
pub(super) async fn not_nameable(
    tx: &mut TenantTx<'_>,
    owner: Uuid,
    recipients: &[Recipient],
) -> Result<Vec<usize>, ApiError> {
    let everyone = tx.tenant().as_uuid();
    let mut out = Vec::new();
    for (place, recipient) in recipients.iter().enumerate() {
        let may = match recipient {
            Recipient::User(id) if *id == owner => true,
            Recipient::User(id) => rules::may_name(tx, "user", *id).await?,
            Recipient::Profile(id) => rules::may_name(tx, "profile", *id).await?,
            Recipient::Node { id, .. } => *id != everyone && rules::may_name(tx, "orgNode", *id).await?,
            Recipient::Address(_) | Recipient::Chat(_) => true,
        };
        if !may {
            out.push(place);
        }
    }
    Ok(out)
}

/// A person named themself: in the place they used last (p9/02 R15).
async fn named(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Reached, sqlx::Error> {
    let row: Option<(bool, bool, Option<Uuid>)> = sqlx::query_as(
        "SELECT status = 'ACTIVE', user_type = 'PORTAL', profile_id FROM platform_user \
         WHERE tenant_id = $1 AND id = $2 AND user_type IN ('INTERNAL', 'PORTAL')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    let (is_active, is_portal, profile) = row.unwrap_or((false, false, None));
    let place = assignments::live_of(tx, user).await?.into_iter().next();
    let root = tx.tenant().as_uuid();
    Ok(Reached {
        who: Who::User(user),
        node: Some(place.as_ref().map_or(root, |place| place.org_node_id)),
        assignment: place.as_ref().map(|place| place.id),
        profile: place.map(|place| place.profile_id).or(profile),
        internal: !is_portal,
        gone: !is_active,
        rank: 1,
    })
}

/// Everyone `recipients` reach now, each once: the owner first, then as they are named. More than
/// `most` is for the caller to refuse; no more than that many of one profile or node are read.
/// `tx` sees the whole workspace.
pub(super) async fn reached(
    tx: &mut TenantTx<'_>,
    owner: Owner,
    recipients: &[Recipient],
    most: u64,
) -> Result<Vec<Reached>, sqlx::Error> {
    let most = i64::try_from(most).unwrap_or(i64::MAX).saturating_add(1);
    let mut out: Vec<Reached> = Vec::new();
    let mut places: BTreeMap<Uuid, usize> = BTreeMap::new();
    for recipient in recipients {
        let found = match recipient {
            Recipient::User(user) => vec![named(tx, *user).await?],
            Recipient::Profile(profile) => {
                let people = assignments::with_profile(tx, *profile, most).await?;
                people.iter().map(|person| Reached::working(person, 2)).collect()
            }
            Recipient::Node { id, below } => {
                let people = assignments::at_node(tx, *id, *below, most).await?;
                people.iter().map(|person| Reached::working(person, 3)).collect()
            }
            Recipient::Address(address) => vec![Reached::outside(Who::Address(address.clone()))],
            Recipient::Chat(target) => vec![Reached::outside(Who::Chat(target.clone()))],
        };
        for mut one in found {
            let Some(user) = one.user() else {
                out.push(one);
                continue;
            };
            if user == owner.user {
                (one.node, one.assignment) = (Some(owner.node), owner.assignment);
            }
            match places.get(&user) {
                Some(place) if out[*place].rank >= one.rank => {}
                Some(place) => out[*place] = one,
                None => {
                    places.insert(user, out.len());
                    out.push(one);
                }
            }
        }
    }
    // What the owner sees of a run must not wait for the others, and so say how long they took.
    if let Some(place) = places.get(&owner.user) {
        let own = out.remove(*place);
        out.insert(0, own);
    }
    Ok(out)
}

/// The report a schedule sends.
#[derive(Clone, Copy, Debug)]
pub(super) struct Report {
    pub(super) id: Uuid,
    pub(super) owner: Option<Uuid>,
}

/// Whether `reached` can open `report`, as a word of advice: the gate decides when it is read.
pub(super) async fn opens(
    records: &Records,
    tx: &mut TenantTx<'_>,
    reached: &Reached,
    report: Report,
) -> Result<bool, ApiError> {
    let (Some(user), Some(node)) = (reached.user(), reached.node) else {
        return Ok(false);
    };
    let reports = records.engine().pipeline().registry().get(REPORTS);
    let Some(rule) = reports.and_then(|reports| reports.sharing.as_deref()) else {
        return Ok(false);
    };
    let person = Person {
        user,
        profile: reached.profile,
        internal: reached.internal,
        node,
    };
    Ok(!reached.gone && sharing::opens(tx, rule, &person, report.id, report.owner).await?)
}

/// What of a delivery is known before anything is read: the same whoever's figures it is about, so
/// its owner may see it (R13).
pub(super) struct Known {
    /// Why nothing goes to them.
    pub(super) reason: Option<&'static str>,
    /// Whether mail to them is being refused (R14).
    pub(super) refused: bool,
}

/// Whether every one of `channels` is off for `user` (K4): kn-notify's own order, a category nobody
/// can switch off, the message, the category, its default, the channel's.
const SWITCHED_OFF: &str = "SELECT NOT coalesce(bool_or(coalesce(g.mandatory, false) OR coalesce(t.enabled, k.enabled, \
     (g.defaults ->> c.key)::boolean, c.default_enabled)), true) \
     FROM notification_channel c \
     LEFT JOIN notification_category g ON g.tenant_id = c.tenant_id AND g.key = 'reports' \
     LEFT JOIN notification_preference t ON t.tenant_id = c.tenant_id AND t.user_id = $2 \
         AND t.event = 'report.delivery' AND t.channel = c.key \
     LEFT JOIN notification_preference k ON k.tenant_id = c.tenant_id AND k.user_id = $2 \
         AND k.event = 'reports' AND k.channel = c.key \
     WHERE c.tenant_id = $1 AND c.key = ANY($3)";

/// A member's mail is refused after a bounce; an outside address is refused for any reason, since
/// theirs is news mail (R25).
const REFUSED: &str = "SELECT coalesce((SELECT btrim(coalesce(u.email, '')) = '' OR EXISTS \
         (SELECT 1 FROM email_suppression s WHERE s.tenant_id = $1 AND s.address = lower(u.email) AND s.reason = 'BOUNCE') \
         FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2), false) \
     OR EXISTS (SELECT 1 FROM email_suppression s WHERE s.tenant_id = $1 AND s.address = $3)";

/// What is known of `reached` now. `schedule` is none for a test, which nobody stops.
pub(super) async fn known(
    records: &Records,
    tx: &mut TenantTx<'_>,
    reached: &Reached,
    schedule: Option<&Schedule>,
    report: Report,
    channels: &[String],
) -> Result<Known, ApiError> {
    let failed = |error: sqlx::Error| internal(&error);
    let tenant = tx.tenant().as_uuid();
    let (user, address) = match &reached.who {
        Who::User(user) => (Some(*user), None),
        Who::Address(address) => (None, Some(address.as_str())),
        Who::Chat(_) => {
            return Ok(Known {
                reason: None,
                refused: false,
            });
        }
    };
    let is_stopped = match schedule {
        Some(schedule) => store::is_stopped(tx, schedule, user, address).await.map_err(failed)?,
        None => false,
    };
    let is_copy = schedule.is_some_and(|schedule| schedule.data() == Data::Copy);
    let reason = if reached.gone {
        Some("left")
    } else if is_stopped {
        Some("stopped")
    } else if user.is_some() && !is_copy && !opens(records, tx, reached, report).await? {
        Some("noAccess")
    } else if let Some(user) = user
        && sqlx::query_scalar::<_, bool>(SWITCHED_OFF)
            .bind(tenant)
            .bind(user)
            .bind(channels)
            .fetch_one(tx.conn())
            .await
            .map_err(failed)?
    {
        Some("switchedOff")
    } else {
        None
    };
    let mails = address.is_some() || channels.iter().any(|channel| channel == "email");
    let refused = mails
        && !reached.gone
        && sqlx::query_scalar::<_, bool>(REFUSED)
            .bind(tenant)
            .bind(user)
            .bind(address)
            .fetch_one(tx.conn())
            .await
            .map_err(failed)?;
    Ok(Known { reason, refused })
}
