# Runbook: unsubscribe and SES feedback

kn-notify keeps each tenant's list of addresses it must not mail in core's system collection
`email-suppressions` ([kn-dev spec p5/13](../../../specs/p5/13-suppression-unsubscribe-feedback.md)).
Entries come from three places: an admin's own (`MANUAL`), a recipient's one-click unsubscribe
(`UNSUBSCRIBE`) and Amazon SES's bounce and complaint feedback over SNS (`BOUNCE`, `COMPLAINT`).
A `BOUNCE` stops every mail to the address; the other reasons stop bulk mail only (templates with
`transactional: false`). A stopped send is logged `SUPPRESSED`, never sent.

## Bulk mail and the unsubscribe link

- Bulk mail carries `List-Unsubscribe: <{platform.public-base-url}/{slug}/notify/unsubscribe?t=…>`
  and `List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058). With
  `platform.public-base-url` blank, every bulk attempt fails `UNSUBSCRIBE_NOT_CONFIGURED`: set it.
- RFC 8058 §4 needs a DKIM signature that covers both headers. SES signs with Easy DKIM; a tenant
  relay's operator configures DKIM on that relay. Without it the large mailbox providers ignore the
  headers.
- The page wording is the tenant's `notify.unsubscribe.confirm`, `.done`, `.invalid` and
  `.unavailable` message templates (English defaults seeded; a tenant edits or adds a locale in
  setup). The body is sanitized and runs under a sandboxing CSP: no script ever runs.
- The mail of a scheduled report carries a link of its own (kn-dev spec p11/06 R19): it stops that
  one report for that one person, through core, and adds no suppression. Its pages are
  `notify.stop.confirm` and `.done`. While core does not answer, the page is `503` and nothing
  stops: the person can try again. A `COMPLAINT` stops reports to the address; an `UNSUBSCRIBE`
  stops them only for an address of nobody in the workspace.
- The edge applies the `notify-page` profile of `edge.response-headers`. A platform value stored
  before kn-edge's package 1.5.0 lacks it, and the route falls back to `api` (still safe). Add the
  profile to the stored value: copy it from the setting's default.

### The token's key

The `t` token is sealed with a key derived from kn-notify's field-key ring (`KELTA_ENCRYPTION_KEY`,
`KELTA_ENCRYPTION_KEY_PREVIOUS`). A link stops working when its key leaves the ring, and nothing
counts mailed links. So after a rotation keep the previous key in kn-notify's ring for at least
30 days, and never rotate twice within 30 days (kn-core `docs/runbooks/field-keys.md`, step 6).

## Subscribing SES feedback

For each SES identity or configuration set whose bounces and complaints should suppress:

1. In SNS, create (or pick) the topics SES publishes bounces and complaints to, in the tenant's
   own AWS account.
2. Set each topic's `SignatureVersion` attribute to `2` (SHA-256). Version 1 (SHA-1) is refused
   while `notify.feedback.ses.min-signature-version` is `2`, the default.
3. List the topic ARNs in the tenant's setting `notify.feedback.ses.topic-arns` (a tenant admin
   with `MANAGE_EMAIL_RELAY`). An empty list refuses every message: a topic not listed is `403`
   and its certificate is never fetched.
4. Subscribe each topic over HTTPS to `https://<public base>/<slug>/notify/ses-feedback`. Keep
   **raw message delivery off**: with it on, every post is `400`. kn-notify confirms the
   subscription itself, once, by fetching its `SubscribeURL`.
5. In SES, point the identity's (or configuration set's) bounce and complaint notifications at the
   topics. Both the identity-notification shape (`notificationType`) and the event-publishing shape
   (`eventType`) are read.

An `UnsubscribeConfirmation` is logged and never acted on: an operator's unsubscribe stays.

## What is suppressed

- A `Permanent` bounce suppresses each bounced recipient as `BOUNCE`; a transient bounce nothing.
- A complaint suppresses each complaining recipient as `COMPLAINT`, except `not-spam` (a
  retraction).
- At most 100 recipients per message; an address that is not one is skipped.
- A bounce of an address already listed for another reason widens it to `BOUNCE`.
- An admin removes an entry by deleting its `email-suppressions` record; mail flows again.

## Platform settings

| Setting | Default | When to change |
|---|---|---|
| `notify.feedback.ses.cert-hosts` | `sns.{region}.amazonaws.com`, `sns.{region}.amazonaws.com.cn` | Another partition's SNS host, taken from AWS's documentation. `{region}` matches one region label, nothing else. |
| `notify.feedback.ses.cert-subjects` | `sns.amazonaws.com` | Another partition whose signing certificate names another DNS subject. |
| `notify.feedback.ses.min-signature-version` | `2` | `1` only for a topic that cannot sign with SHA-256. |
| `notify.feedback.ses.cert-timeout-ms` | `5000` | A slow path to SNS. |
| `notify.feedback.ses.cert-cache-seconds` | `3600` | How long a fetched signing certificate is reused. |
| `notify.feedback.ses.max-age-seconds` | `3600` | A message older than this is `403`. Keep the subscription's delivery retry policy within it, or raise it: a redelivery older than the bound is refused for good. |

The certificate and `SubscribeURL` fetches go through kn-egress under `net.egress.*`. The
verifier itself is kn-sdk-rust's `kn-sns` (kn-dev spec p6/05 C17), the one kn-support's inbound
mail route also uses: its certificate cache (32 entries per replica, keyed by the certificate URL
and `cert-subjects`) runs at most 4 fetches at once and at most 1 for one tenant, so a tenant whose
topic names fresh certificate URLs sees `unavailable` before it can slow another's.

## Answers and metrics

The feedback route answers with no body: `200` handled (or nothing to do), `400` not an SNS
message, `403` refused (topic, version, age, certificate URL, certificate or signature), `413` over
512 KiB, `503` with `Retry-After: 1` when core or the certificate fetch is busy, which SNS
retries. The unsubscribe page answers `400` for a bad link and `503` with `Retry-After: 60` when
core did not take the write.

- `notify_feedback_messages_total{type, outcome}`: `refused_topic` rising means a topic posts that
  the tenant does not list (a mis-set ARN, or a forger); `refused_signature` or `refused_cert` a
  topic on version 1, a partition not listed, or a forger; `stale` a retry policy longer than
  `max-age-seconds`; `unavailable` core or the fetch failing.
- `notify_unsubscribe_requests_total{method, outcome}`: `invalid` rising after a key rotation means
  the previous key left the ring too early.
- `notify_messages_total{status="SUPPRESSED"}`: sends stopped by the list.

No label, log line or span carries a tenant, an address, a topic or a token.
