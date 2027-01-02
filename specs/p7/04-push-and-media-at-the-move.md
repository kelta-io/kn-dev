# P7.04 — Push alerts and public media when a tenant moves (security)

> **Status:** 🟡 Draft of the migration-specific work (2026-12-28). Craig approved Q2 and Q3 on 2026-12-30: imported photos begin private and new photos default to moderated publication, with explicit automatic mode available. Q1 and Q4 await their migration/provider decisions. The native public-media implementation and browser Web Push platform are part of Phase 6; converter integration and tenant testing remain migration work. Craig decided on 2027-01-02 that the Alerting push-sender integration and its acceptance suite (P6.14 R8–R9, R17–R19) are required Phase 7 work before the SpotOpened pilot, outside the approved Phase 6 gate scope.
> **Repos:** kn-dev (`kn-notify`, `kn-core`, `kn-files`, `kn-edge`, `kn-protocol`, `kn-sdk-web`, the converter), `kelta-io/kn-alerting`. · **Implementer session:** a different one per pull request in §4.
> **Reference:** `kelta-io/kelta` at `migration-source/v227-8c7ea76`, as in [P7.03](03-data-only-import.md).

## 1. Scope

Inventory rows: `notify.push`, `alerting.availability-matcher` and the public half of `files.attachments`.

A tenant can move only when two jobs its people use today work on Kelta Next: an alert that
reaches a browser, and a photo that visitors send in and everyone can see. The designs were
approved on 2026-12-25 and 2026-12-26;
browser push enrollment and delivery and the generic public-media capability are built. Alerting v0.4.0 still sends email only; the alert consumer and migration acceptance checks remain. This file holds what the move adds: the choices for Craig,
the order of the work, and links to the rules. The rules live where the design lives:

| Part | Where |
|---|---|
| Sending an alert to a browser | [P6.14](../p6/14-browser-push-alerting.md) → Delivery increment (R10–R19) |
| Reviewing and showing photos | [P6.15](../p6/15-privacy-projections-public-media.md) → B9 (R13–R18) |
| Bringing old watches and photo files across | [P7.03](03-data-only-import.md) → R24–R31 |

## 2. Choices for Craig

Each row is one decision. To change one, comment with the letter you want; the last column says what
the change costs. The rules in the linked specs are written for the recommended letter.

| # | Question | Recommended | Alternative | If you change it |
|---|---|---|---|---|
| **Q1** | What happens to an old watch that asks only for push, or only for SMS? | **A. It comes across active, with email added.** A push-only watch keeps push and gains email. An SMS-only watch becomes email only. | **B.** It comes across paused, and the member turns it on again. | One mapping rule differs (P7.03 R24). |
| **Q2** | Are photos that are public today still public at the switch? | **A. Approved by Craig, 2026-12-30.** They come across hidden, and each shows once a person approves it. | **B.** They are published at the import. A named person signs that off in the tenant's private mapping file. | P7.03 R30 takes `publish` instead of `review`. Every photo still passes the image checks. |
| **Q3** | Does a new photo show at once? | **A. Approved by Craig, 2026-12-30.** Moderated by default; a collection may explicitly enable automatic publication after validation. | **B.** It shows as soon as the image checks pass. | A setting per collection (`publicationMode`). It can change at any time. |
| **Q4** | Which push services may the platform send to? | **A. Three exact addresses:** `https://fcm.googleapis.com` (Chrome and most Chromium browsers), `https://updates.push.services.mozilla.com` (Firefox), `https://web.push.apple.com` (Safari). | **B.** A shorter list. | One constant (P6.14 R12). |

What the recommendations mean in practice:

- **Q1.** Old push sign-ups are not brought across: they are tied to a key the new tenant does not
  have. Until a member turns notifications on again in their browser, a push-only watch would alert
  nobody. No SMS channel is built for alerts, and the reference's production read found that it
  never sent an SMS (p6/02 §1).
- **Q2. Photos that visitors see today disappear at the switch, and each comes back when somebody
  approves it.** The approved design says that an old anonymous upload is no proof that its sender
  agreed to publish it here (P6.15 B8). Approving can start as soon as the new
  tenant is active, before the public address points to it. A photo approved by then is there from
  the first visit, so a short review before the switch avoids an empty gallery.
- **Q4.** Microsoft Edge on Windows uses other addresses, which vary by region. An exact list
  cannot hold them, and the approved design forbids wildcards. Edge users keep email, and the app
  tells them push is not available in their browser. The Apple address comes from what Safari is
  known to use; Apple's documentation names only a pattern. It is confirmed with one real Safari
  sign-up, which needs its own approval. If it is wrong, Safari sign-ups are refused and nothing is
  sent elsewhere.

### How reviewing photos works

1. An administrator opens **Photos to review**, a page of the files module.
2. It lists what waits, oldest first, 50 to a page: the photo, what it is attached to, its caption,
   when it was sent, and whether it is new or came from the old system.
3. They approve or reject one photo, or tick several and decide them together.
4. An approved photo is public on the next page load, without its location and camera data.
   A rejected one never shows, and its file is deleted.
5. They can take a published photo down again at any time. It stops showing at once.

Photos from the old system wait as long as needed. A new photo waits up to the time the tenant sets,
at most 30 days, and is then deleted (P6.15 R15).

## 3. Not included

| What | Why |
|---|---|
| SMS alerts | Nobody asked for them, and they need a provider contract and registered sender. The channel can be added later the way push is. |
| Old push sign-ups and the old push key | Members turn notifications on again. P6.14 R7 allows this. |
| Microsoft Edge push | Q4. |
| Real photos, real members, a live push message, a vendor account or key | Each needs its own approval. All tests use made-up data and local stand-ins. |

## 4. Order of work

| # | Pull request | Holds | Needs |
|---|---|---|---|
| 1 | This one | the specs | Craig's review |
| 2 | kn-dev, push (security) | P6.14 enrollment (from the branch `feature/web-push-enrollment-draft`, reviewed and rebased) and R10–R16 | 1 |
| 3 | kn-alerting, a minor release | P6.14 R17–R19 | 2 |
| 4 | kn-dev, media and import (security) | P6.15 B and B9, P7.03 R24–R31, the kn-alerting pin with its gate cases | 1; the pin needs 3 |
| 5 | The tenant's own app | turns both on | 2–4 |

2 and 4 can be built at the same time by different sessions.

## 5. Test map

The rules are tested where they are written: P6.14 → Delivery increment, P6.15 → B9 and P7.03 §6. One
case joins them, in `acceptance/migration`: `data: an imported watch without email is alerted by
email, and an imported photo shows only after approval` (Q1, Q2).

## 6. Docs to update

`specs/p7/README.md`, `specs/p6/README.md`, the inventory rows above, and the status lines of P6.14,
P6.15 and P7.03, each in the pull request that builds it.
