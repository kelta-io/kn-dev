# How mature metadata platforms handle lifecycle and administration

Researched 2027-01-01 from public web sources. Products: Salesforce, ServiceNow, Microsoft Dataverse / Power Platform, and Directus as the small open example (Frappe, Retool and Budibase where they add something).

**How to read the evidence tags**

- **[F]** I opened the page and read an extract of it.
- **[S]** I saw the claim only in a search result's summary of that page. Good enough to plan from; open the page before quoting it.
- **[V]** The author sells a competing product. Treat criticism as promotional.
- **[old]** Older than two years, or the page carries no later update.
- **[J]** My own judgement, not a sourced claim.

## 1. Main findings

1. **No platform studied has a rollback that is safe for data.** Salesforce rollback tools restore metadata, not records ([Salesforce Ben, Nov 2025](https://www.salesforceben.com/how-to-release-more-securely-in-salesforce-without-relying-on-rollbacks/) [F][V]). Microsoft warns that redeploying an older version loses data irrecoverably ([Learn](https://learn.microsoft.com/en-us/power-platform/alm/redeploy-past-solution-versions) [F][old: Aug 2024]). ServiceNow cannot create a rollback context once a column is dropped, renamed or retyped ([docs](https://www.servicenow.com/docs/r/platform-administration/table-administration-and-data-management/rollback-delete-recovery.html) [F]).
2. **Config and reference data travel separately almost everywhere.** This is a repeated source of half-working deployments [J]. Salesforce custom metadata types are the clearest exception.
3. **Direct edits in production are the root of upgrade pain.** Dataverse calls them unmanaged layers, ServiceNow calls them skipped records. In both, the local edit silently wins over the shipped version.
4. **Setup screens sorted by object are fine for builders and poor for tasks.** Salesforce said admins found Setup "not acceptable": too many clicks, too many places ([Salesforce Ben, Oct 2025](https://www.salesforceben.com/salesforce-launches-setup-powered-by-agentforce-following-admin-complaints/) [F]).
5. **The newest admin work is task-first and advisory**: recommendation pages, health metrics, and access explanations, rather than more menus.

---

## Part A. Lifecycle

### A1. Salesforce

| Step | What a builder does | Known pain |
|---|---|---|
| 1. Safe realistic data | Four sandbox types. Developer and Developer Pro hold metadata only; Partial Copy holds a 5 GB sample (5-day refresh); Full copies everything (29-day refresh) ([guide](https://www.salesforce.com/platform/sandboxes-environments/salesforce-sandbox-guide/) [S]). Data Mask & Seed masks on a schedule or automatically on create and refresh, and suggests likely personal fields ([Trailhead, Winter '27](https://trailhead.salesforce.com/content/learn/modules/salesforce-architect-certification-maintenance-winter-27/discover-whats-new-with-platform-development-lifecycle-for-winter-27) [F]). Scratch orgs are disposable and last at most 30 days ([docs](https://developer.salesforce.com/docs/platform/sfdx-dev/guide/sfdx-dev-scratch-orgs.html) [S]). | The long Full-copy refresh makes it unsuitable for development [S]. Scratch orgs start empty. Snapshots share the 200 MB data limit and leave out named credentials ([docs](https://developer.salesforce.com/docs/platform/sfdx-dev/guide/sfdx-dev-snapshots-intro.html) [S]). |
| 2. Keep a feature together | A work item in DevOps Center, renamed **Lifecycle Center** in Winter '27 and rebuilt as a native product ([Trailhead](https://trailhead.salesforce.com/content/learn/modules/salesforce-architect-certification-maintenance-winter-27/discover-whats-new-with-platform-development-lifecycle-for-winter-27) [F]). Teams with developers use Git and unlocked packages. | Before the rebuild: only GitHub.com and Bitbucket Cloud, weak on complex objects ([Gearset, Jul 2025](https://gearset.com/blog/is-salesforce-devops-center-really-free/) [F][V]). |
| 3. Review and test | Test suites and quality gates per pipeline stage. Flow tests can use isolated data from an Apex setup class. `RunRelevantTests` runs only tests tied to the changed components ([Trailhead](https://trailhead.salesforce.com/content/learn/modules/salesforce-architect-certification-maintenance-winter-27/discover-whats-new-with-platform-development-lifecycle-for-winter-27) [F]). | Flow tests used to depend on records in the org; isolation is new [F]. Line-based merges of metadata XML cause false conflicts ([Flosum](https://www.flosum.com/compare/flosum-vs-salesforce) [F][V]). |
| 4. Environment values | Not fully verified. Named credentials are deliberately left out of snapshots [S], so they are set per org. | Manual steps after each refresh, such as `.invalid` user emails and deliverability settings ([Vantage Point](https://vantagepoint.io/blog/sf/salesforce-sandbox-invalid-email-login-fix) [S]). |
| 5. Existing production data | Deletions go in a separate `destructiveChanges.xml`, with no wildcards ([docs](https://developer.salesforce.com/docs/platform/api-metadata/references/file-based-calls/meta-deploy-deleting-files.html) [S]). | An incompatible type change sets the field to null in existing records ([docs](https://developer.salesforce.com/docs/atlas.en-us.change_data_capture.meta/change_data_capture/cdc_field_conversions.htm) [S]). Some metadata can be added but not removed by API ([Gearset](https://gearset.com/blog/destructive-changes-are-easy-with-gearset-deploy) [S][V]). I found no built-in backfill step. |
| 6. Undo | Deleted fields can be undeleted for about 15 days ([Salesforce Ben](https://www.salesforceben.com/how-to-restore-deleted-salesforce-fields/) [S]). Backup & Recover restores at field and related-record level ([Trailhead](https://trailhead.salesforce.com/content/learn/modules/salesforce-architect-certification-maintenance-winter-27/discover-whats-new-with-platform-development-lifecycle-for-winter-27) [F]). | No native deployment rollback ([Gearset](https://gearset.com/blog/is-salesforce-devops-center-really-free/) [F][V], [Flosum](https://www.flosum.com/compare/flosum-vs-salesforce) [F][V]). Package rollback is not possible either ([docs](https://developer.salesforce.com/docs/platform/sfdx-dev/guide/sfdx-dev-unlocked-pkg-install-pkg-upgrade.html) [S]). |
| 7. Platform upgrade | Sandboxes get the release 4–6 weeks early. Behaviour changes appear as Release Updates to test before enforcement ([Trailhead](https://trailhead.salesforce.com/content/learn/modules/sf_releases/sf-releases-sandbox-preview) [S]). | The upgrade date is fixed. Deploying from a preview sandbox to a not-yet-upgraded production can fail ([Salesforce Ben](https://www.salesforceben.com/why-admins-should-beware-of-salesforce-sandbox-preview-orgs/) [S]). |
| 8. Reference data | Custom metadata type records deploy like any other metadata; custom settings data does not ([Gearset](https://gearset.com/blog/deploy-custom-settings) [S][V]). Lifecycle Center's DX Inspector now deploys metadata and configuration data together [F]. | Ordinary records, such as price rules, historically needed separate tools ([Gearset](https://gearset.com/blog/is-salesforce-devops-center-really-free/) [F][V]). |

**Contested:** competitor pages still list "no data deployment" and "no conflict tools". Salesforce's Winter '27 material says both now exist, with AI-assisted conflict resolution. The competitor pages probably describe the older product.

### A2. ServiceNow

| Step | What a builder does | Known pain |
|---|---|---|
| 1. Safe realistic data | Clone production over a lower instance. **Exclusions** empty a table on the target; **preservers** keep the target's own rows ([docs](https://www.servicenow.com/docs/r/zurich/service-exchange/service-bridge-v2-cloning.html) [S]). Data Privacy policies run as a post-clone script; users then see only de-identified data ([docs](https://www.servicenow.com/docs/r/zurich/platform-security/data-privacy-classic/dp-clone.html) [F]). | Preservers do not cover child tables, and a missed table can lock people out [S]. Free text, attachments and logs are **not** anonymised; single sign-on can bring personal data back ([docs](https://www.servicenow.com/docs/r/zurich/platform-security/data-privacy.html) [S]). Masking on clone is not available self-hosted [F]. |
| 2. Keep a feature together | An update set for small changes, or a scoped app through the App Repository. ServiceNow says not to install applications with update sets ([docs](https://www.servicenow.com/docs/r/zurich/application-development/system-update-sets/get-started-update-sets.html) [F]). Studio links an app to Git on non-production instances ([docs](https://www.servicenow.com/docs/r/zurich/application-development/servicenow-studio-classic/source-control-integration.html) [S]). | One update set cannot span scopes ([community](https://www.servicenow.com/community/api-insights-forum/best-practices-for-migrating-update-sets-between-instances/td-p/3574655) [S]). It is easy to work in the wrong or Default set; backing out Default damages the system [F]. |
| 3. Review and test | The Automated Test Framework (ATF) tests forms and logic without code. A deployment request shows the reviewer ATF and scan results ([docs](https://www.servicenow.com/docs/r/yokohama/application-development/app-engine-studio/aes-review-apps-p-and-d.html) [S]). | Supplied quick-start tests pass only on an uncustomised system with demo data ([release notes](https://docs.servicenow.com/bundle/washingtondc-release-notes/page/release-notes/now-platform-capabilities/automated-test-framework-rn.html) [S][old]). UI tests need upkeep ([community](https://www.servicenow.com/community/servicenow-ai-platform-forum/using-automated-test-framework-atf-in-servicenow/m-p/3457265) [S]). |
| 4. Environment values | I found no single equivalent of Dataverse environment variables. | The docs warn that moving one LDAP field points the target at the wrong node [F]. This shows values are not separated from config by design [J]. |
| 5. Existing production data | Type change is allowed only where no data is lost ([docs](https://docs.servicenow.com/bundle/madrid-platform-administration/page/administer/data-dictionary-tables/reference/r_ValidDataTypeChanges.html) [S][old]). | The usual advice is a new field plus a hand-written fix script ([community](https://www.servicenow.com/community/itsm-forum/best-practice-to-change-the-type-of-existing-field/td-p/3461485) [S]). |
| 6. Undo | App installs can be rolled back by API ([docs](https://www.servicenow.com/docs/r/zurich/api-reference/rest-apis/cicd-api.html) [S]). Rollback contexts last 10 days; deleted records 7 days ([docs](https://www.servicenow.com/docs/r/platform-administration/table-administration-and-data-management/rollback-delete-recovery.html) [F]). | Backing out an update set can lose data, and later changes block it. The docs suggest a corrective set instead ([docs](https://www.servicenow.com/docs/r/application-development/system-update-sets/t_BackOutUpdateSet.html) [S]). |
| 7. Platform upgrade | The upgrade **skips** any shipped record you customised. You then retain, merge, revert or defer each one, with a comment ([docs](https://www.servicenow.com/docs/r/platform-administration/upgrade-center/uc-process-skipped-records.html) [F]). A preview predicts the skips ([docs](https://www.servicenow.com/docs/r/UrSRFFKWBbfQBgoRlt~ltw/RGLdQdYI5WXlRG5FFl8uuw) [S]). | Effort grows with customisation ([community](https://www.servicenow.com/community/in-other-news/upgrading-an-instance-is-not-a-fully-automated-process/ba-p/2277192) [S]). Decisions do not move to the next instance; export them [F]. |
| 8. Reference data | Update sets leave out records, users and groups by default ([community](https://www.servicenow.com/community/itsm-forum/what-does-not-capture-in-update-sets/m-p/2412936) [S]). | Forcing data into an update set risks loss on back-out ([community](https://www.servicenow.com/community/developer-articles/why-you-should-never-add-records-to-an-update-set/ta-p/3494760) [S]). |

### A3. Microsoft Dataverse / Power Platform

| Step | What a builder does | Known pain |
|---|---|---|
| 1. Safe realistic data | Copy an environment: **Everything**, or **Customizations and schemas only**. The copy starts in administration mode with background work off and flows disabled ([docs, Dec 2026](https://learn.microsoft.com/en-us/power-platform/admin/copy-environment) [F]). | That page offers no masking option. A schema-only copy has no reference data either, and still brings users. Each connection must be re-set by hand [F]. |
| 2. Keep a feature together | A **solution**: unmanaged in development, managed elsewhere. Git integration stores readable YAML ([FAQ, Oct 2026](https://learn.microsoft.com/en-us/power-platform/alm/git-integration/faqs) [F]). | You must commit everything in the solution, not selected changes. One branch per binding. Only simple conflicts are resolved in the product [F]. |
| 3. Review and test | Solution checker can warn on or **block** an import with critical violations ([docs](https://learn.microsoft.com/power-platform/admin/managed-environment-solution-checker) [S]). Pipelines support approvals [F]. | The checker is static analysis, not a test of behaviour [J]. |
| 4. Environment values | Strongest of the set. Pipelines ask for connections and environment variables **up front and validate them before deploying** ([docs, Nov 2026](https://learn.microsoft.com/en-us/power-platform/alm/pipelines) [F]). | If a value was exported by mistake, import does not prompt for a new one ([docs](https://learn.microsoft.com/powerapps/maker/data-platform/environmentvariables) [S]). Deployments run on the developer's own connections, a duty-separation complaint ([practitioner, May 2024](https://dev.to/wyattdave/lets-talk-about-power-platform-pipelines-36e4) [F][old]). |
| 5. Existing production data | **Stage for Upgrade** keeps old and new versions side by side so data can be moved, then deletes what is gone ([docs, May 2026](https://learn.microsoft.com/en-us/power-apps/maker/data-platform/update-solutions) [F]). | A saved column's type cannot be changed ([docs](https://learn.microsoft.com/en-us/powerapps/maker/data-platform/create-edit-field-solution-explorer) [S]). The default Upgrade deletes missing components; deleting a managed solution deletes its data [F]. Pipelines cannot choose Stage for Upgrade [F]. |
| 6. Undo | Redeploy an earlier version from run history if the setting is on. Every deployed version is stored [F]. | Redeploying removes newer tables and their data [F]. Backups cannot be restored straight to production: switch it to sandbox, restore, switch back ([docs](https://learn.microsoft.com/power-platform/admin/backup-restore-environments) [S]). |
| 7. Platform upgrade | Move test environments to an early release channel first. The older per-wave opt-in is being replaced ([docs](https://learn.microsoft.com/en-us/power-platform/admin/opt-in-early-access-updates) [S]). Managed layers keep vendor and customer changes apart. | A direct edit in production sits in the top, unmanaged layer and hides every later managed change ([docs](https://learn.microsoft.com/en-us/power-platform/alm/solution-layers-alm) [S]). |
| 8. Reference data | A separate Configuration Migration tool, scriptable through PowerShell ([docs](https://learn.microsoft.com/en-us/power-platform/admin/manage-configuration-data) [S]). | Pipelines and solutions carry no table data [F]. |

Pipelines also deploy only one solution at a time, assume one development environment per solution, and cannot cross tenants ([docs](https://learn.microsoft.com/en-us/power-platform/alm/pipelines) [F]).

### A4. Smaller platforms

**Directus** (environment sync: [how it works](https://directus.com/docs/guides/environment-sync/how-it-works) [F], [limits](https://directus.com/docs/guides/environment-sync/secrets-and-limitations) [F])

- Pulls schema and configuration to files with stable output, so a Git diff shows only real changes.
- Push previews the full plan. It stops if the target's schema changed after the plan was made.
- **Deletion needs separate consent**: type the profile name, or pass a dedicated flag. A general `--yes` never allows it. Only `mirror` mode deletes.
- Secrets are stripped on export, but flow request URLs, headers and bodies are written as they are.
- Limits: schema and configuration are not one transaction; your own records never sync; reverting a commit does not restore content; `mirror` can delete users, including the one pushing.

**Frappe** ([migrations](https://docs.frappe.io/framework/user/en/database-migrations) [F])

- Data patches are listed in order, run once, and can run before or after the schema change. This is the only built-in backfill model found in this set.
- Removing or renaming a field keeps the old database column, so data survives and patches can read it.
- Selected records ship as fixtures with the app and sync on migrate ([guide](https://www.mintlify.com/frappe/erpnext/developers/fixtures) [S]). There is no reverse migration [F].
- Users report upgrades that fail when fixtures are stale ([forum](https://discuss.frappe.io/t/bench-migrate-issue-during-the-process-of-v13-upgrade-from-v12/75201) [S][old]).

**Retool and Budibase**

- Retool holds separate credentials per environment for each data source ([docs](https://docs.retool.com/data-sources/guides/environments) [S]). It recommends one main branch, with releases pinned to commits ([docs](https://docs.retool.com/source-control/concepts/multi-instance-development) [S]).
- Budibase takes a backup on every publish, but not of external data sources ([docs](https://docs.budibase.com/docs/backups-1) [S]).

### A5. Side by side

| Step | Best example found | Still unsolved |
|---|---|---|
| Safe data | Salesforce: masks on refresh, suggests fields | Free text and attachments |
| One feature together | Dataverse solutions | Partial commits; two people on one thing |
| Automated tests | Salesforce gates; ServiceNow ATF | Test upkeep |
| Environment values | Power Platform pipelines | Whose identity runs in production |
| Existing data | Frappe patches; Dataverse staged upgrade | A preview of affected row counts: seen in none |
| Undo | ServiceNow app rollback | Undoing schema changes without data loss |
| Platform upgrade | ServiceNow Upgrade Center | Carrying decisions to the next environment |
| Reference data | Salesforce custom metadata types; Frappe fixtures | Rows that production users also edit |

---

## Part B. Administration UI

### B1. How Setup is organised

| Product | Main organisation | Notes |
|---|---|---|
| Salesforce | By **object** (Object Manager) plus a long category menu with Quick Find search | A 2025–26 redesign adds an assistant, a collapsible sidebar, and org health and usage on the home page ([Salesforce Ben](https://www.salesforceben.com/salesforce-launches-setup-powered-by-agentforce-following-admin-complaints/) [F]). The assistant became generally available in 2026 ([Salesforce](https://admin.salesforce.com/blog/2026/setup-with-agentforce-is-generally-available) [S]). Salesforce reports very positive reactions; I found no independent measure. |
| ServiceNow | By **app** for builders (Studio), by **product and task** for administrators (Admin Home, Setup Hub) | Studio opens any file in any scope, with coloured tabs per scope ([docs](https://www.servicenow.com/docs/r/zurich/application-development/servicenow-studio-classic/exploring-servicenow-studio.html) [S]). Several overlapping studios exist; I could not confirm which are being retired. |
| Power Platform | Two sites. Makers work by **solution and table**. Administrators work by **job**: Actions, Manage, Security, Copilot, Monitor, Deployment, Licensing, Support ([docs, Dec 2026](https://learn.microsoft.com/en-us/power-platform/admin/admin-documentation) [F]) | The clearest split between building and running [J]. |

### B2. What one page for an object shows

- **Power Apps table hub** ([docs, Sep 2026](https://learn.microsoft.com/en-us/power-apps/maker/data-platform/create-edit-entities-portal) [F]) puts on one page:
  - table properties;
  - *Schema*: columns, relationships, keys;
  - *Data experiences*: forms, views, charts, dashboards;
  - *Customizations*: business rules, commands;
  - live rows that can be edited in place, and "Update forms and views" to add a new column to several at once.
  - A "Using this table" command lists dependent apps and flows ([Microsoft, 2022](https://www.microsoft.com/en-us/power-platform/blog/?p=19889) [F][old]). Security roles are not among the listed sections.
- **Salesforce Object Manager** lists the object's parts in a left pane: details, fields and relationships, page layouts, compact layouts ([style guide](https://developer.salesforce.com/docs/atlas.en-us.salesforce_pubs_style_guide.meta/salesforce_pubs_style_guide/style_object_manager.htm) [S]), and triggers and validation rules [S]. It is an index of lists, not a summary [J]. It adds a read-only **Object Access** page showing which permission sets, groups and profiles grant access ([Trailhead, Winter '25](https://trailhead.salesforce.com/es-MX/content/learn/modules/salesforce-architect-certification-maintenance-winter-25/learn-whats-new-with-access-control-for-winter-25) [S]).
- **ServiceNow Table Builder** has three tabs: Data, Forms, and Policies and rules ([docs](https://www.servicenow.com/docs/r/zurich/application-development/form-builder-glide-family-release/form-builder-workflow.html) [S]). Each needs its own permission.

### B3. The supporting tools

| Tool | Salesforce | ServiceNow | Power Platform |
|---|---|---|---|
| **Where used** | "Where is this used?" on custom fields. Requested by 36,000 idea points and welcomed. Custom fields only, and not every metadata type ([Salesforce Ben, updated Mar 2025](https://www.salesforceben.com/where-is-this-field-used-the-new-whereused-button-in-salesforce/) [F]). It names the component, not the place inside it ([Salto](https://www.salto.io/blog-posts/salesforces-where-is-this-used-vs-saltos-impact-analysis) [S][V]). | No clear built-in equivalent found; users ask in the forum ([community](https://www.servicenow.com/community/servicenow-ai-platform-forum/does-anyone-know-of-an-easy-way-to-determine-where-a-fieldname/m-p/3217319) [S]). | "Using this table", plus dependency lists that block deletion [F]. |
| **Explain access** | Summary views for a user, permission set and object [S]. Sharing Hierarchy on a record lists who can see it and why ([secondary guide](https://trustedinstitute.com/concept/salesforce-advanced-administrator/advanced-security-and-access/troubleshooting-record-access-with-sharing-hierarchy/) [S]). | **Access Analyzer**: evaluate one user, compare two users, simulate a change. Each rule shows passed, blocked, skipped or undefined ([docs](https://www.servicenow.com/docs/r/platform-security/access-control/using-evaluate-access.html) [S]). | **Check Access** on a record: direct role, team role or share; optionally everyone with access ([docs](https://learn.microsoft.com/power-apps/user/access-checker) [S]). |
| **Health / scan** | Health Check scores security settings 0–100 against a baseline you can replace ([Trailhead](https://trailhead.salesforce.com/content/learn/modules/security_basics/security_basics_healthcheck) [S]). | Instance Scan runs rule suites on the whole instance, one app or one update set ([docs](https://www.servicenow.com/docs/r/platform-administration/instance-scan/hs-getting-started.html) [S]). Custom checks are allowed. | Weekly recommendations with fixes in place ([Actions](https://learn.microsoft.com/power-platform/admin/power-platform-advisor) [S]) and a security score ([docs](https://learn.microsoft.com/en-us/power-platform/admin/security/security-overview) [S]). |
| **Guided setup** | The Setup assistant suggests next steps [F]. | Guided Setup and Setup Hub run from activation to configuration ([docs](https://www.servicenow.com/docs/r/platform-administration/ia-setup-apps.html) [S]). | Not found as one feature. |
| **Upgrade review** | Release Updates list, with test guidance [S]. | Upgrade Center: preview, skipped records, resolve form [F]. | Solution layers view shows what changed between layers [F]. |

**What is praised:** Salesforce's where-used button has the strongest evidence of demand. For access tools I found vendor guidance and how-to posts, not independent reviews.

### B4. The administrator's daily page

- **ServiceNow Admin Home**: instance version, violations, next scheduled upgrade, apps that need updating, and a section for tracked items such as open incidents. It can be shared and edited ([docs](https://www.servicenow.com/docs/r/SbrhqYG7UKQCk7uYwvgVBA/w285lYbKCZA6mmRV~oYmFg) [S]).
- **Power Platform admin center**: an Advisor card with top recommendations ([docs](https://learn.microsoft.com/power-platform/admin/power-platform-advisor) [S]). Monitor shows triggered alerts first, then health per app and flow. Metrics are daily, not live; logs last 7 days and metrics 28 ([docs, Nov 2026](https://learn.microsoft.com/en-us/power-platform/admin/monitoring/monitoring-overview) [F]).
- **Salesforce**: traditionally scattered. Failed automations, jobs and logs sit on separate pages ([day-ops guide](https://www.salesforcetutorial.com/day-ops/) [S]). The Automation app now has a Monitor tab ([practitioner](https://www.asagarwal.com/?p=32716) [S]). Setup Audit Trail covers 180 days, without full before and after values ([API docs](https://developer.salesforce.com/docs/atlas.en-us.object_reference.meta/object_reference/sforce_api_objects_setupaudittrail.htm) [S], [Gearset](https://gearset.com/blog/salesforce-audit-trail/) [S][V]).

---

## Part C. What an enterprise buyer or administrator expects

★ marks the ten that matter most. The choice of ten, and of "best", is my judgement from the evidence above, not a published ranking.

| # | Stage | Capability | Best example | Why it matters |
|---|---|---|---|---|
| 1 | Deploy | Environment types with clone and refresh | Salesforce sandboxes | Each purpose needs its own size and refresh rate. |
| 2 ★ | Deploy | Realistic data, masked automatically on every copy | Salesforce Data Mask & Seed | Without it, teams test on empty systems or expose personal data. |
| 3 | Deploy | A copied environment cannot reach the outside world | Dataverse administration mode | A test copy must not email customers or call live systems. |
| 4 | Deploy | Guided first-time setup | ServiceNow Setup Hub | New administrators do not know the order of steps. |
| 5 ★ | Develop | One container for all parts of a change, with its dependencies | Dataverse solutions | A change split across places arrives half-finished. |
| 6 | Develop | Readable config in Git, in both directions | Directus sync; Dataverse Git integration | Review needs differences a person can read. |
| 7 | Develop | One page per object: schema, screens, rules, data | Power Apps table hub | Builders think about the thing, not its storage tables. |
| 8 ★ | Develop | "Where used" before you change or delete | Salesforce; Power Apps | Fear of unknown effects stops all clean-up. |
| 9 | Develop | Tests an administrator can write | ServiceNow ATF | Those who know the process are rarely programmers. |
| 10 ★ | Promote | The same approved artifact goes through every stage | Power Platform pipelines | What was tested is exactly what reaches production. |
| 11 ★ | Promote | Connections and environment values checked before deploying | Power Platform pipelines | Missing connections break releases after the fact. |
| 12 | Promote | Quality gates that can block | Salesforce Lifecycle Center | Advice without a gate is skipped under pressure. |
| 13 | Promote | Reference data ships with the config that needs it | Salesforce custom metadata types | Rules without their lookup rows do not work. |
| 14 ★ | Promote | Separate, explicit consent for anything that destroys data | Directus sync | The worst deployments are the ones that succeed. |
| 15 | Promote | Staged schema change with an ordered backfill | Frappe patches; Dataverse staged upgrade | Real tables have rows that must be converted. |
| 16 ★ | Promote | Undo a deployment, and say plainly what will not come back | ServiceNow app rollback | Everyone asks "can we go back?" before approving. |
| 17 | Operate | Backup with field- and record-level restore | Salesforce Backup & Recover | Most losses are small; a full restore is too blunt. |
| 18 | Operate | A home page of what needs attention today | ServiceNow Admin Home | Otherwise users are the monitoring system. |
| 19 ★ | Operate | Health, alerts and failures for each app and automation | Power Platform Monitor | Failed automations are silent until someone complains. |
| 20 | Operate | Recommendations with the fix beside them | Power Platform Actions | A finding with no next step is ignored. |
| 21 ★ | Govern | Explain, compare and simulate one person's access | ServiceNow Access Analyzer | "Why can't they see this?" is a constant question, and auditors ask the reverse. |
| 22 | Govern | Security score against a baseline you control | Salesforce Health Check | It gives leaders one number, and staff a list to work through. |
| 23 | Govern | Config change log with before and after values | No clear leader; Salesforce's trail is partial | Auditors need who, what and when; support needs the old value. |
| 24 | Govern | Custom rule scans of config, per app or per change | ServiceNow Instance Scan | House rules hold only if a machine checks them. |
| 25 ★ | Support | Preview an upgrade and resolve each clash with local changes | ServiceNow Upgrade Center | Fear of breaking customisations is why customers fall behind. |

---

## Limits of this research

- **Could not open** (site refused or page missing): Salesforce developer docs, including the August 2026 quality-gates post and the field-conversion page; a ServiceNow post on automated skip resolution; the English Winter '25 Trailhead page. Claims from these rest on search summaries.
- **Not verified:**
  - Salesforce's current method for per-org connection values;
  - the official 15-day figure for deleted fields;
  - Salesforce's exact Object Manager menu;
  - whether ServiceNow is retiring App Engine Studio or the older Studio;
  - whether Microsoft offers masking for copied environments elsewhere. The copy page does not mention it; search found only a third-party tool.
- **Thin evidence:** I found no measured figures for ServiceNow upgrade effort, and no 2025–26 independent practitioner critique of Power Platform pipelines. The detailed critique used here is from 2024.
- **Bias:** most criticism of Salesforce tools comes from Gearset, Flosum and Salto, which sell alternatives.
- ServiceNow pages span several releases; menu names and limits may differ on the current one.
