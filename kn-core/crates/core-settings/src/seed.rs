//! The seeded definitions against the spec (spec p1/04 R10, C1): the tables below are copied
//! from the spec's "Seeded definitions" table and Appendix A, and from the Settings tables of the
//! later slices that seed core settings (spec p1/06, p2/02, p2/06). A change to a default changes the
//! spec and this table in the same PR.

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
    use kn_settings::{Definition, Exposure, Scope};
    use serde_json::{Value, json};

    use crate::definitions::embedded;

    /// A file of kn-notify's package document, read in place from kn-protocol (`kn-core/modules`; kn-notify
    /// registers its own version, kn-dev spec p4/07 C27).
    fn notify_file(path: &str) -> String {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../../../modules/kn-notify/kn-package.json")).unwrap();
        document["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == path)
            .and_then(|file| file["content"].as_str())
            .unwrap()
            .to_owned()
    }

    /// (key, default as JSON, scopes, exposure, protected): spec p1/04 → Seeded definitions.
    const SEEDED: &[(&str, &str, &str, &str, bool)] = &[
        ("db.tenant-tx.statement-timeout-ms", r#"30000"#, "P T N", "admin", true),
        (
            "db.platform-tx.statement-timeout-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        ("db.idle-in-transaction-timeout-ms", r#"60000"#, "P", "platform", false),
        ("db.migrate.lock-timeout-ms", r#"10000"#, "P", "platform", false),
        ("db.pool.acquire-timeout-ms", r#"20000"#, "P", "platform", false),
        ("service.shutdown.drain-delay-ms", r#"5000"#, "P", "platform", false),
        ("service.shutdown.deadline-ms", r#"30000"#, "P", "platform", false),
        ("service.health.check-timeout-ms", r#"2000"#, "P", "platform", false),
        ("service.startup.backoff-initial-ms", r#"1000"#, "P", "platform", false),
        ("service.startup.backoff-max-ms", r#"30000"#, "P", "platform", false),
        ("service.log-filter", r#""info""#, "P", "platform", false),
        ("telemetry.traces.sample-ratio", r#"1.0"#, "P", "platform", false),
        ("cache.backstop-ttl-seconds", r#"600"#, "P", "platform", false),
        ("query.page-size.default", r#"20"#, "P T N R U", "client", false),
        ("query.page-size.max-http", r#"200"#, "P T", "client", false),
        ("query.page-size.max-internal", r#"1000"#, "P", "platform", false),
        ("settings.value-max-bytes", r#"65536"#, "P", "platform", false),
        ("settings.cache.max-tenants", r#"10000"#, "P", "platform", false),
        ("tenancy.default-tier", r#""PROFESSIONAL""#, "P", "platform", false),
        ("users.locale.default", r#""en_US""#, "P N", "admin", false),
        ("users.timezone.default", r#""UTC""#, "P N", "admin", false),
        (
            "metadata.validation.regex-backtrack-limit",
            r#"1000000"#,
            "P",
            "platform",
            false,
        ),
        ("config.apply.max-request-bytes", r#"33554432"#, "P", "platform", false),
        ("config.apply.lock-timeout-ms", r#"10000"#, "P", "platform", false),
        ("config.apply.deadline-seconds", r#"120"#, "P", "platform", false),
        ("config.apply.admin-deadline-seconds", r#"30"#, "P", "platform", false),
        (
            "config.apply.public-ddl-lock-timeout-ms",
            r#"2000"#,
            "P",
            "platform",
            false,
        ),
        ("config.apply.max-files", r#"40000"#, "P", "platform", false),
        ("config.apply.max-steps", r#"10000"#, "P", "platform", false),
        (
            "config.plan.condition-check-max-records",
            r#"100000"#,
            "P",
            "platform",
            false,
        ),
        ("config.plan.max-problems", r#"200"#, "P", "platform", false),
        ("config.apply.approval-ttl-seconds", r#"3600"#, "P", "platform", false),
        ("config.apply.destructive-by-pat", r#"false"#, "N", "admin", false),
        ("config.managed-by-git", r#""off""#, "N", "client", false),
        ("bundle.max-unpacked-bytes", r#"33554432"#, "P", "client", false),
        ("bundle.max-files", r#"40000"#, "P", "client", false),
        ("export.max-items", r#"10000"#, "P", "platform", false),
        ("export.max-files", r#"40000"#, "P", "platform", false),
        ("export.max-content-bytes", r#"16777216"#, "P", "platform", false),
        ("export.max-response-bytes", r#"33554432"#, "P", "platform", false),
        ("export.max-graph-edges", r#"100000"#, "P", "platform", false),
        ("export.max-schema-nodes", r#"100000"#, "P", "platform", false),
        ("export.max-schema-depth", r#"64"#, "P", "platform", false),
        (
            "export.max-platform-definition-bytes",
            r#"4194304"#,
            "P",
            "platform",
            false,
        ),
        ("events.max-payload-bytes", r#"0"#, "P", "platform", false),
        ("events.outbox.relay.tasks", r#"4"#, "P", "platform", false),
        ("events.outbox.relay.batch-size", r#"500"#, "P", "platform", false),
        ("events.outbox.relay.poll-ms", r#"100"#, "P", "platform", false),
        ("events.outbox.relay.ack-timeout-ms", r#"5000"#, "P", "platform", false),
        (
            "events.outbox.relay.idle-in-transaction-timeout-ms",
            r#"15000"#,
            "P",
            "platform",
            false,
        ),
        ("events.broadcast.idle-heartbeat-ms", r#"5000"#, "P", "platform", false),
        ("events.subscribe.retry-ms", r#"5000"#, "P", "platform", false),
        ("events.stale-filter.max-records", r#"100000"#, "P", "platform", false),
        (
            "events.stream.kelta-records.max-age-ms",
            r#"86400000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kelta-records.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kn-config.max-age-ms",
            r#"86400000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kn-config.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        // Spec p3/09 C4.
        (
            "events.stream.kelta-events.max-age-ms",
            r#"86400000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kelta-events.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        ("events.stream.kn-inval.max-age-ms", r#"300000"#, "P", "platform", false),
        (
            "events.stream.kn-inval.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        ("events.outbox.stats-interval-ms", r#"15000"#, "P", "platform", false),
        // Spec p1/06 → Settings.
        ("tenancy.reserved-slugs", r#"[]"#, "P", "platform", false),
        (
            "tenancy.admin-profile",
            r#""System Administrator""#,
            "P",
            "platform",
            false,
        ),
        // Spec p1/07 → Contracts touched.
        ("metadata.ddl.lock-timeout-ms", r#"5000"#, "P", "platform", false),
        // Spec p1/08 → Contracts touched.
        ("query.filter.in-max-values", r#"200"#, "P", "platform", false),
        ("query.cascade.max-records", r#"10000"#, "P T N", "platform", false),
        // Kn-dev spec p2/42 R14.
        ("query.hierarchy.max-depth", r#"32"#, "P T N", "platform", false),
        (
            "history.audit.default-range-seconds",
            r#"86400"#,
            "P",
            "platform",
            false,
        ),
        ("history.audit.max-range-seconds", r#"2678400"#, "P", "platform", false),
        // Spec p2/03 → Limits.
        ("query.include.max-depth", r#"3"#, "P", "client", false),
        ("query.include.max-paths", r#"10"#, "P", "client", false),
        ("query.include.max-resources", r#"5000"#, "P T N", "platform", false),
        ("query.aggregate.max-group-by", r#"3"#, "P", "platform", false),
        ("query.aggregate.max-groups", r#"1000"#, "P T N", "platform", false),
        ("query.aggregate.avg-scale", r#"6"#, "P T N", "platform", false),
        // Kn-dev spec p2/43 R8.
        ("query.aggregate.auto-max-buckets", r#"100"#, "P T N", "platform", false),
        // Kn-dev spec p8/09 R20.
        ("query.metrics.max-dimensions", r#"10"#, "P T N", "platform", false),
        (
            "query.metrics.max-driver-dimensions",
            r#"5"#,
            "P T N",
            "platform",
            false,
        ),
        ("query.metrics.drivers-top", r#"5"#, "P T N", "platform", false),
        // Kn-dev spec p11/01 R42: the report limits.
        ("reports.max-groups", r#"5000"#, "P T N", "admin", false),
        ("reports.max-records", r#"2000"#, "P T N", "admin", false),
        ("reports.max-live-seconds", r#"20"#, "P T N", "admin", false),
        ("reports.max-path-depth", r#"2"#, "P T N", "admin", false),
        ("reports.max-definition-bytes", r#"262144"#, "P T N", "admin", false),
        ("reports.concurrency.per-user", r#"2"#, "P T N", "admin", false),
        ("reports.concurrency.per-tenant", r#"4"#, "P T N", "admin", false),
        ("reports.concurrency.wait-ms", r#"2000"#, "P T N", "admin", false),
        ("reports.max-background-seconds", r#"300"#, "P T N", "admin", false),
        ("reports.background.max-per-user", r#"2"#, "P T N", "admin", false),
        ("reports.results.retention-hours", r#"24"#, "P T N", "admin", false),
        ("reports.runs.retention-days", r#"90"#, "P T N", "admin", false),
        ("reports.max-per-user", r#"200"#, "P T N", "admin", false),
        ("reports.max-shares", r#"50"#, "P T N", "admin", false),
        // Kn-dev spec p11/04 R6.
        ("reports.versions.max-per-report", r#"50"#, "P T N", "admin", false),
        ("reports.grantees.max-per-minute", r#"60"#, "P T N", "admin", false),
        // Kn-dev spec p11/03 R15 to R17.
        ("reports.ai.drafts", r#"false"#, "N", "admin", false),
        ("reports.ai.summaries", r#"false"#, "N", "admin", false),
        ("reports.ai.model", r#"null"#, "N", "admin", false),
        ("reports.ai.leave-out-personal", r#"true"#, "N", "admin", false),
        ("reports.ai.instructions", r#""""#, "N", "admin", false),
        ("reports.ai.min-group-records", r#"5"#, "P T N", "admin", false),
        (
            "reports.ai.max-requests-per-user-per-hour",
            r#"30"#,
            "P T N",
            "admin",
            false,
        ),
        ("reports.ai.max-attempts", r#"3"#, "P T N", "admin", false),
        ("reports.ai.max-seconds", r#"120"#, "P T N", "admin", false),
        ("reports.ai.max-catalog-bytes", r#"65536"#, "P T N", "admin", false),
        ("reports.ai.max-facts", r#"120"#, "P T N", "admin", false),
        ("reports.ai.retention-hours", r#"24"#, "P T N", "admin", false),
        // Kn-dev spec p11/05: a report on paper and as a file.
        ("reports.paper.size", r#""A4""#, "P T N", "admin", false),
        ("reports.files.max-pages", r#"100"#, "P T N", "admin", false),
        ("reports.files.max-records", r#"50000"#, "P T N", "admin", false),
        ("reports.files.retention-hours", r#"24"#, "P T N", "admin", false),
        ("reports.files.max-per-user-per-hour", r#"30"#, "P T N", "admin", false),
        ("reports.files.max-bytes", r#"10485760"#, "P T N", "admin", false),
        (
            "reports.files.max-tenant-bytes",
            r#"1073741824"#,
            "P T N",
            "admin",
            false,
        ),
        ("reports.files.summary-seconds", r#"30"#, "P T N", "admin", false),
        // Kn-dev spec p11/06: schedules, copies and alerts.
        (
            "reports.schedules.min-interval-minutes",
            r#"15"#,
            "P T N",
            "admin",
            false,
        ),
        ("reports.schedules.max-per-user", r#"20"#, "P T N", "admin", false),
        ("reports.schedules.max-recipients", r#"200"#, "P T N", "admin", false),
        ("reports.schedules.max-runs-per-day", r#"200"#, "P T N", "admin", false),
        ("reports.schedules.max-tests-per-hour", r#"10"#, "P T N", "admin", false),
        ("reports.deliveries.max-at-once", r#"1"#, "P T N", "admin", false),
        (
            "reports.deliveries.max-delay-minutes",
            r#"120"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "reports.deliveries.max-tenant-bytes",
            r#"1073741824"#,
            "P T N",
            "admin",
            false,
        ),
        ("reports.deliveries.figures-in-mail", r#"true"#, "P T N", "admin", false),
        // Kn-dev spec p11/07 R5, R9, R15, R17.
        ("reports.reuse.max-seconds", r#"900"#, "P T N", "admin", false),
        ("reports.flow.max-groups", r#"200"#, "P T N", "admin", false),
        ("reports.flow.max-sends-per-day", r#"500"#, "P T N", "admin", false),
        ("ui.home.max-reports", r#"6"#, "P T N", "client", false),
        ("ui.home.reports", r#"[]"#, "U", "client", false),
        ("reports.copies.allowed-domains", r#"[]"#, "P N", "admin", false),
        ("calendar.week-start", r#"1"#, "P T N", "client", false),
        // Kn-dev spec p10/08 C10: retention, erasure and legal hold.
        (
            "retention.max-policies-per-collection",
            r#"10"#,
            "P T N",
            "admin",
            false,
        ),
        ("retention.policies.dry-run", r#"true"#, "P N", "admin", false),
        ("erasure.grace-days", r#"0"#, "P T N", "admin", false),
        ("erasure.max-set-size", r#"100000"#, "P T N", "admin", false),
        ("erasure.max-depth", r#"5"#, "P T N", "admin", false),
        ("erasure.max-open-requests", r#"5"#, "P T N", "admin", false),
        ("erasure.batch-size", r#"100"#, "P T N", "admin", false),
        ("legal-hold.max-active", r#"100"#, "P T N", "admin", false),
        ("legal-hold.max-depth", r#"5"#, "P T N", "admin", false),
        // Kn-dev spec p10/17 C9.
        ("analytics.enabled", r#"false"#, "P", "platform", false),
        ("analytics.pii.allowed", r#"false"#, "P T N", "admin", true),
        ("analytics.sensitive.allowed", r#"false"#, "P T N", "admin", true),
        ("analytics.tombstone.retention-days", r#"90"#, "P T N", "admin", false),
        ("analytics.max-views", r#"50"#, "P T N", "admin", false),
        ("analytics.max-columns", r#"200"#, "P T N", "admin", false),
        ("analytics.deprecation.min-days", r#"30"#, "P T N", "admin", false),
        ("analytics.watermark-lag-seconds", r#"60"#, "P T N", "admin", false),
        (
            "analytics.reader.max-statement-seconds",
            r#"300"#,
            "P",
            "platform",
            false,
        ),
        ("analytics.changes.retention-days", r#"365"#, "P T N", "admin", false),
        ("analytics.health.interval-seconds", r#"60"#, "P", "platform", false),
        ("analytics.replica.max-lag-seconds", r#"300"#, "P", "platform", false),
        ("analytics.freshness.stale-seconds", r#"86400"#, "P T N", "admin", false),
        ("analytics.drift.auto-repair", r#"true"#, "P", "platform", false),
        ("analytics.index.sync-rows", r#"5000000"#, "P", "platform", false),
        ("analytics.max-node-grants", r#"20"#, "P T N", "admin", false),
        ("quota.analytics-schemas", r#"10"#, "P T N", "admin", true),
        // Kn-dev spec p10/20 R28.
        ("calendar.default", r#"null"#, "P T N O", "client", false),
        ("calendar.max-depth", r#"5"#, "P", "platform", false),
        ("calendar.max-range-days", r#"3660"#, "P T N", "admin", false),
        ("calendar.max-shift-days", r#"31"#, "P T N", "admin", false),
        ("calendar.max-list", r#"366"#, "P T N", "admin", false),
        ("calendar.max-batch", r#"200"#, "P T N", "admin", false),
        ("quota.calendars", r#"200"#, "P T N", "admin", true),
        ("quota.calendar-rules-per-calendar", r#"500"#, "P T N", "admin", true),
        ("quota.calendar-days-per-calendar", r#"5000"#, "P T N", "admin", true),
        ("quota.schedules-per-calendar", r#"50"#, "P T N", "admin", true),
        ("quota.cutoff-rules-per-calendar", r#"100"#, "P T N", "admin", true),
        // Kn-dev spec p10/07 R11, R20, R29: data snapshots.
        ("snapshots.max-items", r#"500"#, "P T N", "admin", false),
        ("snapshots.max-bytes", r#"1048576"#, "P T N", "admin", false),
        ("snapshots.max-records-per-selector", r#"200"#, "P T N", "admin", false),
        ("snapshots.max-selectors", r#"50"#, "P T N", "admin", false),
        ("snapshots.capture-deadline-ms", r#"10000"#, "P", "admin", false),
        ("snapshots.max-retain-days", r#"0"#, "P T N", "admin", false),
        ("snapshots.default-retain-days", r#"0"#, "P T N", "admin", false),
        ("snapshots.min-age-before-delete-days", r#"1"#, "P T N", "admin", false),
        (
            "snapshots.max-bytes-per-tenant",
            r#"1073741824"#,
            "P T N",
            "admin",
            false,
        ),
        // Kn-dev spec p10/12 R22-R26, R30: the LLM step.
        ("llm.platform-enabled", r#"true"#, "P", "platform", false),
        ("llm.enabled", r#"false"#, "P T N", "admin", true),
        ("llm.replay.mode", r#""off""#, "P N", "admin", true),
        ("llm.calls.record-content", r#""output""#, "P T N", "admin", false),
        ("llm.max-calls-per-minute", r#"60"#, "P T", "platform", false),
        ("llm.max-deferrals", r#"10"#, "P T", "platform", false),
        ("llm.max-calls-per-run", r#"50"#, "P T N", "admin", false),
        ("llm.max-input-bytes", r#"262144"#, "P T N", "admin", false),
        ("llm.call.default-timeout-seconds", r#"60"#, "P", "platform", false),
        ("llm.call.max-timeout-seconds", r#"120"#, "P", "platform", false),
        ("llm.call.connect-timeout-ms", r#"5000"#, "P", "platform", false),
        ("llm.call.max-response-bytes", r#"1048576"#, "P", "platform", false),
        ("llm.max-repair-attempts", r#"1"#, "P T N", "admin", false),
        ("llm.calls.max-content-bytes", r#"65536"#, "P T N", "admin", false),
        ("llm.calls.keep-days", r#"365"#, "P T N", "admin", false),
        ("llm.recordings.max-per-tenant", r#"2000"#, "P T N", "admin", false),
        ("quota.llm-tokens-per-month", r#"null"#, "P T N", "admin", true),
        ("quota.llm-models", r#"20"#, "P T N", "admin", true),
        ("quota.llm-prompts", r#"500"#, "P T N", "admin", true),
        // Kn-dev spec p10/06 R26, R28: calculation runs.
        // Kn-dev spec p10/10 R2, R8, R11: reach relations and an assignment's extra nodes.
        ("reach.relations.max", r#"20"#, "P T N", "admin", false),
        ("reach.resolve.max-rows", r#"1000"#, "P T N", "admin", false),
        ("org-tree.assignment-nodes.max", r#"5000"#, "P T N", "admin", false),
        ("calc.max-subjects", r#"500000"#, "P T N", "admin", false),
        ("calc.chunk-size", r#"200"#, "P T N", "admin", false),
        ("calc.max-parallel-chunks", r#"4"#, "P T N", "admin", false),
        ("calc.max-active-runs", r#"2"#, "P T N", "admin", false),
        ("calc.subject-timeout-ms", r#"5000"#, "P T N", "admin", false),
        // Kn-dev spec p10/16 C10.
        (
            "connectors.call.default-timeout-seconds",
            r#"30"#,
            "P",
            "platform",
            false,
        ),
        ("connectors.call.max-timeout-seconds", r#"120"#, "P", "platform", false),
        ("connectors.call.max-per-minute", r#"3000"#, "P T", "platform", false),
        ("connectors.call.max-in-flight", r#"256"#, "P", "platform", false),
        ("connectors.call.honor-retry-after", r#"true"#, "P", "platform", false),
        ("connectors.call.max-pause-seconds", r#"300"#, "P", "platform", false),
        ("connectors.record.max-bytes", r#"16384"#, "P", "platform", false),
        ("connectors.poll.min-seconds", r#"5"#, "P", "platform", false),
        (
            "connectors.callback.max-timeout-seconds",
            r#"2592000"#,
            "P",
            "platform",
            false,
        ),
        ("connectors.inbound.max-body-bytes", r#"262144"#, "P", "platform", false),
        (
            "connectors.inbound.max-concurrent-verifications",
            r#"16"#,
            "P",
            "platform",
            false,
        ),
        (
            "connectors.inbound.max-tolerance-seconds",
            r#"900"#,
            "P",
            "platform",
            false,
        ),
        (
            "connectors.inbound.audit-window-seconds",
            r#"300"#,
            "P",
            "platform",
            false,
        ),
        ("connectors.oauth2.skew-seconds", r#"60"#, "P", "platform", false),
        ("connectors.oauth2.max-ttl-seconds", r#"3600"#, "P", "platform", false),
        ("connectors.double.allowed", r#"true"#, "P T N", "platform", false),
        ("connectors.requests.retention-days", r#"90"#, "P T N", "admin", false),
        ("connectors.events.max-orphans", r#"1000"#, "P", "platform", false),
        ("connectors.system-callers", r#"["kn-notify"]"#, "P", "platform", false),
        ("quota.connectors", r#"50"#, "P T N", "admin", true),
        ("calc.chunk-timeout-seconds", r#"120"#, "P T N", "admin", false),
        ("calc.chunk-max-attempts", r#"5"#, "P", "platform", false),
        ("calc.max-input-bytes", r#"262144"#, "P T N", "admin", false),
        ("calc.max-run-input-bytes", r#"4294967296"#, "P T N", "admin", false),
        ("calc.max-output-bytes", r#"1048576"#, "P T N", "admin", false),
        ("calc.max-rows-per-commit", r#"2000"#, "P", "platform", false),
        ("calc.max-trace-bytes", r#"65536"#, "P T N", "admin", false),
        ("calc.plan-batch-size", r#"2000"#, "P", "platform", false),
        ("calc.max-explicit-subjects", r#"10000"#, "P T N", "admin", false),
        ("calc.queue-timeout-minutes", r#"1440"#, "P T N", "admin", false),
        ("calc.verify.max-differences", r#"50"#, "P T N", "admin", false),
        ("calc.retention.max-age-days", r#"0"#, "P T N", "admin", false),
        ("calc.inputs.keep-days-after-close", r#"0"#, "P T N", "admin", false),
        ("calc.verify.sample-percent", r#"1"#, "P T N", "admin", false),
        (
            "quota.calculation-subjects-per-month",
            r#"null"#,
            "P T N",
            "admin",
            true,
        ),
        ("api.request-timeout-seconds", r#"25"#, "P", "platform", false),
        ("api.retry-after-seconds", r#"1"#, "P", "platform", false),
        ("api.authz-refresh-wait-ms", r#"5000"#, "P", "platform", false),
        // Spec p1/09a X4e: the claim page's link, blank (no link) until Phase 2.
        ("platform.ui-base-url", r#""""#, "P", "platform", false),
        ("platform.public-base-url", r#""""#, "P", "platform", false),
        // Kn-dev spec p4/02 C27: the module signing keys and the module calls.
        ("modules.signing.rotation-days", r#"30"#, "P", "platform", false),
        (
            "modules.signing.min-rotation-interval-seconds",
            r#"60"#,
            "P",
            "platform",
            false,
        ),
        ("modules.assertion.lifetime-seconds", r#"30"#, "P", "platform", false),
        ("modules.jwks.max-age-seconds", r#"300"#, "P", "platform", false),
        ("modules.principal-token.timeout-ms", r#"2000"#, "P", "platform", false),
        // Kn-dev spec p5/01 C10, C19: the delegated token cache's bound.
        (
            "modules.delegated-token.cache-entries",
            r#"10000"#,
            "P",
            "platform",
            false,
        ),
        // Kn-dev spec p4/03 C33: the lifecycle notices.
        ("modules.notices.timeout-ms", r#"10000"#, "P", "platform", false),
        ("modules.notices.max-attempts", r#"8"#, "P", "platform", false),
        ("modules.notices.backoff-seconds", r#"5"#, "P", "platform", false),
        // Kn-dev spec p4/04 C33: module calls, tasks, settings, credential reads, health.
        ("modules.calls.connect-timeout-ms", r#"2000"#, "P", "platform", false),
        (
            "modules.actions.max-response-bytes",
            r#"1048576"#,
            "P",
            "platform",
            false,
        ),
        ("modules.tasks.max-duration-seconds", r#"86400"#, "P", "platform", false),
        (
            "modules.tasks.max-pending-per-install",
            r#"1000"#,
            "P",
            "platform",
            false,
        ),
        ("modules.settings.max-bytes", r#"16384"#, "P", "platform", false),
        (
            "modules.credential-reads.max-per-minute",
            r#"60"#,
            "P",
            "platform",
            false,
        ),
        ("modules.health.timeout-ms", r#"2000"#, "P", "platform", false),
        ("modules.health.checks-per-minute", r#"12"#, "P", "platform", false),
        ("modules.breaker.failure-threshold", r#"5"#, "P", "platform", false),
        ("modules.breaker.open-seconds", r#"30"#, "P", "platform", false),
        ("modules.breaker.max-open-seconds", r#"300"#, "P", "platform", false),
        // Kn-dev spec p4/06 C22: the module route proxy's limits.
        ("modules.routes.max-body-bytes", r#"4194304"#, "P", "platform", false),
        (
            "modules.routes.max-response-bytes",
            r#"16777216"#,
            "P",
            "platform",
            false,
        ),
        // Kn-dev spec p4/16: a `responseMode: stream` answer's Content-Length cap.
        (
            "modules.routes.max-stream-bytes",
            r#"5368709120"#,
            "P",
            "platform",
            false,
        ),
        (
            "modules.routes.response-media-types",
            r#"["application/json","application/*+json","text/event-stream","text/plain","text/csv","application/pdf","application/octet-stream","image/png","image/jpeg","image/gif","image/webp"]"#,
            "P",
            "platform",
            false,
        ),
        (
            "modules.routes.stream-idle-timeout-ms",
            r#"300000"#,
            "P",
            "platform",
            false,
        ),
        ("modules.routes.stream-max-seconds", r#"3600"#, "P", "platform", false),
        (
            "modules.routes.ws-max-message-bytes",
            r#"1048576"#,
            "P",
            "platform",
            false,
        ),
        ("modules.routes.max-in-flight", r#"512"#, "P", "platform", false),
        // Kn-dev spec p4/05 C25.
        (
            "modules.events.backoff-seconds",
            r#"[5,30,120,600,3600]"#,
            "P",
            "platform",
            false,
        ),
        ("modules.events.max-in-flight", r#"8"#, "P", "platform", false),
        ("modules.events.max-payload-bytes", r#"65536"#, "P", "platform", false),
        (
            "modules.events.publish-max-per-minute",
            r#"600"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kn-module-deliveries.max-age-ms",
            r#"604800000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.stream.kn-module-deliveries.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.consumer.kn-module-deliveries.ack-wait-ms",
            r#"45000"#,
            "P",
            "platform",
            false,
        ),
        (
            "events.consumer.kn-module-deliveries.handler-timeout-ms",
            r#"40000"#,
            "P",
            "platform",
            false,
        ),
        (
            "modules.routes.max-in-flight-per-tenant",
            r#"64"#,
            "P",
            "platform",
            false,
        ),
        (
            "modules.routes.max-in-flight-public-per-tenant",
            r#"16"#,
            "P",
            "platform",
            false,
        ),
        ("modules.routes.max-streams", r#"1024"#, "P", "platform", false),
        ("modules.routes.max-streams-per-tenant", r#"64"#, "P", "platform", false),
        (
            "modules.routes.max-buffered-bytes",
            r#"268435456"#,
            "P",
            "platform",
            false,
        ),
        // Spec p1/11 → Settings this slice reads or adds (X18).
        ("ui.http.timeout-ms", r#"30000"#, "P T", "client", false),
        ("ui.manifest.recheck-seconds", r#"60"#, "P T N", "client", false),
        // Kn-dev spec ops/ui-portability R27: the size of one rich-text document.
        ("records.rich-text.max-bytes", r#"262144"#, "P N", "admin", false),
        // Spec p2/05 → Map settings: no provider until an operator picks one.
        ("ui.map.image-url", r#"null"#, "P N", "client", false),
        ("ui.map.style", r#"null"#, "P N", "client", false),
        // Spec p2/16: tenant-only budgets and pinned formula timezone.
        ("formula.max-expression-bytes", "65536", "N", "admin", false),
        ("formula.max-nesting", "512", "N", "admin", false),
        ("formula.max-evaluation-steps", "1000000", "N", "admin", false),
        ("formula.max-output-bytes", "1048576", "N", "admin", false),
        ("formula.time-zone", r#""UTC""#, "N", "admin", false),
        ("ui.map.access-token", r#"null"#, "P N", "client", false),
        ("ui.map.zoom", r#"null"#, "P N", "client", false),
        // Kn-dev spec p2/45 R24: no tile provider until an operator picks one.
        ("ui.map.tile-url", r#"null"#, "P N", "client", false),
        ("ui.map.attribution", r#"null"#, "P N", "client", false),
        ("ui.map.max-zoom", r#"19"#, "P N", "client", false),
        // Spec p2/02 → Settings.
        ("realtime.socket.max-per-tenant", r#"100"#, "P T N", "admin", true),
        ("realtime.socket.max-per-user", r#"20"#, "P T N", "admin", true),
        ("realtime.socket.max-per-process", r#"10000"#, "P", "platform", false),
        ("realtime.socket.max-subscriptions", r#"50"#, "P T N", "admin", true),
        ("realtime.socket.max-message-bytes", r#"4096"#, "P", "platform", false),
        // Spec p2/32 §9.9.
        ("search.text-config", r#""english""#, "P T N", "admin", false),
        ("search.query.min-length", r#"3"#, "P T N", "admin", false),
        ("search.query.min-prefix-length", r#"3"#, "P", "platform", false),
        ("search.page.default-size", r#"20"#, "P T N", "admin", false),
        ("search.page.max-size", r#"100"#, "P", "platform", false),
        ("search.label.max-length", r#"500"#, "P T N", "admin", false),
        ("search.page.overfetch", r#"2"#, "P", "platform", false),
        ("search.query.max-length", r#"256"#, "P", "platform", false),
        ("search.query.max-terms", r#"16"#, "P", "platform", false),
        ("search.index.max-field-bytes", r#"262144"#, "P", "platform", false),
        ("search.reindex.batch-size", r#"500"#, "P", "platform", false),
        ("search.reindex.poll-seconds", r#"15"#, "P", "platform", false),
        ("search.reindex.max-attempts", r#"5"#, "P", "platform", false),
        ("search.reindex.lease-seconds", r#"120"#, "P", "platform", false),
        ("search.retry.base-delay-seconds", r#"30"#, "P", "platform", false),
        ("search.retry.max-attempts", r#"10"#, "P", "platform", false),
        ("search.retry.max-delay-seconds", r#"3600"#, "P", "platform", false),
        ("search.coverage.interval-seconds", r#"3600"#, "P", "platform", false),
        ("search.coverage.grace-seconds", r#"300"#, "P", "platform", false),
        (
            "realtime.socket.client-messages-per-minute",
            r#"300"#,
            "P",
            "platform",
            false,
        ),
        ("realtime.socket.send-queue-messages", r#"256"#, "P", "platform", false),
        ("realtime.socket.ping-interval-ms", r#"30000"#, "P", "platform", false),
        (
            "realtime.delivery.max-concurrent-reads",
            r#"32"#,
            "P",
            "platform",
            false,
        ),
        // Kn-dev spec p9/05 R19 → Batching.
        ("realtime.delivery.max-batch-events", r#"100"#, "P", "platform", false),
        // Spec p2/01 → Settings.
        ("pat.max-live-per-user", r#"10"#, "P N", "client", false),
        ("pat.max-lifetime-days", r#"365"#, "P N", "client", false),
        ("pat.self-service-enabled", r#"true"#, "P N R", "client", false),
        // Spec p2/06 → Seeded definitions.
        ("quota.max-users", r#"100"#, "P T N", "admin", true),
        ("quota.max-portal-users", r#"1000"#, "P T N", "admin", true),
        ("quota.max-collections", r#"200"#, "P T N", "admin", true),
        ("quota.max-fields-per-collection", r#"500"#, "P T N", "admin", true),
        ("quota.api-calls-per-day", r#"null"#, "P T N", "admin", true),
        // Kn-dev spec p6/03 C8, C10.
        ("quota.max-sandboxes", r#"3"#, "P T N", "admin", true),
        ("quota.max-org-nodes", r#"1000"#, "P T N", "admin", true),
        ("quota.max-tree-depth", r#"8"#, "P T N", "admin", true),
        // Kn-dev spec p9/10 → Settings.
        ("quota.max-custom-domains", r#"25"#, "P T N", "admin", true),
        ("quota.custom-domain-adds-per-day", r#"20"#, "P T N", "admin", true),
        // Kn-dev spec p9/09 R8.
        ("quota.max-email-domains", r#"25"#, "P T N", "admin", true),
        ("quota.email-domain-adds-per-day", r#"20"#, "P T N", "admin", true),
        ("domains.challenge.label", r#""_kn-challenge""#, "P", "platform", true),
        ("domains.dns.resolvers", r#"[]"#, "P", "platform", true),
        ("domains.dns.timeout-ms", r#"2000"#, "P", "platform", true),
        ("domains.dns.attempts", r#"2"#, "P", "platform", true),
        ("domains.check.min-interval-seconds", r#"10"#, "P", "platform", true),
        ("domains.check.deadline-ms", r#"10000"#, "P", "platform", true),
        ("domains.check.history-size", r#"20"#, "P", "platform", true),
        ("domains.takeover.confirm-seconds", r#"300"#, "P", "platform", true),
        ("domains.check.pending-interval-minutes", r#"5"#, "P", "platform", true),
        ("domains.pending-ttl-hours", r#"168"#, "P", "platform", true),
        ("domains.recheck-interval-hours", r#"24"#, "P", "platform", true),
        ("domains.lapse-after-hours", r#"72"#, "P", "platform", true),
        ("domains.lapsed-retention-days", r#"30"#, "P", "platform", true),
        ("domains.reserved-suffixes", r#"[]"#, "P", "platform", true),
        ("domains.routing-target", r#"null"#, "P", "platform", true),
        ("domains.acme.directory-url", r#"null"#, "P", "platform", true),
        (
            "domains.acme.terms-of-service-agreed",
            r#"false"#,
            "P",
            "platform",
            true,
        ),
        ("domains.acme.contact", r#"[]"#, "P", "platform", true),
        ("domains.acme.http-timeout-ms", r#"10000"#, "P", "platform", true),
        ("domains.acme.order-timeout-seconds", r#"300"#, "P", "platform", true),
        ("domains.acme.activation-delay-seconds", r#"10"#, "P", "platform", true),
        ("domains.acme.renew-before-days", r#"30"#, "P", "platform", true),
        ("domains.acme.max-orders-per-hour", r#"50"#, "P", "platform", true),
        ("domains.acme.backoff-initial-minutes", r#"60"#, "P", "platform", true),
        ("domains.acme.backoff-max-hours", r#"24"#, "P", "platform", true),
        ("domains.acme.revocation-attempts", r#"5"#, "P", "platform", true),
        ("sandboxes.excluded-types", r#"["auth-methods"]"#, "P N", "admin", false),
        (
            "sandboxes.excluded-settings",
            r#"["config.managed-by-git"]"#,
            "P N",
            "admin",
            false,
        ),
        // Spec p2/34 R24.
        ("quota.ui-routes", r#"500"#, "P T N", "admin", true),
        ("quota.ui-slot-assignments", r#"1000"#, "P T N", "admin", true),
        // Kn-dev spec p8/33 R1.
        ("quota.ui-view-templates", r#"100"#, "P T N", "admin", true),
        // Kn-dev spec p8/23 R11.
        ("quota.ui-record-actions", r#"200"#, "P T N", "admin", true),
        // Kn-dev spec p8/25 R4, R7: record entries.
        ("entries.max-body-bytes", r#"32768"#, "P T N", "admin", false),
        ("entries.max-per-record", r#"500"#, "P T N", "admin", false),
        // Kn-dev spec p8/26 R23, R28: list selection and export limits.
        ("list.selection.max", r#"10000"#, "P T N", "client", false),
        ("data-export.max-rows", r#"50000"#, "P T N", "admin", false),
        ("data-export.deadline-seconds", r#"60"#, "P T N", "admin", false),
        ("quota.record-entries", r#"100000"#, "P T N", "admin", true),
        ("quota.reports", r#"500"#, "P T N", "admin", true),
        // Spec p2/41 → Copy.
        ("quota.ui-messages", r#"5000"#, "P T N", "admin", true),
        // Spec p4/01 C16.
        ("quota.module-versions", r#"100"#, "P T N", "admin", true),
        // Spec p4/03 C20.
        ("quota.module-installs", r#"25"#, "P T N", "admin", true),
        // Kn-dev spec p6/10 C14.
        ("apis.call.default-timeout-seconds", r#"30"#, "P", "platform", false),
        ("apis.call.max-timeout-seconds", r#"120"#, "P", "platform", false),
        ("apis.call.connect-timeout-ms", r#"5000"#, "P", "platform", false),
        ("apis.call.max-request-bytes", r#"262144"#, "P", "platform", false),
        ("apis.call.max-response-bytes", r#"1048576"#, "P", "platform", false),
        ("apis.max-operations", r#"100"#, "P", "platform", false),
        ("apis.call.private-hosts", r#"[]"#, "P", "platform", false),
        ("apis.call.max-per-minute", r#"3000"#, "P T", "platform", false),
        ("apis.call.max-deferrals", r#"10"#, "P T", "platform", false),
        ("quota.apis", r#"50"#, "P T N", "admin", true),
        ("quota.egress-hosts", r#"20"#, "P T N", "admin", true),
        // Kn-dev spec p10/02 R2, R12, R19, R20: atomic requests.
        ("atomic.max-operations", r#"100"#, "P T N", "client", false),
        ("atomic.max-body-bytes", r#"1048576"#, "P", "platform", false),
        ("atomic.max-written-rows", r#"1000"#, "P T N", "admin", false),
        ("atomic.deadline-ms", r#"20000"#, "P", "platform", false),
        ("atomic.max-errors", r#"50"#, "P", "platform", false),
        ("atomic.idempotency-ttl-hours", r#"24"#, "P N", "admin", false),
        (
            "atomic.idempotency-retention.dry-run",
            r#"false"#,
            "P N",
            "admin",
            false,
        ),
        ("atomic.max-stored-response-bytes", r#"262144"#, "P", "platform", false),
        // Kn-dev spec p6/09 C13, C15.
        ("bulk.max-rows", r#"10000"#, "P T N", "admin", false),
        ("bulk.max-columns", r#"200"#, "P T N", "admin", false),
        ("bulk.max-file-bytes", r#"10485760"#, "P T N", "client", false),
        ("bulk.max-active-jobs", r#"2"#, "P T N", "admin", false),
        ("bulk.max-active-jobs-per-user", r#"2"#, "P T N", "admin", false),
        ("bulk.rows-per-second", r#"100"#, "P T N", "admin", false),
        ("bulk.batch-size", r#"200"#, "P T N", "admin", false),
        ("bulk.batch-max-seconds", r#"10"#, "P", "platform", false),
        ("bulk.batch-timeout-seconds", r#"60"#, "P", "platform", false),
        ("bulk.batch-retry.max-attempts", r#"5"#, "P", "platform", false),
        ("bulk.batch-retry.backoff-seconds", r#"5"#, "P", "platform", false),
        ("bulk.cancel-lock-timeout-ms", r#"15000"#, "P", "platform", false),
        ("org-tree.lock-timeout-ms", r#"2000"#, "P", "platform", false),
        ("org-tree.reach-array-max", r#"2048"#, "P", "platform", false),
        // Kn-dev spec p9/12 R35, R37, R40, R43: offboarding and export limits.
        (
            "org-tree.offboarding.purge-delay-hours",
            r#"24"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "org-tree.offboarding.min-purge-delay-hours",
            r#"0"#,
            "P T",
            "admin",
            true,
        ),
        (
            "org-tree.offboarding.export-retention-days",
            r#"30"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "org-tree.offboarding.unconfirmed-days",
            r#"30"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "org-tree.offboarding.quiesce-timeout-ms",
            r#"60000"#,
            "P T",
            "platform",
            false,
        ),
        (
            "org-tree.exports.max-tenant-bytes",
            r#"2147483648"#,
            "P T N",
            "admin",
            true,
        ),
        ("org-tree.invitations.max-per-hour", r#"100"#, "P T N", "admin", false),
        (
            "org-tree.invitations.retention.max-age-days",
            r#"30"#,
            "P N",
            "admin",
            false,
        ),
        (
            "org-tree.invitations.retention.dry-run",
            r#"false"#,
            "P N",
            "admin",
            false,
        ),
        ("bulk.max-concurrent-creates", r#"2"#, "P", "platform", false),
        // Kn-dev spec p10/15 R23.
        ("api.openapi-max-bytes", r#"8388608"#, "P", "platform", false),
        (
            "bulk.xlsx.max-uncompressed-bytes",
            r#"104857600"#,
            "P",
            "platform",
            false,
        ),
        ("bulk.xlsx.max-entries", r#"10000"#, "P", "platform", false),
        ("bulk.retention.max-age-days", r#"90"#, "P T N", "admin", false),
        ("bulk.retention.dry-run", r#"true"#, "P N", "admin", false),
        // Kn-dev spec p8/06 R9, R12: operation plans.
        ("operations.plans.ttl-seconds", r#"3600"#, "P N", "admin", false),
        ("operations.plans.max-pending", r#"50"#, "P N", "admin", false),
        ("operations.plans.max-body-bytes", r#"65536"#, "P N", "admin", false),
        ("operations.plans.reservation-seconds", r#"120"#, "P N", "admin", false),
        // Spec p2/25 → Budget.
        ("quota.guest-api-calls-per-day", r#"null"#, "N", "admin", true),
        ("quota.guest-records-per-day", r#"null"#, "N", "admin", true),
        ("quota.guest-max-concurrent", r#"4"#, "N", "admin", true),
        // Kn-dev spec p2/18 → Ledger capacity.
        ("rate.ledger.max-heads", r#"33554432"#, "P", "platform", false),
        ("rate.ledger.max-receipt-slots", r#"67108864"#, "P", "platform", false),
        // Kn-dev spec p9/11 R1, R17.
        ("rate.node-share", r#"null"#, "O", "admin", false),
        ("quotas.node.max-active", r#"50"#, "P", "platform", false),
        // Kn-dev spec p4/13 C20.
        ("quotas.member.max-per-collection", r#"20"#, "P", "platform", false),
        ("tenancy.request-concurrency", r#"10"#, "P T N", "admin", true),
        // Spec p2/06 C12a.
        ("tenancy.request-concurrency-wait-ms", r#"2000"#, "P T N", "admin", true),
        ("audit.retention-days", r#"365"#, "P T N", "admin", false),
        ("audit.chain.max-block-rows", r#"10000"#, "P T N", "admin", false),
        ("audit.chain.seal-seconds", r#"60"#, "P T N", "admin", false),
        ("audit.chain.max-blocks-per-run", r#"10"#, "P", "platform", false),
        ("audit.chain.signing-key-max-age-days", r#"365"#, "P", "platform", false),
        ("audit.retention.by-class", r#"{}"#, "P T N", "admin", false),
        ("audit.verify.max-sample-rows", r#"100000"#, "P T N", "admin", false),
        ("audit.verify.max-concurrent", r#"1"#, "P", "platform", false),
        ("audit.export.max-rows", r#"5000000"#, "P", "platform", false),
        ("audit.export.max-bytes", r#"2147483648"#, "P", "platform", false),
        ("audit.export.keep-days", r#"7"#, "P T N", "admin", false),
        ("audit.touch.read-window-seconds", r#"600"#, "P T N", "admin", false),
        ("audit.touch.ancestor-actor", r#"false"#, "P T N", "admin", false),
        ("audit.record.max-skew-seconds", r#"300"#, "P T N", "admin", false),
        ("audit.custom-types.max", r#"50"#, "P T N", "admin", false),
        ("audit.queue.max-bytes", r#"268435456"#, "P", "platform", false),
        (
            "events.stream.kn-audit.duplicate-window-ms",
            r#"120000"#,
            "P",
            "platform",
            false,
        ),
        ("audit.pending.max-bytes", r#"67108864"#, "P", "platform", false),
        ("audit.pending.containment-bytes", r#"16777216"#, "P", "platform", false),
        ("audit.intake.max-pending-bytes", r#"16777216"#, "P", "platform", false),
        ("audit.storage.max-bytes", r#"10737418240"#, "P T N", "platform", true),
        ("audit.member.max-per-minute", r#"120"#, "P T N", "platform", true),
        ("audit.storage.intake-close-percent", r#"50"#, "P T N", "platform", true),
        ("audit.capacity.refresh-ms", r#"1000"#, "P", "platform", false),
        ("audit.pending.republish-seconds", r#"600"#, "P", "platform", false),
        ("audit.event.charge-bytes", r#"1024"#, "P", "platform", false),
        // Kn-dev spec p10/18 C6: the key hierarchy.
        ("protection.kek-ref", r#""default""#, "P T N", "platform", true),
        ("protection.dek.max-age-days", r#"365"#, "P T N", "admin", false),
        ("protection.dek.max-seals", r#"1073741824"#, "P T N", "platform", false),
        ("protection.dek.count-flush-seconds", r#"30"#, "P", "platform", false),
        ("protection.dek-cache.max-entries", r#"10000"#, "P", "platform", false),
        ("protection.dek-cache.ttl-seconds", r#"300"#, "P", "platform", false),
        ("protection.dek-cache.stale-seconds", r#"900"#, "P", "platform", false),
        ("protection.dek-cache.verify-state", r#"false"#, "P T N", "admin", false),
        ("protection.destroy.min-revoked-days", r#"7"#, "P", "platform", true),
        ("kms.timeout-ms", r#"2000"#, "P", "platform", false),
        ("kms.max-concurrent-calls", r#"16"#, "P", "platform", false),
        ("kms.breaker.failures", r#"5"#, "P", "platform", false),
        ("kms.breaker.open-seconds", r#"15"#, "P", "platform", false),
        // Kn-dev spec p9/06 R59: the ancestor-read audit, tenant scope only.
        ("audit.ancestor-reads", r#""on""#, "N", "admin", true),
        ("audit.ancestor-reads.max-nodes", r#"20"#, "P", "platform", false),
        ("events.consumer.handler-timeout-ms", r#"25000"#, "P", "platform", false),
        ("events.consumer.ack-wait-ms", r#"30000"#, "P", "platform", false),
        ("events.consumer.max-deliver", r#"5"#, "P", "platform", false),
        ("events.consumer.nak-delay-ms", r#"2000"#, "P", "platform", false),
        ("ui.views.max-bytes", r#"262144"#, "P N", "admin", false),
        ("ui.views.max-nodes", r#"500"#, "P N", "admin", false),
        ("ui.views.max-depth", r#"32"#, "P N", "admin", false),
        ("ui.views.max-sources", r#"12"#, "P N", "admin", false),
        ("ui.views.max-actions", r#"64"#, "P N", "admin", false),
        ("ui.views.max-source-concurrency", r#"4"#, "P N", "admin", false),
        ("ui.views.max-source-page-size", r#"200"#, "P N", "admin", false),
        ("ui.views.max-binding-segments", r#"16"#, "P N", "admin", false),
        ("ui.views.source-timeout-ms", r#"5000"#, "P N", "admin", false),
        ("ui.views.max-actions-per-event", r#"8"#, "P N", "admin", false),
        ("ui.views.catalog-max-components", r#"2000"#, "P N", "admin", false),
        ("ui.views.catalog-max-bytes", r#"4194304"#, "P N", "admin", false),
        ("ui.portability.required-renderers", r#"["web"]"#, "P", "client", false),
        (
            "metadata.validation-rules.max-per-collection",
            r#"100"#,
            "N",
            "admin",
            false,
        ),
        // Kn-dev spec p2/47 R2.
        ("metadata.seal-rules.max-per-collection", r#"10"#, "N", "admin", false),
        // Kn-dev spec p10/03 R15, R28.
        ("money.fx.default-source", r#"null"#, "N", "admin", false),
        (
            "query.aggregate.money-rounding",
            r#""HALF_EVEN""#,
            "P N",
            "admin",
            false,
        ),
        // Kn-dev spec p10/01 C7.
        ("lifecycles.max-per-collection", r#"5"#, "N", "admin", false),
        ("lifecycles.max-states", r#"50"#, "N", "admin", false),
        ("lifecycles.max-transitions", r#"200"#, "N", "admin", false),
        ("lifecycles.in-use-count-cap", r#"10000"#, "N", "admin", false),
        ("lifecycles.max-list-transitions", r#"100"#, "N", "admin", false),
        ("lifecycles.transition-retention-days", r#"0"#, "P N", "admin", false),
        (
            "lifecycles.transition-retention.dry-run",
            r#"false"#,
            "P N",
            "admin",
            false,
        ),
        // Kn-dev spec p10/04 R8, R22, R30.
        ("ledger.max-group-entries", r#"200"#, "P N", "admin", false),
        ("ledger.running-balance.max-rows", r#"50000"#, "P N", "admin", false),
        (
            "records.auto-number.max-scopes-per-field",
            r#"10000"#,
            "P N",
            "admin",
            false,
        ),
        // Kn-dev spec p10/11 R4, R39.
        ("defined-fields.max-items-per-set", r#"200"#, "P N", "admin", false),
        ("defined-fields.max-sets-per-field", r#"5000"#, "P N", "admin", false),
        ("defined-fields.max-value-bytes", r#"65536"#, "P N", "admin", false),
        ("defined-fields.revalidate.batch", r#"500"#, "P N", "admin", false),
        // Kn-dev spec p10/05 C4.
        ("formulas.lookup.max-key-fields", r#"4"#, "P N", "admin", false),
        ("formulas.lookup.max-per-expression", r#"10"#, "P N", "admin", false),
        ("formulas.lookup.max-per-request", r#"500"#, "P N", "admin", false),
        ("formulas.lookup.timeout-ms", r#"2000"#, "P N", "admin", false),
        ("formulas.related.max-depth", r#"2"#, "P N", "client", false),
        ("formulas.related.max-paths", r#"10"#, "P N", "admin", false),
        ("formulas.related.timeout-ms", r#"2000"#, "P N", "admin", false),
        ("decisions.max-inputs", r#"20"#, "P N", "admin", false),
        ("decisions.max-outputs", r#"20"#, "P N", "admin", false),
        ("decisions.max-rows", r#"500"#, "P N", "admin", false),
        ("decisions.max-tests", r#"100"#, "P N", "admin", false),
        ("decisions.max-eval-steps", r#"100000"#, "P N", "admin", false),
        // Kn-dev spec p2/48 R2.
        ("metadata.range-keys.max-per-collection", r#"4"#, "N", "admin", false),
        ("ui.menus.max-items", r#"100"#, "P T N", "admin", false),
        // Kn-dev spec p3/12 C14.
        ("ui.menus.max-counts", r#"5"#, "P T N", "client", false),
        ("ui.realtime.min-refetch-ms", r#"10000"#, "P T N", "client", false),
        ("ui.favorites.max", r#"25"#, "P N", "client", false),
        ("ui.nav.menu", r#"null"#, "N R U", "client", false),
        // Kn-dev spec p8/36 R7.
        ("ui.nav.collapsed", r#"false"#, "R U", "client", false),
        // Spec p2/23 → User settings.
        ("ui.theme.active", r#"null"#, "N O R", "client", false),
        // Kn-dev spec p9/08 R9.
        ("ui.messages.set", r#"null"#, "N O", "client", false),
        ("ui.home.route", r#"null"#, "N O R", "client", false),
        ("ui.brand.name", r#"null"#, "N O", "client", false),
        // Kn-dev spec p9/07 R30: the choices a node admin picks from, placed by the provider.
        ("ui.theme.choices", r#"[]"#, "N O", "admin", false),
        ("ui.messages.choices", r#"[]"#, "N O", "admin", false),
        ("ui.home.choices", r#"[]"#, "N O", "admin", false),
        ("ui.theme.mode", r#"null"#, "R U", "client", false),
        ("ui.density", r#"null"#, "R U", "client", false),
        // Spec p2/28 → Settings.
        ("ui.list.page-sizes", r#"[10,25,50,100]"#, "P N", "client", false),
        // Kn-dev spec p9/13 R11, R18: the provider console's near-cap ratio and the switch menu's
        // length, one value per tenant.
        ("ui.org-console.usage-warn-ratio", r#"0.8"#, "P N", "client", false),
        ("ui.org-switcher.menu-items", r#"7"#, "P N", "client", false),
        (
            "ui.list-views.max-personal-per-collection",
            r#"50"#,
            "P N",
            "admin",
            false,
        ),
        ("ui.list.mode-choices", r#"{}"#, "U", "client", false),
        // Kn-dev spec ops/ui-portability R20.
        ("ui.layout.collapsed", r#"{}"#, "U", "client", false),
        ("ui.layout.dismissed", r#"{}"#, "U", "client", false),
        // Kn-dev spec p8/14 R30: a currency value's code when it names none.
        ("formats.currency.default", r#"null"#, "P N", "client", false),
        // Kn-dev spec p8/14: the icon picker's recent names, a user's own.
        ("ui.icons.recent", r#"[]"#, "U", "client", false),
        // Kn-dev spec p8/27 R6, R22, R23: recents, the locale choices, the self-edit allow-list.
        ("ui.recent", r#"[]"#, "U", "client", false),
        ("ui.recent.max", r#"10"#, "P T N", "client", false),
        (
            "ui.locales",
            r#"["en_US","en_GB","es_ES","fr_FR","de_DE","it_IT","pt_BR","nl_NL","ja_JP","zh_CN"]"#,
            "P N",
            "client",
            false,
        ),
        (
            "users.self-edit.fields",
            r#"["firstName","lastName","locale","timezone"]"#,
            "P T N",
            "client",
            false,
        ),
        // Kn-dev spec p2/45 R39: a split view's primary pane width, per user.
        ("ui.layout.split", r#"{}"#, "U", "client", false),
        // Spec p2/42 R25: a tree's expanded nodes, selection and scroll, per user.
        ("ui.tree.state", r#"{}"#, "U", "client", false),
        ("jobs.scheduler.tick-seconds", r#"5"#, "P", "platform", false),
        ("jobs.workers", r#"4"#, "P", "platform", false),
        ("jobs.lease-seconds", r#"60"#, "P", "platform", false),
        ("jobs.queue.poll-ms", r#"1000"#, "P", "platform", false),
        // Kn-dev spec p9/06 R23, R59.
        ("jobs.fan-out.batch-size", r#"200"#, "P", "platform", false),
        ("jobs.max-concurrent-per-tenant", r#"2"#, "P T", "admin", false),
        ("jobs.max-timeout-seconds", r#"3600"#, "P T", "admin", false),
        ("jobs.run.max-output-bytes", r#"4096"#, "P", "platform", false),
        ("jobs.log-retention.max-age-days", r#"60"#, "P T N", "admin", false),
        ("jobs.log-retention.dry-run", r#"true"#, "P N", "admin", false),
        ("flows.log-retention.max-age-days", r#"60"#, "P T N", "admin", false),
        ("flows.log-retention.dry-run", r#"true"#, "P N", "admin", false),
        ("retention.batch-size", r#"1000"#, "P", "platform", false),
        ("retention.max-batches", r#"20"#, "P", "platform", false),
        // Spec p3/04 C16.
        ("history.retention.max-age-days", r#"365"#, "P T N", "admin", false),
        (
            "history.retention.max-versions-per-record",
            r#"0"#,
            "P T N",
            "admin",
            false,
        ),
        ("history.retention.dry-run", r#"true"#, "P N", "admin", false),
        ("audit.retention.dry-run", r#"true"#, "P N", "admin", false),
        ("pat.retention.max-age-days", r#"90"#, "P N", "admin", false),
        ("pat.retention.dry-run", r#"true"#, "P N", "admin", false),
        ("quota.retention.max-age-days", r#"400"#, "P T", "admin", false),
        ("quota.retention.dry-run", r#"true"#, "P", "admin", false),
        // Spec p3/02 C12.
        ("flows.definition.max-states", r#"200"#, "P T N", "admin", false),
        ("flows.definition.max-bytes", r#"262144"#, "P T N", "admin", false),
        ("flows.definition.max-depth", r#"5"#, "P T N", "admin", false),
        ("flows.definition.max-retry", r#"10"#, "P T N", "admin", false),
        // Spec p3/03 C8, C9, R6.
        ("flows.run.default-timeout-seconds", r#"3600"#, "P T", "admin", false),
        ("flows.run.max-timeout-seconds", r#"86400"#, "P T", "admin", false),
        ("flows.run.max-steps", r#"500"#, "P T", "admin", false),
        ("flows.run.max-depth", r#"10"#, "P T", "admin", false),
        ("flows.run.max-state-bytes", r#"262144"#, "P T", "admin", false),
        ("flows.map.max-items", r#"1000"#, "P T", "admin", false),
        ("flows.map.max-concurrency", r#"10"#, "P T", "admin", false),
        // Kn-dev spec p3/11 C1.
        ("approvals.max-steps", r#"20"#, "P T", "admin", false),
        ("approvals.max-approvers-per-step", r#"10"#, "P T", "admin", false),
        ("approvals.max-field-updates", r#"50"#, "P T", "admin", false),
        ("approvals.comment-max-length", r#"2000"#, "P T", "admin", false),
        ("flows.step-log.max-snapshot-bytes", r#"65536"#, "P T", "admin", false),
        // Kn-dev spec p3/06 C9.
        ("flows.record-query.page-size", r#"200"#, "P T N", "admin", false),
        // Spec p3/08 C1, C3, C8.
        ("flows.wait.max-seconds", r#"31536000"#, "P T", "admin", false),
        ("flows.signal.max-payload-bytes", r#"65536"#, "P T", "admin", false),
        ("flows.signal.max-pending-per-run", r#"100"#, "P T", "admin", false),
        // Kn-dev spec p8/19 R12.
        ("flows.launch.max-active-per-user", r#"10"#, "P T N", "admin", false),
        // Spec p3/14: the webhook receiver's bounds; a tenant may only lower them.
        ("flows.webhook.max-body-bytes", r#"131072"#, "P T N", "admin", false),
        ("flows.webhook.tolerance-seconds", r#"300"#, "P T N", "admin", false),
        (
            "flows.webhook.max-concurrent-verifications",
            r#"16"#,
            "P T N",
            "admin",
            false,
        ),
        ("flows.webhook.max-queued-runs", r#"1000"#, "P T N", "admin", false),
        // Spec p3/09 C10.
        ("flows.trigger.max-chain-depth", r#"5"#, "P T N", "admin", false),
        // Spec p3/05 C22 (`vault.max-credentials` is the count quota `quota.credentials`).
        ("vault.secret.max-bytes", r#"16384"#, "P", "platform", false),
        ("quota.credentials", r#"200"#, "P T", "admin", true),
        ("vault.test.timeout-ms", r#"10000"#, "P", "platform", false),
        // Kn-dev spec p5/06 → Settings: OIDC Discovery of a tenant's providers.
        ("federation.discovery.timeout-ms", r#"5000"#, "P", "platform", false),
        ("federation.discovery.max-bytes", r#"262144"#, "P", "platform", false),
        (
            "federation.discovery.min-interval-seconds",
            r#"10"#,
            "P",
            "platform",
            false,
        ),
        // Kn-dev spec p5/07 → Settings: the federated-users route's body cap.
        (
            "federation.provisioning.max-request-bytes",
            r#"65536"#,
            "P",
            "platform",
            false,
        ),
        ("vault.test.min-interval-seconds", r#"10"#, "P", "platform", false),
        ("vault.test.max-per-minute", r#"30"#, "P T", "platform", false),
        ("vault.tests.keep-per-credential", r#"20"#, "P", "platform", false),
        ("vault.read-audit-window-seconds", r#"3600"#, "P", "platform", false),
        ("net.egress.allowed-ports", r#"[443]"#, "P", "platform", false),
        ("net.egress.allowed-hosts", r#"[]"#, "P", "platform", false),
        (
            "net.egress.denied-cidrs",
            r#"["0.0.0.0/8","10.0.0.0/8","100.64.0.0/10","127.0.0.0/8","169.254.0.0/16","172.16.0.0/12","192.0.0.0/24","192.0.2.0/24","192.168.0.0/16","198.18.0.0/15","198.51.100.0/24","203.0.113.0/24","224.0.0.0/4","240.0.0.0/4","::/128","::1/128","100::/64","2001:db8::/32","fc00::/7","fe80::/10","ff00::/8"]"#,
            "P",
            "platform",
            false,
        ),
        // Spec p3/15 C1 (the six local tenant settings) and C16 (the connector's limits).
        ("config.git.credential", r#"null"#, "N", "admin", false),
        ("config.git.branch", r#""""#, "N", "admin", false),
        ("config.git.path", r#"".""#, "N", "admin", false),
        ("config.git.environment", r#""default""#, "N", "admin", false),
        ("config.git.branch-prefix", r#""kelta/save/""#, "N", "admin", false),
        ("config.git.allow-public-repository", r#"false"#, "N", "admin", false),
        ("config.git.call-timeout-ms", r#"15000"#, "P", "platform", false),
        ("config.git.deadline-seconds", r#"180"#, "P", "platform", false),
        ("config.git.max-response-bytes", r#"33554432"#, "P", "platform", false),
        ("config.git.max-request-bytes", r#"16777216"#, "P", "platform", false),
        ("config.git.max-tree-entries", r#"20000"#, "P", "platform", false),
        ("config.git.push.max-attempts", r#"3"#, "P", "platform", false),
        ("config.git.push.backoff-seconds", r#"30"#, "P", "platform", false),
        ("config.git.pushes.keep", r#"100"#, "P", "platform", false),
        // Spec p4/01 C19.
        ("modules.fetch.connect-timeout-ms", r#"5000"#, "P", "platform", false),
        ("modules.fetch.timeout-ms", r#"15000"#, "P", "platform", false),
        ("modules.fetch.deadline-ms", r#"60000"#, "P", "platform", false),
        ("modules.fetch.max-concurrent", r#"4"#, "P", "platform", false),
        ("modules.fetch.max-per-minute", r#"30"#, "P T N", "platform", true),
        ("modules.manifest.max-bytes", r#"262144"#, "P", "platform", false),
        ("modules.package.max-bytes", r#"4194304"#, "P", "platform", false),
        ("modules.package.max-files", r#"10000"#, "P", "platform", false),
        // Kn-dev spec p4/07 C8, C13.
        ("modules.ports.max-calls-per-minute", r#"600"#, "P", "platform", false),
        ("modules.ports.max-payload-bytes", r#"262144"#, "P", "platform", false),
        // Kn-dev spec p5/16 C4, C7.
        (
            "modules.actions.max-direct-calls-per-minute",
            r#"60"#,
            "P",
            "platform",
            false,
        ),
        (
            "modules.actions.max-direct-calls-per-minute-per-install",
            r#"600"#,
            "P",
            "platform",
            false,
        ),
        // Kn-dev spec p4/11 → Limits: the 28 wasm.* settings; p8/42 R13, R14, R18: the scripts' 7.
        ("wasm.write.fuel", r#"500000000"#, "P T", "admin", false),
        ("wasm.write.memory-mib", r#"64"#, "P T", "admin", false),
        ("wasm.write.deadline-ms", r#"2000"#, "P T", "admin", false),
        ("wasm.write.budget-ms", r#"5000"#, "P T", "admin", false),
        ("wasm.write.max-calls", r#"1000"#, "P T", "admin", false),
        ("wasm.write.max-host-calls", r#"10000"#, "P T", "admin", false),
        ("wasm.write.max-input-bytes", r#"262144"#, "P T", "admin", false),
        ("wasm.write.max-output-bytes", r#"262144"#, "P T", "admin", false),
        ("wasm.write.max-reads", r#"10"#, "P T", "admin", false),
        ("wasm.write.max-read-records", r#"50"#, "P T", "admin", false),
        (
            "wasm.write.max-capabilities-per-collection",
            r#"10"#,
            "P T",
            "admin",
            false,
        ),
        ("wasm.max-concurrent-per-tenant", r#"8"#, "P T", "admin", false),
        (
            "wasm.fuel-per-second-per-tenant",
            r#"5000000000"#,
            "P T",
            "admin",
            false,
        ),
        ("wasm.max-memory-mib-per-tenant", r#"512"#, "P T", "admin", false),
        ("wasm.slot-wait-ms", r#"100"#, "P", "platform", false),
        ("wasm.compile-wait-ms", r#"3000"#, "P", "platform", false),
        ("wasm.cache.max-compiled-bytes", r#"536870912"#, "P", "platform", false),
        (
            "wasm.cache.max-compiled-bytes-per-tenant",
            r#"134217728"#,
            "P T",
            "platform",
            false,
        ),
        ("wasm.compile.max-code-bytes", r#"4194304"#, "P T", "platform", false),
        ("wasm.compile.max-functions", r#"20000"#, "P T", "platform", false),
        ("wasm.compile.max-function-bytes", r#"524288"#, "P T", "platform", false),
        ("wasm.compile.max-locals", r#"10000"#, "P T", "platform", false),
        ("wasm.compile.fuel", r#"2000000000"#, "P T", "platform", false),
        (
            "wasm.compile.max-bytecode-bytes",
            r#"8388608"#,
            "P T",
            "platform",
            false,
        ),
        (
            "wasm.compile.max-per-hour-per-tenant",
            r#"100"#,
            "P T",
            "platform",
            false,
        ),
        ("wasm.log.max-lines", r#"20"#, "P", "platform", false),
        ("wasm.log.max-bytes", r#"8192"#, "P", "platform", false),
        (
            "wasm.log.max-lines-per-minute-per-tenant",
            r#"600"#,
            "P T",
            "platform",
            false,
        ),
        ("wasm.script.enabled", "true", "P T N", "admin", false),
        ("wasm.script.fuel", r#"1000000000"#, "P T", "admin", false),
        ("wasm.script.memory-mib", r#"64"#, "P T", "admin", false),
        ("wasm.script.deadline-ms", r#"5000"#, "P T", "admin", false),
        ("wasm.script.max-source-bytes", r#"32768"#, "P T", "admin", false),
        ("wasm.script.max-concurrent-per-tenant", r#"4"#, "P T", "admin", false),
        (
            "wasm.script.fuel-per-second-per-tenant",
            r#"4000000000"#,
            "P T",
            "admin",
            false,
        ),
        // Kn-dev spec p6/12 C21, C39: the five wasm.render.* settings.
        ("wasm.render.fuel", r#"80000000000"#, "P T", "admin", false),
        ("wasm.render.memory-mib", r#"384"#, "P T", "admin", false),
        ("wasm.render.deadline-ms", r#"10000"#, "P T", "admin", false),
        ("wasm.render.max-input-bytes", r#"16777216"#, "P T", "admin", false),
        ("wasm.render.max-output-bytes", r#"33554432"#, "P T", "admin", false),
        // Kn-dev spec p6/12 C23, C27, C28, C35, C38: the documents.* settings.
        ("documents.max-table-rows", r#"1000"#, "P T N", "admin", false),
        ("documents.max-pages", r#"100"#, "P T N", "admin", false),
        ("documents.max-pdf-bytes", r#"10485760"#, "P T N", "admin", false),
        ("documents.max-data-bytes", r#"4194304"#, "P T", "admin", false),
        ("documents.max-tenant-bytes", r#"5368709120"#, "P T N", "admin", true),
        ("documents.max-records-used", r#"5000"#, "P T", "admin", false),
        (
            "documents.generate.max-per-user-per-hour",
            r#"120"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "documents.generate.max-per-tenant-per-hour",
            r#"2000"#,
            "P T N",
            "admin",
            false,
        ),
        (
            "documents.generate.max-flow-per-tenant-per-hour",
            r#"2000"#,
            "P T N",
            "admin",
            false,
        ),
        ("documents.generate.deadline-ms", r#"25000"#, "P", "platform", false),
        ("documents.max-request-bytes", r#"4194304"#, "P", "platform", false),
        ("documents.viewer.max-pages", r#"20"#, "P T N", "admin", false),
        ("documents.viewer.dpi", r#"96"#, "P", "platform", false),
        ("documents.preview.max-pages", r#"3"#, "P", "platform", false),
        (
            "documents.render.max-concurrent-per-tenant",
            r#"1"#,
            "P T",
            "admin",
            false,
        ),
        (
            "documents.preview.max-concurrent-per-tenant",
            r#"1"#,
            "P T",
            "admin",
            false,
        ),
        ("documents.render.slot-wait-ms", r#"1000"#, "P", "platform", false),
        ("documents.assets.max-bytes", r#"1048576"#, "P T", "admin", false),
        ("documents.templates.max-blocks", r#"2000"#, "P T", "admin", false),
        ("documents.templates.max-assets", r#"20"#, "P T", "admin", false),
        (
            "documents.templates.max-asset-bytes",
            r#"8388608"#,
            "P T",
            "admin",
            false,
        ),
        ("documents.audit.view-window-seconds", r#"3600"#, "P", "platform", false),
        ("documents.retention.max-age-days", r#"0"#, "P T N", "admin", false),
        ("documents.retention.dry-run", r#"true"#, "P N", "admin", false),
        // Kn-dev spec p6/17 §3: the form documents' settings.
        (
            "documents.forms.max-source-bytes",
            r#"1048576"#,
            "P T N",
            "admin",
            false,
        ),
        ("documents.forms.max-pages", r#"50"#, "P T N", "admin", false),
        ("documents.forms.max-fields", r#"300"#, "P T N", "admin", false),
        ("documents.forms.review-ttl-seconds", r#"900"#, "P T N", "admin", false),
        (
            "documents.forms.max-signature-bytes",
            r#"262144"#,
            "P T N",
            "admin",
            false,
        ),
        ("documents.forms.draft-max-age-days", r#"0"#, "P T N", "admin", false),
        (
            "modules.wasm.max-component-bytes",
            r#"4194304"#,
            "P T N",
            "platform",
            true,
        ),
        ("modules.version.max-bytes", r#"67108864"#, "P", "platform", false),
        ("modules.registry.max-versions", r#"1000"#, "P", "platform", false),
        (
            "modules.tenant.max-stored-bytes",
            r#"268435456"#,
            "P T N",
            "platform",
            true,
        ),
    ];

    /// (key, lands, scopes as Appendix A writes them, default as Appendix A writes it): every
    /// core `setting` row of Appendix A.
    const APPENDIX_A: &[(&str, &str, &str, &str)] = &[
        ("ui.http.timeout-ms", "P1·11", "P T", "30000"),
        ("telemetry.traces.sample-ratio", "P1·04", "P", "1.0"),
        ("db.pool.acquire-timeout-ms", "P1·04", "P", "20000"),
        (
            "platform.ui-base-url",
            "P1·09a",
            "P",
            "blank = derived from `platform.public-base-url` (P2·13)",
        ),
        ("security.outbound.allowed-private-cidrs", "P3", "P", "`[]`"),
        ("service.log-filter", "P1·04", "P", "`info`"),
        ("service.startup.backoff-initial-ms", "P1·04", "P", "1000 (today 2000)"),
        ("service.startup.backoff-max-ms", "P1·04", "P", "30000"),
        ("cache.backstop-ttl-seconds", "P1·04", "P", "600 (today 60000 ms)"),
        ("query.page-size.default", "P1·04 (read by slice 08)", "P T N R U", "20"),
        ("query.page-size.max-internal", "P1·04 (read by slice 08)", "P", "1000"),
        ("events.max-payload-bytes", "P1·05", "P", "see Becomes"),
        ("api.docs.server-url", "P2", "P", "blank = the request's origin"),
        ("query.atomic.max-operations", "P2", "P T", "100"),
        ("credentials.cache.max-entries", "P3", "P", "1000"),
        ("credentials.cache.ttl-seconds", "P3", "P", "300"),
        (
            "credentials.oauth.redirect-uri",
            "P3",
            "P",
            "blank = derived from `platform.public-base-url`",
        ),
        ("platform.public-base-url", "P2·13", "P", "blank = no public link"),
        ("flows.executor.max-concurrent", "P3", "P", "10"),
        ("flows.log-retention.dry-run", "P3", "P N", "true"),
        ("flows.log-retention.max-age-days", "P3", "P T N", "60"),
        ("flows.stale-running-hours", "P3", "P", "24"),
        ("flows.step-log.max-snapshot-bytes", "P3", "P T", "65536"),
        ("scripts.timeout-ms", "P3", "P T", "30000"),
        ("modules.allowed-hosts", "P4", "P", "`[]`"),
        (
            "modules.events.retry-backoff-seconds",
            "P4",
            "P",
            "`[5, 30, 120, 600, 3600]`",
        ),
        // Spec p3/04 C16 replaced the per-log `batch-size` and `max-batches` of `flows.log-retention`
        // and `history.retention` with the shared `retention.batch-size` and `retention.max-batches`.
        ("history.retention.dry-run", "P2", "P N", "true"),
        ("history.retention.max-age-days", "P2", "P T N", "365"),
        ("history.retention.max-versions-per-record", "P2", "P T N", "0 (no cap)"),
        // Spec p3/01 §7 replaced `jobs.scheduler.enabled` and `jobs.scheduler.poll-interval-ms`.
        ("jobs.scheduler.tick-seconds", "P3", "P", "5"),
        ("tenancy.request-concurrency", "P2", "P T N", "10"),
        ("service.shutdown.deadline-ms", "P1·04", "P", "30000"),
        ("events.outbox.relay.tasks", "P1·04 (read by slice 05)", "P", "4"),
        (
            "events.broadcast.idle-heartbeat-ms",
            "P1·04 (read by slice 05)",
            "P",
            "5000",
        ),
        ("events.subscribe.retry-ms", "P1·04 (read by slice 05)", "P", "5000"),
        (
            "events.stale-filter.max-records",
            "P1·04 (read by slice 05)",
            "P",
            "100000",
        ),
    ];

    fn scopes(letters: &str) -> Vec<Scope> {
        let mut scopes: Vec<Scope> = letters
            .split_whitespace()
            .take_while(|l| l.len() == 1)
            .map(|l| match l {
                "P" => Scope::Platform,
                "T" => Scope::Tier,
                "N" => Scope::Tenant,
                "O" => Scope::OrgNode,
                "R" => Scope::Profile,
                "U" => Scope::User,
                other => panic!("scope letter {other}"),
            })
            .collect();
        scopes.sort();
        scopes
    }

    fn find<'a>(defs: &'a [Definition], key: &str) -> Option<&'a Definition> {
        defs.iter().find(|d| d.key == key)
    }

    fn sorted(d: &Definition) -> Vec<Scope> {
        let mut s = d.allowed_scopes.clone();
        s.sort();
        s
    }

    /// Kn-dev spec p9/08 R9: the four branding keys take the `org-node` scope, and, with p9/07
    /// R30's three choice lists, no other key of core's does.
    #[test]
    fn branding_keys_take_the_org_node_scope() {
        let mut keys: Vec<String> = crate::definitions::embedded()
            .into_iter()
            .filter(|d| d.allows(Scope::OrgNode))
            .map(|d| d.key)
            .collect();
        keys.sort();
        // Kn-dev spec p9/11 R17: core's rate share is a node value too.
        assert_eq!(
            keys,
            [
                "calendar.default",
                "rate.node-share",
                "ui.brand.name",
                "ui.home.choices",
                "ui.home.route",
                "ui.messages.choices",
                "ui.messages.set",
                "ui.theme.active",
                "ui.theme.choices"
            ]
        );
    }

    /// R10: every seeded definition has the spec's default, scopes, exposure and protection,
    /// and nothing else is seeded.
    #[test]
    fn defaults_match_appendix_a() {
        let defs = embedded();
        for (key, default, letters, exposure, protected) in SEEDED {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            let want: Value = serde_json::from_str(default).unwrap();
            assert_eq!(d.default, want, "{key} default");
            assert_eq!(sorted(d), scopes(letters), "{key} scopes");
            let exposure: Exposure = serde_json::from_value(Value::String((*exposure).into())).unwrap();
            assert_eq!(d.exposure, exposure, "{key} exposure");
            assert_eq!(d.protected, *protected, "{key} protected");
            assert_eq!(d.owner, "core", "{key} owner");
        }
        assert_eq!(defs.len(), SEEDED.len(), "a definition outside the spec's table");
        // The build-time backtrack limit is the seeded default.
        let limit = find(&defs, "metadata.validation.regex-backtrack-limit").unwrap();
        assert_eq!(limit.default.as_u64(), Some(DEFAULT_REGEX_BACKTRACK_LIMIT as u64));
    }

    /// Spec p3/05 C11: the relay's settings (kn-notify's vendored definitions) and core's outbound
    /// guard settings are guard settings, so a personal access token cannot repoint the relay or
    /// open egress.
    /// Kn-dev spec p6/10 C2, C14: the API call limits and the two count quotas are seeded with
    /// their ranges; `apis.call.private-hosts` is a guard (it opens private addresses).
    /// Kn-dev spec p6/09 C11, C13, C15: the bulk record job limits are seeded with their ranges;
    /// a tenant or tier value of a scoped limit may only lower the inherited one, and the batch
    /// timeout is at least twice the batch's longest run.
    #[test]
    fn bulk_settings_definitions() {
        let defs = embedded();
        for (key, low, high, scoped) in [
            ("bulk.max-rows", 1, 100_000, true),
            ("bulk.max-columns", 1, 1000, true),
            ("bulk.max-file-bytes", 1, 52_428_800, true),
            ("bulk.max-active-jobs", 1, 20, true),
            ("bulk.max-active-jobs-per-user", 1, 20, true),
            ("bulk.rows-per-second", 1, 1000, true),
            ("bulk.batch-size", 1, 1000, true),
            ("bulk.batch-max-seconds", 1, 60, false),
            ("bulk.batch-retry.max-attempts", 1, 20, false),
            ("bulk.batch-retry.backoff-seconds", 1, 300, false),
            ("bulk.cancel-lock-timeout-ms", 100, 60_000, false),
            ("bulk.max-concurrent-creates", 1, 64, false),
            ("bulk.xlsx.max-uncompressed-bytes", 1_048_576, 524_288_000, false),
            ("bulk.xlsx.max-entries", 10, 100_000, false),
            ("bulk.retention.max-age-days", 1, 3650, false),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            // The range is the schema's; `at-most-inherited` also bounds a value by the inherited
            // one, which `violations` reads from the platform default.
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert_eq!(
                d.schema.get("x-kn-check") == Some(&json!("at-most-inherited")),
                scoped,
                "{key}"
            );
            if !scoped && !key.starts_with("bulk.retention") {
                assert_eq!(sorted(d), [Scope::Platform], "{key}");
            }
        }
        let timeout = find(&defs, "bulk.batch-timeout-seconds").unwrap();
        assert_eq!(
            timeout.schema["x-kn-check"],
            json!({"name": "at-least-twice", "sibling": "batch-max-seconds"})
        );
        // The shell's file field reads the effective limit before it reads a file (C18).
        assert_eq!(find(&defs, "bulk.max-file-bytes").unwrap().exposure, Exposure::Client);
        assert_eq!(find(&defs, "bulk.retention.dry-run").unwrap().default, json!(true));
    }

    /// Kn-dev spec p10/05 R32: the lookup and decision settings have seeded defaults and bounds.
    #[test]
    fn decision_and_lookup_settings_have_seeded_defaults() {
        let defs = embedded();
        for (key, low, high, default) in [
            ("formulas.lookup.max-key-fields", 1, 8, 4),
            ("formulas.lookup.max-per-expression", 1, 50, 10),
            ("formulas.lookup.max-per-request", 1, 10000, 500),
            ("formulas.lookup.timeout-ms", 50, 30000, 2000),
            ("formulas.related.max-depth", 1, 3, 2),
            ("formulas.related.max-paths", 1, 50, 10),
            ("formulas.related.timeout-ms", 50, 30000, 2000),
            ("decisions.max-inputs", 1, 100, 20),
            ("decisions.max-outputs", 1, 100, 20),
            ("decisions.max-rows", 1, 5000, 500),
            ("decisions.max-tests", 1, 1000, 100),
            ("decisions.max-eval-steps", 1000, 10000000, 100000),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(d.default, json!(default), "{key} default");
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert!(violations(d, json!(default)).is_empty(), "{key} default is valid");
            assert!(d.allows(Scope::Platform) && d.allows(Scope::Tenant), "{key} scopes");
        }
    }

    /// Kn-dev spec p10/12 R22-R25: the LLM step is off by default for a tenant, its limits are
    /// bounded and at-most-inherited, and its token quota counts per month.
    #[test]
    fn llm_settings_and_quotas() {
        let defs = embedded();
        let enabled = find(&defs, "llm.enabled").expect("llm.enabled is seeded");
        assert_eq!(enabled.default, json!(false));
        let platform = find(&defs, "llm.platform-enabled").expect("llm.platform-enabled is seeded");
        assert_eq!(platform.default, json!(true));
        assert_eq!(find(&defs, "llm.max-calls-per-run").unwrap().default, json!(50));
        assert_eq!(find(&defs, "llm.max-calls-per-minute").unwrap().default, json!(60));
        let mode = find(&defs, "llm.replay.mode").expect("llm.replay.mode is seeded");
        assert_eq!(mode.default, json!("off"));
        assert!(!violations(mode, json!("sometimes")).is_empty());
        for key in ["quota.llm-tokens-per-month", "quota.llm-models", "quota.llm-prompts"] {
            assert!(find(&defs, key).is_some(), "{key} is not seeded");
        }
    }

    /// Kn-dev spec p8/26 R23, R28: the export and selection limits, bounded, lowered only, and
    /// the selection's readable by members (exposure `client`).
    #[test]
    fn export_and_list_settings() {
        let defs = embedded();
        for (key, high, default) in [
            ("list.selection.max", 100_000, 10_000),
            ("data-export.max-rows", 1_000_000, 50_000),
            ("data-export.deadline-seconds", 600, 60),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(1), Some(high)),
                "{key}"
            );
            assert_eq!(d.default, json!(default), "{key} default");
            assert_eq!(d.schema["x-kn-check"], json!("at-most-inherited"), "{key}");
            assert!(!violations(d, json!(0)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert!(violations(d, json!(default)).is_empty(), "{key} default is valid");
        }
        assert_eq!(find(&defs, "list.selection.max").unwrap().exposure, Exposure::Client);
    }

    /// Kn-dev spec p10/20 R2, R28: the calendar knobs have their ranges and defaults, only
    /// `calendar.default` takes the `org-node` scope, and the five count quotas name their
    /// collection (and the calendar each row of a calendar's own is counted per).
    #[test]
    fn calendar_settings_and_quotas() {
        let defs = embedded();
        for (key, low, high, default) in [
            ("calendar.max-depth", 1, 10, 5),
            ("calendar.max-range-days", 31, 36_600, 3660),
            ("calendar.max-shift-days", 7, 366, 31),
            ("calendar.max-list", 1, 10_000, 366),
            ("calendar.max-batch", 1, 1000, 200),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert_eq!(d.default, json!(default), "{key} default");
            assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert!(violations(d, json!(default)).is_empty(), "{key} default is valid");
        }
        assert_eq!(sorted(find(&defs, "calendar.max-depth").unwrap()), [Scope::Platform]);
        let range = find(&defs, "calendar.max-range-days").unwrap();
        assert_eq!(range.schema["x-kn-check"], json!("at-most-inherited"));
        let default = find(&defs, "calendar.default").unwrap();
        assert_eq!(default.default, Value::Null);
        assert!(default.allows(Scope::OrgNode) && default.allows(Scope::Tenant) && default.allows(Scope::Tier));
        assert!(violations(default, json!("payroll-nl")).is_empty());
        assert!(!violations(default, json!("Not A Key")).is_empty());
        assert!(violations(default, Value::Null).is_empty());
        for (key, collection, per, default) in [
            ("quota.calendars", "calendars", None, 200),
            (
                "quota.calendar-rules-per-calendar",
                "calendar-rules",
                Some("calendar"),
                500,
            ),
            (
                "quota.calendar-days-per-calendar",
                "calendar-days",
                Some("calendar"),
                5000,
            ),
            ("quota.schedules-per-calendar", "period-schedules", Some("calendar"), 50),
            ("quota.cutoff-rules-per-calendar", "cutoff-rules", Some("calendar"), 100),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(d.default, json!(default), "{key} default");
            assert!(d.protected, "{key} is protected");
            // The `quota` member is the raw record's: `Definition` does not carry it.
            let raw: Value = serde_json::from_str(include_str!(
                "../../../metadata/system/platform/setting-definitions.json"
            ))
            .expect("definitions parse");
            let record = raw["records"]
                .as_array()
                .and_then(|all| all.iter().find(|r| r["key"] == key))
                .unwrap_or_else(|| panic!("{key} is a record"));
            assert_eq!(record["quota"]["counter"], "count", "{key}");
            assert_eq!(record["quota"]["collection"], collection, "{key}");
            assert_eq!(record["quota"].get("per").and_then(Value::as_str), per, "{key}");
        }
    }

    /// Kn-dev spec p9/01 R23, C3, C8, §5 Q1: the org tree's two quotas and its lock wait. The
    /// node count permits a measured tenant override up to 30,000 (and is never unlimited);
    /// the depth is 1-12 and has no counter; the lock wait is a platform value.
    #[test]
    fn org_tree_settings_definitions() {
        let defs = embedded();
        let nodes = find(&defs, "quota.max-org-nodes").unwrap();
        assert_eq!(nodes.schema, json!({"type": "integer", "minimum": 0, "maximum": 30000}));
        assert_eq!((nodes.default.clone(), nodes.category.as_str()), (json!(1000), "quota"));
        assert!(nodes.protected);
        assert!(violations(nodes, json!(30_000)).is_empty());
        assert!(!violations(nodes, json!(30_001)).is_empty());
        assert!(!violations(nodes, Value::Null).is_empty(), "never unlimited");
        let depth = find(&defs, "quota.max-tree-depth").unwrap();
        assert_eq!(depth.schema, json!({"type": "integer", "minimum": 1, "maximum": 12}));
        assert_eq!((depth.default.clone(), depth.category.as_str()), (json!(8), "quota"));
        assert!(!violations(depth, json!(0)).is_empty());
        assert!(!violations(depth, json!(13)).is_empty());
        assert!(!violations(depth, Value::Null).is_empty());
        for d in [nodes, depth] {
            let mut scopes = vec![Scope::Platform, Scope::Tier, Scope::Tenant];
            scopes.sort();
            assert_eq!(sorted(d), scopes, "{}", d.key);
            assert_eq!(d.exposure, Exposure::Admin, "{}", d.key);
        }
        let lock = find(&defs, "org-tree.lock-timeout-ms").unwrap();
        assert_eq!(
            lock.schema,
            json!({"type": "integer", "minimum": 100, "maximum": 30000})
        );
        assert_eq!(lock.default, json!(2000));
        assert_eq!(sorted(lock), [Scope::Platform]);
    }

    /// Kn-dev spec ops/ui-ledger C3: Ledger's frame is the one look, so `ui.theme.appearance`
    /// is no longer defined (kn-core's `remove-theme-appearance` step deletes stored values).
    #[test]
    fn theme_appearance_is_retired() {
        assert!(find(&embedded(), "ui.theme.appearance").is_none());
    }

    /// Kn-dev spec p9/13 R11, R18: the console's warning ratio (0.5–0.99, default 0.8) and the
    /// switch menu's length (1–20, default 7) are client settings of the platform and the tenant:
    /// no `org-node` scope, so never a node admin's, and one value per tenant.
    #[test]
    fn console_settings_definitions() {
        let defs = embedded();
        for (key, low, high, default, below, above) in [
            (
                "ui.org-console.usage-warn-ratio",
                json!(0.5),
                json!(0.99),
                json!(0.8),
                json!(0.49),
                json!(1.0),
            ),
            (
                "ui.org-switcher.menu-items",
                json!(1),
                json!(20),
                json!(7),
                json!(0),
                json!(21),
            ),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!((&d.schema["minimum"], &d.schema["maximum"]), (&low, &high), "{key}");
            assert_eq!(d.default, default, "{key}");
            assert!(violations(d, default.clone()).is_empty(), "{key} default");
            assert!(!violations(d, below).is_empty(), "{key} below");
            assert!(!violations(d, above).is_empty(), "{key} above");
            assert_eq!(sorted(d), scopes("P N"), "{key} scopes");
            assert_eq!(d.exposure, Exposure::Client, "{key}");
        }
        assert!(
            !violations(find(&defs, "ui.org-switcher.menu-items").unwrap(), json!(2.5)).is_empty(),
            "an integer"
        );
    }

    /// Kn-dev spec p8/09 R20: the metric limits are seeded with their ranges and defaults, at
    /// platform, tier and tenant scope, exposure platform.
    #[test]
    fn metrics_settings_have_bounds() {
        let defs = embedded();
        for (key, low, high, default) in [
            ("query.metrics.max-dimensions", 1, 20, 10),
            ("query.metrics.max-driver-dimensions", 1, 10, 5),
            ("query.metrics.drivers-top", 1, 20, 5),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert_eq!(d.default, json!(default), "{key}");
            assert!(violations(d, json!(default)).is_empty(), "{key} default");
            assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert_eq!(sorted(d), scopes("P T N"), "{key} scopes");
            assert_eq!(d.exposure, Exposure::Platform, "{key}");
        }
    }

    /// Kn-dev spec p11/03 R15 to R17: what an admin decides about the model starts off, needs their
    /// permission and a session, and a tenant only tightens a limit.
    #[test]
    fn report_ai_settings() {
        let defs = embedded();
        for (key, default) in [
            ("reports.ai.drafts", json!(false)),
            ("reports.ai.summaries", json!(false)),
            ("reports.ai.model", Value::Null),
            ("reports.ai.leave-out-personal", json!(true)),
            ("reports.ai.instructions", json!("")),
            ("reports.ai.min-group-records", json!(5)),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(d.default, default, "{key}");
            assert!(d.guard, "{key} needs a session");
            assert_eq!(d.write_permission, "MANAGE_LLM_MODELS", "{key}");
        }
        for (key, low, high, default, check) in [
            ("reports.ai.min-group-records", 2, 1000, 5, "at-least-inherited"),
            (
                "reports.ai.max-requests-per-user-per-hour",
                1,
                1000,
                30,
                "at-most-inherited",
            ),
            ("reports.ai.max-attempts", 1, 5, 3, "at-most-inherited"),
            ("reports.ai.max-seconds", 10, 600, 120, "at-most-inherited"),
            (
                "reports.ai.max-catalog-bytes",
                4096,
                524_288,
                65_536,
                "at-most-inherited",
            ),
            ("reports.ai.max-facts", 1, 500, 120, "at-most-inherited"),
            ("reports.ai.retention-hours", 1, 168, 24, "at-most-inherited"),
            ("reports.files.max-pages", 1, 500, 100, "at-most-inherited"),
            ("reports.files.max-records", 1, 100_000, 50_000, "at-most-inherited"),
            ("reports.files.retention-hours", 1, 168, 24, "at-most-inherited"),
            ("reports.files.max-per-user-per-hour", 0, 1000, 30, "at-most-inherited"),
            (
                "reports.files.max-bytes",
                1024,
                33_554_432,
                10_485_760,
                "at-most-inherited",
            ),
            (
                "reports.files.max-tenant-bytes",
                1_048_576,
                107_374_182_400,
                1_073_741_824,
                "at-most-inherited",
            ),
            ("reports.files.summary-seconds", 0, 120, 30, "at-most-inherited"),
            (
                "reports.schedules.min-interval-minutes",
                1,
                1440,
                15,
                "at-least-inherited",
            ),
            ("reports.schedules.max-per-user", 0, 1000, 20, "at-most-inherited"),
            ("reports.schedules.max-recipients", 1, 2000, 200, "at-most-inherited"),
            (
                "reports.schedules.max-runs-per-day",
                0,
                10_000,
                200,
                "at-most-inherited",
            ),
            ("reports.schedules.max-tests-per-hour", 0, 100, 10, "at-most-inherited"),
            ("reports.reuse.max-seconds", 0, 86_400, 900, "at-most-inherited"),
            ("reports.flow.max-groups", 1, 2000, 200, "at-most-inherited"),
            ("reports.flow.max-sends-per-day", 0, 10_000, 500, "at-most-inherited"),
            ("ui.home.max-reports", 0, 20, 6, "at-most-inherited"),
            ("reports.deliveries.max-at-once", 1, 10, 1, "at-most-inherited"),
            (
                "reports.deliveries.max-delay-minutes",
                5,
                1440,
                120,
                "at-most-inherited",
            ),
            (
                "reports.deliveries.max-tenant-bytes",
                1_048_576,
                107_374_182_400,
                1_073_741_824,
                "at-most-inherited",
            ),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert_eq!(d.default, json!(default), "{key}");
            assert_eq!(d.schema["x-kn-check"], json!(check), "{key}");
            assert_eq!(sorted(d), scopes("P T N"), "{key} scopes");
        }
    }

    /// Kn-dev specs p11/01 R40, R42 and p11/02 R32: the report limits are seeded with their ranges; a tenant value
    /// only lowers the inherited one, and a run's time stays below the request's.
    #[test]
    fn report_settings() {
        let defs = embedded();
        for (key, low, high, default) in [
            ("reports.max-groups", 1, 50_000, 5000),
            ("reports.max-records", 1, 10_000, 2000),
            ("reports.max-live-seconds", 1, 25, 20),
            ("reports.max-path-depth", 1, 3, 2),
            ("reports.max-definition-bytes", 1024, 1_048_576, 262_144),
            ("reports.concurrency.per-user", 1, 20, 2),
            ("reports.concurrency.per-tenant", 1, 100, 4),
            ("reports.concurrency.wait-ms", 0, 10_000, 2000),
            // Kn-dev spec p11/02 R32.
            ("reports.max-background-seconds", 1, 1800, 300),
            ("reports.background.max-per-user", 1, 20, 2),
            ("reports.results.retention-hours", 1, 168, 24),
            ("reports.runs.retention-days", 1, 730, 90),
            ("reports.max-per-user", 1, 5000, 200),
            ("reports.max-shares", 1, 500, 50),
            ("reports.versions.max-per-report", 1, 500, 50),
            ("reports.grantees.max-per-minute", 5, 600, 60),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            assert_eq!(d.default, json!(default), "{key}");
            assert_eq!(d.schema["x-kn-check"], json!("at-most-inherited"), "{key}");
            assert!(violations(d, json!(default)).is_empty(), "{key} default");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert_eq!(sorted(d), scopes("P T N"), "{key} scopes");
        }
        assert_eq!(find(&defs, "quota.reports").unwrap().default, json!(500));
        let live = find(&defs, "reports.max-live-seconds").unwrap();
        let request = find(&defs, "api.request-timeout-seconds").unwrap();
        let view = kn_settings::View::new(
            std::sync::Arc::new(kn_settings::Registry::from_layers(kn_settings::Layers {
                definitions: embedded(),
                tiers: Vec::new(),
                values: Vec::new(),
                tenant: None,
            })),
            None,
        );
        let ok =
            |d: &Definition, value: u64| crate::service::value_ok(d, &json!(value), Scope::Platform, &view).is_ok();
        assert!(ok(live, 24), "below the request's 25 s");
        assert!(!ok(live, 25), "not the request's own time");
        assert!(!ok(request, 20), "nor by lowering the request's");
        assert!(ok(request, 21));
    }

    /// Kn-dev spec p6/12 C23, C27, C35, C38: the documents limits are seeded with their ranges; a
    /// tenant value of a member-facing limit may only lower the inherited one, the platform-only
    /// knobs have platform scope only, and the tenant byte budget is protected (a tenant-scope
    /// write is the platform admin's) and not `at-most-inherited`.
    #[test]
    fn documents_settings_definitions() {
        let defs = embedded();
        for (key, low, high, default, scopes, lowers) in [
            ("documents.max-table-rows", 1_i64, 5000_i64, 1000_i64, "P T N", true),
            ("documents.max-pages", 1, 1000, 100, "P T N", true),
            (
                "documents.max-pdf-bytes",
                1_048_576,
                52_428_800,
                10_485_760,
                "P T N",
                true,
            ),
            ("documents.max-data-bytes", 65_536, 16_777_216, 4_194_304, "P T", false),
            (
                "documents.max-tenant-bytes",
                1,
                1_099_511_627_776,
                5_368_709_120,
                "P T N",
                false,
            ),
            ("documents.max-records-used", 1, 20_000, 5000, "P T", false),
            (
                "documents.generate.max-per-user-per-hour",
                1,
                10_000,
                120,
                "P T N",
                true,
            ),
            (
                "documents.generate.max-per-tenant-per-hour",
                1,
                100_000,
                2000,
                "P T N",
                true,
            ),
            (
                "documents.generate.max-flow-per-tenant-per-hour",
                1,
                100_000,
                2000,
                "P T N",
                true,
            ),
            ("documents.generate.deadline-ms", 5000, 28_000, 25_000, "P", false),
            ("documents.max-request-bytes", 65_536, 8_388_608, 4_194_304, "P", false),
            ("documents.viewer.max-pages", 0, 100, 20, "P T N", true),
            ("documents.viewer.dpi", 72, 200, 96, "P", false),
            ("documents.preview.max-pages", 1, 10, 3, "P", false),
            ("documents.render.max-concurrent-per-tenant", 1, 16, 1, "P T", false),
            ("documents.preview.max-concurrent-per-tenant", 1, 16, 1, "P T", false),
            ("documents.render.slot-wait-ms", 0, 5000, 1000, "P", false),
            ("documents.assets.max-bytes", 1024, 2_097_152, 1_048_576, "P T", false),
            ("documents.templates.max-blocks", 10, 10_000, 2000, "P T", false),
            ("documents.templates.max-assets", 1, 100, 20, "P T", false),
            (
                "documents.templates.max-asset-bytes",
                1_048_576,
                33_554_432,
                8_388_608,
                "P T",
                false,
            ),
            ("documents.audit.view-window-seconds", 60, 86_400, 3600, "P", false),
            // Kn-dev spec p6/17 §3.
            (
                "documents.forms.max-source-bytes",
                65_536,
                2_097_152,
                1_048_576,
                "P T N",
                true,
            ),
            ("documents.forms.max-pages", 1, 100, 50, "P T N", true),
            ("documents.forms.max-fields", 1, 1000, 300, "P T N", true),
            ("documents.forms.review-ttl-seconds", 60, 3600, 900, "P T N", true),
            (
                "documents.forms.max-signature-bytes",
                16_384,
                1_048_576,
                262_144,
                "P T N",
                true,
            ),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(d.default, json!(default), "{key} default");
            assert_eq!(sorted(d), self::scopes(scopes), "{key} scopes");
            assert!(violations(d, json!(low)).is_empty(), "{key} {low}");
            // `at-most-inherited` bounds a value by the inherited one too (the platform default).
            assert_eq!(d.schema["maximum"], json!(high), "{key} maximum");
            if !lowers {
                assert!(violations(d, json!(high)).is_empty(), "{key} {high}");
            }
            if low > 0 {
                assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            }
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert_eq!(
                d.schema.get("x-kn-check") == Some(&json!("at-most-inherited")),
                lowers,
                "{key}"
            );
            assert_eq!(d.protected, key == "documents.max-tenant-bytes", "{key} protected");
            assert!(!d.guard, "{key}");
        }
    }

    /// Kn-dev spec p6/12 C28: neither a personal access token nor a delegated token can shorten or
    /// arm the documents retention sweep; its age is 0 (keep) by default.
    #[test]
    fn documents_retention_settings_are_guard_settings() {
        let defs = embedded();
        let age = find(&defs, "documents.retention.max-age-days").unwrap();
        assert!(age.guard);
        // 0 keeps every document (Build note C1: a unit-named key takes no null).
        assert_eq!(age.default, json!(0));
        assert!(violations(age, json!(36_500)).is_empty());
        assert!(!violations(age, json!(36_501)).is_empty());
        assert!(!violations(age, json!(-1)).is_empty());
        // Kn-dev spec p6/17 R34: nor the age of an unsigned form.
        let draft = find(&defs, "documents.forms.draft-max-age-days").unwrap();
        assert!(draft.guard);
        assert_eq!(draft.default, json!(0));
        assert!(violations(draft, json!(3650)).is_empty());
        assert!(!violations(draft, json!(3651)).is_empty());
        let dry = find(&defs, "documents.retention.dry-run").unwrap();
        assert!(dry.guard);
        assert_eq!(dry.default, json!(true));
        assert_eq!(age.category, "retention");
    }

    #[test]
    fn api_settings_and_quotas_are_seeded() {
        let defs = embedded();
        for (key, low, high) in [
            ("apis.call.default-timeout-seconds", 1, 300),
            ("apis.call.max-timeout-seconds", 1, 300),
            ("apis.call.connect-timeout-ms", 100, 30_000),
            ("apis.call.max-request-bytes", 1024, 8_388_608),
            ("apis.call.max-response-bytes", 1024, 8_388_608),
            ("apis.max-operations", 1, 1000),
            ("apis.call.max-per-minute", 1, 100_000),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert!(violations(d, json!(low)).is_empty(), "{key} {low}");
            assert!(violations(d, json!(high)).is_empty(), "{key} {high}");
            assert!(!violations(d, json!(low - 1)).is_empty(), "{key} below");
            assert!(!violations(d, json!(high + 1)).is_empty(), "{key} above");
            assert!(!d.guard, "{key}");
        }
        let private = find(&defs, "apis.call.private-hosts").unwrap();
        assert!(private.guard);
        assert_eq!(sorted(private), [Scope::Platform]);
        for key in ["quota.apis", "quota.egress-hosts"] {
            let d = find(&defs, key).unwrap();
            assert!(d.protected, "{key}");
        }
    }

    #[test]
    fn notify_smtp_and_egress_settings_are_guards() {
        let file: Value = serde_json::from_str(&notify_file("platform/setting-definitions.json")).unwrap();
        let notify: Vec<Definition> = file["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| crate::definitions::parse(record.as_object().unwrap(), "module:kn-notify").unwrap())
            .collect();
        for key in [
            "notify.smtp.host",
            "notify.smtp.port",
            "notify.smtp.tls",
            "notify.smtp.credential",
        ] {
            let d = find(&notify, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
        }
        let core = embedded();
        let egress: Vec<&Definition> = core.iter().filter(|d| d.key.starts_with("net.egress.")).collect();
        assert_eq!(
            egress.len(),
            3,
            "net.egress.allowed-ports, allowed-hosts and denied-cidrs"
        );
        for d in egress {
            assert!(d.guard, "{} is a guard setting", d.key);
        }
    }

    /// kn-identity's setting definitions, read in place from kn-protocol (`kn-core/modules`).
    fn identity_definitions() -> Vec<Definition> {
        let document: Value =
            serde_json::from_str(include_str!("../../../modules/kn-identity/kn-package.json")).unwrap();
        let file = document["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == "platform/setting-definitions.json")
            .and_then(|file| file["content"].as_str())
            .unwrap();
        let file: Value = serde_json::from_str(file).unwrap();
        file["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| crate::definitions::parse(record.as_object().unwrap(), "module:kn-identity").unwrap())
            .collect()
    }

    /// [`violations`] at the tenant scope over core's and kn-identity's definitions, with
    /// `platform` set at the platform scope when given.
    fn identity_violations(d: &Definition, platform: Option<Value>, value: Value) -> Vec<&'static str> {
        let mut definitions = embedded();
        definitions.extend(identity_definitions());
        let values = platform
            .map(|platform| {
                vec![kn_settings::PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: d.key.clone(),
                    value: platform,
                }]
            })
            .unwrap_or_default();
        let registry = kn_settings::Registry::from_layers(kn_settings::Layers {
            definitions,
            tiers: Vec::new(),
            values,
            tenant: None,
        });
        let view = kn_settings::View::new(std::sync::Arc::new(registry), None);
        let limits = crate::value::Limits {
            max_bytes: 65_536,
            backtrack_limit: DEFAULT_REGEX_BACKTRACK_LIMIT,
        };
        crate::value::check(d, &value, Scope::Tenant, &view, limits)
            .into_iter()
            .map(|v| v.code)
            .collect()
    }

    /// Kn-dev spec p8/07 C17: every `identity.client-metadata-documents.*` and
    /// `identity.oauth-resources.*` setting is a guard setting (a PAT cannot open URL clients or
    /// widen the fetch), with its scopes, range and default; the fetch bounds are platform-only.
    #[test]
    fn client_metadata_settings_are_guards() {
        let defs = identity_definitions();
        const PREFIX: &str = "identity.client-metadata-documents.";
        for (key, letters, range, default) in [
            ("enabled", "P T N", None, json!(true)),
            ("allowed-hosts", "P T N", None, json!([])),
            ("private-hosts", "P", None, json!([])),
            ("fetch-timeout-ms", "P", Some((500, 10_000)), json!(3000)),
            ("max-bytes", "P", Some((1024, 16_384)), json!(5120)),
            ("cache-max-seconds", "P", Some((60, 86_400)), json!(3600)),
            ("negative-cache-seconds", "P", Some((0, 600)), json!(30)),
            ("cache-entries", "P", Some((100, 100_000)), json!(10_000)),
            ("max-concurrent-fetches", "P", Some((1, 1000)), json!(50)),
            ("max-concurrent-per-host", "P", Some((1, 100)), json!(4)),
            ("per-host-fetches-per-minute", "P", Some((1, 6000)), json!(60)),
        ] {
            let key = format!("{PREFIX}{key}");
            let d = find(&defs, &key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(sorted(d), scopes(letters), "{key} scopes");
            assert_eq!(d.default, default, "{key} default");
            if let Some((low, high)) = range {
                assert_eq!(
                    (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                    (Some(low), Some(high)),
                    "{key}"
                );
            }
        }
        for key in [
            "identity.oauth-resources.access-token-ttl-seconds",
            "identity.oauth-resources.max-live-grants-per-client",
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
        }
        let all: Vec<&Definition> = defs
            .iter()
            .filter(|d| d.key.starts_with(PREFIX) || d.key.starts_with("identity.oauth-resources."))
            .collect();
        assert_eq!(all.len(), 13, "the thirteen settings of C17");
        assert!(all.iter().all(|d| d.guard));
        // The private-host exception is never a tenant's (C8).
        let private = find(&defs, "identity.client-metadata-documents.private-hosts").unwrap();
        assert_eq!(private.exposure, Exposure::Platform);
    }

    /// Kn-dev spec p8/07 C7, C17: `allowed-hosts` takes 0–100 host patterns (`example.com` or
    /// `*.example.com`) at the platform, tier and tenant scopes, and nothing else; a tenant's
    /// list only narrows the platform's (kn-identity requires a host to pass both lists), so a
    /// tenant value is never checked against the inherited one.
    #[test]
    fn tenant_allowed_hosts_narrow() {
        let defs = identity_definitions();
        let d = find(&defs, "identity.client-metadata-documents.allowed-hosts").unwrap();
        assert_eq!(sorted(d), scopes("P T N"));
        assert_eq!(d.default, json!([]));
        assert!(d.schema.get("x-kn-check").is_none(), "{}", d.schema);
        let platform = Some(json!(["example.com"]));
        for good in [
            json!([]),
            json!(["example.com"]),
            json!(["*.example.com", "agents.example.test"]),
        ] {
            assert!(
                identity_violations(d, platform.clone(), good.clone()).is_empty(),
                "{good}"
            );
        }
        let many: Vec<String> = (0..101).map(|n| format!("h{n}.example.com")).collect();
        for bad in [
            json!(["Example.com"]),
            json!(["*example.com"]),
            json!(["example"]),
            json!(["https://example.com"]),
            json!(["example.com", "example.com"]),
            json!("example.com"),
            json!(many),
        ] {
            assert!(
                !identity_violations(d, platform.clone(), bad.clone()).is_empty(),
                "{bad}"
            );
        }
    }

    /// Kn-dev spec p8/07 C17: a tenant value of the resource token's lifetime and of the grant
    /// cap may only lower the inherited one (`at-most-inherited`), within the schema's range.
    #[test]
    fn oauth_resource_tenant_values_only_lower() {
        let defs = identity_definitions();
        for (key, low, high, default) in [
            ("identity.oauth-resources.access-token-ttl-seconds", 300, 3600, 900),
            ("identity.oauth-resources.max-live-grants-per-client", 1, 100, 10),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert_eq!(sorted(d), scopes("P T N"), "{key}");
            assert_eq!(d.default, json!(default), "{key}");
            assert_eq!(d.schema["x-kn-check"], json!("at-most-inherited"), "{key}");
            assert_eq!(
                (d.schema["minimum"].as_u64(), d.schema["maximum"].as_u64()),
                (Some(low), Some(high)),
                "{key}"
            );
            // Against the default: lower passes, higher is refused.
            assert!(identity_violations(d, None, json!(default)).is_empty(), "{key}");
            assert!(identity_violations(d, None, json!(low)).is_empty(), "{key}");
            assert_eq!(identity_violations(d, None, json!(default + 1)), ["maxValue"], "{key}");
            // Against a platform value: the platform's value is the bound.
            assert!(
                identity_violations(d, Some(json!(high)), json!(high)).is_empty(),
                "{key}"
            );
            assert_eq!(
                identity_violations(d, Some(json!(low)), json!(low + 1)),
                ["maxValue"],
                "{key}"
            );
            assert!(!identity_violations(d, None, json!(low - 1)).is_empty(), "{key} below");
        }
    }

    /// Spec p3/04 C10, C12, C16: a personal access token can neither shorten nor arm the audit
    /// and token sweeps; every retention setting is in the `retention` category.
    #[test]
    fn audit_chain_settings_have_seeded_defaults() {
        let defs = embedded();
        for (key, default) in [
            ("audit.chain.max-block-rows", "10000"),
            ("audit.chain.seal-seconds", "60"),
            ("audit.chain.max-blocks-per-run", "10"),
            ("audit.chain.signing-key-max-age-days", "365"),
            ("audit.verify.max-sample-rows", "100000"),
            ("audit.export.keep-days", "7"),
            ("audit.touch.read-window-seconds", "600"),
            ("audit.touch.ancestor-actor", "false"),
            ("audit.record.max-skew-seconds", "300"),
            ("audit.custom-types.max", "50"),
            ("audit.retention.by-class", "{}"),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert_eq!(d.default, serde_json::from_str::<Value>(default).unwrap(), "{key}");
        }
    }

    /// Spec p10/18 R35: every setting of the key hierarchy is defined with its seeded default, its
    /// bounds and its scope; the key reference and the destroy delay are protected.
    #[test]
    fn protection_and_kms_settings_have_seeded_defaults() {
        let defs = embedded();
        for (key, default) in [
            ("protection.kek-ref", r#""default""#),
            ("protection.dek.max-age-days", "365"),
            ("protection.dek.max-seals", "1073741824"),
            ("protection.dek.count-flush-seconds", "30"),
            ("protection.dek-cache.max-entries", "10000"),
            ("protection.dek-cache.ttl-seconds", "300"),
            ("protection.dek-cache.stale-seconds", "900"),
            ("protection.dek-cache.verify-state", "false"),
            ("protection.destroy.min-revoked-days", "7"),
            ("kms.timeout-ms", "2000"),
            ("kms.max-concurrent-calls", "16"),
            ("kms.breaker.failures", "5"),
            ("kms.breaker.open-seconds", "15"),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert_eq!(d.default, serde_json::from_str::<Value>(default).unwrap(), "{key}");
            assert_eq!(d.category, "protection", "{key}");
        }
        for key in ["protection.kek-ref", "protection.destroy.min-revoked-days"] {
            assert!(find(&defs, key).unwrap().protected, "{key} is protected");
        }
    }

    #[test]
    fn audit_and_pat_retention_settings_are_guards() {
        let defs = embedded();
        for key in [
            "audit.retention-days",
            "audit.retention.by-class",
            "audit.retention.dry-run",
            "pat.retention.max-age-days",
            "pat.retention.dry-run",
            "retention.policies.dry-run",
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
        }
        for d in defs.iter().filter(|d| d.key.contains("retention")) {
            assert_eq!(d.category, "retention", "{} category", d.key);
        }
    }

    /// C1: every core setting of Appendix A that lands in Phase 1 has its definition with the
    /// same scopes; a later phase's key is a valid key in a core namespace, defined when it lands.
    #[test]
    fn every_appendix_a_setting_has_a_definition_when_its_phase_lands() {
        let defs = embedded();
        let package = core_model::package::core().unwrap();
        for (key, lands, letters, _default) in APPENDIX_A {
            assert!(crate::definitions::key_is_valid(key), "{key}");
            let namespace = key.split('.').next().unwrap();
            assert!(
                package.manifest.setting_namespaces.iter().any(|n| n == namespace),
                "{key}: namespace {namespace} is not core's"
            );
            if lands.starts_with("P1") {
                let d = find(&defs, key).unwrap_or_else(|| panic!("{key} lands in {lands} but has no definition"));
                assert_eq!(sorted(d), scopes(letters), "{key} scopes");
            }
        }
    }

    /// The six connection settings of spec p3/15 C1.
    const CONNECTION: [&str; 6] = [
        "config.git.credential",
        "config.git.branch",
        "config.git.path",
        "config.git.environment",
        "config.git.branch-prefix",
        "config.git.allow-public-repository",
    ];

    fn violations(d: &Definition, value: Value) -> Vec<&'static str> {
        let registry = kn_settings::Registry::from_layers(kn_settings::Layers {
            definitions: embedded(),
            tiers: Vec::new(),
            values: Vec::new(),
            tenant: None,
        });
        let view = kn_settings::View::new(std::sync::Arc::new(registry), None);
        let limits = crate::value::Limits {
            max_bytes: 65_536,
            backtrack_limit: DEFAULT_REGEX_BACKTRACK_LIMIT,
        };
        crate::value::check(d, &value, Scope::Tenant, &view, limits)
            .into_iter()
            .map(|v| v.code)
            .collect()
    }

    /// Spec p3/15 C1, C2: the six are tenant-only, admin-exposed guard settings whose values stay
    /// in their environment, and the definition checks hold the flags to the tenant scope.
    #[test]
    fn config_git_settings_are_tenant_local_guards() {
        let defs = embedded();
        for key in CONNECTION {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not seeded"));
            assert_eq!(d.allowed_scopes, [Scope::Tenant], "{key}");
            assert_eq!(d.exposure, Exposure::Admin, "{key}");
            assert!(d.guard, "{key} is a guard setting");
            assert!(d.local, "{key} is local");
            assert!(!d.protected, "{key} is written by a tenant user");
            assert_eq!(crate::definitions::local_problem(d), None, "{key}");
            assert_eq!(crate::definitions::tenant_credential_problem(d), None, "{key}");
        }
        // Only the six are local.
        let local: Vec<&str> = defs.iter().filter(|d| d.local).map(|d| d.key.as_str()).collect();
        assert_eq!(local, CONNECTION);
        let mut widened = find(&defs, "config.git.branch").unwrap().clone();
        widened.allowed_scopes = vec![Scope::Platform, Scope::Tenant];
        assert!(crate::definitions::local_problem(&widened).is_some());
        let mut credential = find(&defs, "config.git.credential").unwrap().clone();
        credential.allowed_scopes = vec![Scope::Tenant, Scope::Profile];
        assert!(crate::definitions::tenant_credential_problem(&credential).is_some());
    }

    /// Spec p3/15 C1: choosing the credential and allowing a public destination are vault
    /// decisions; the other four are the application's.
    #[test]
    fn config_git_credential_needs_manage_credentials() {
        let defs = embedded();
        for key in CONNECTION {
            let d = find(&defs, key).unwrap();
            let want = if matches!(key, "config.git.credential" | "config.git.allow-public-repository") {
                "MANAGE_CREDENTIALS"
            } else {
                "CUSTOMIZE_APPLICATION"
            };
            assert_eq!(d.write_permission, want, "{key}");
        }
        let credential = find(&defs, "config.git.credential").unwrap();
        assert_eq!(
            crate::service::tenant_credential_types(&credential.schema),
            Some(vec!["github-token".to_owned()])
        );
        assert_eq!(credential.schema["x-kn-ref"]["onDelete"], "restrict");
        assert!(violations(credential, Value::Null).is_empty());
    }

    /// Spec p3/15 C1: branch and prefix values are names git accepts.
    #[test]
    fn branch_grammar_vectors() {
        let defs = embedded();
        let branch = find(&defs, "config.git.branch").unwrap();
        for good in ["", "main", "release/2026.11", "a-b_c/d.e", &["p"; 10].join("/")] {
            assert!(violations(branch, Value::from(good)).is_empty(), "{good:?}");
        }
        for bad in [
            "a..b",
            "a.",
            ".a",
            "x.lock",
            "x.lock/y",
            "y/x.lock",
            "a//b",
            "/a",
            "a/",
            "a b",
            "a~b",
            &["p"; 11].join("/"),
            &"x".repeat(201),
        ] {
            assert!(!violations(branch, Value::from(bad)).is_empty(), "{bad:?}");
        }
        let prefix = find(&defs, "config.git.branch-prefix").unwrap();
        for good in ["kelta/save/", "save/", "a/b/c/d/e/"] {
            assert!(violations(prefix, Value::from(good)).is_empty(), "{good:?}");
        }
        for bad in ["kelta/save", "", "/", "x.lock/", "a..b/", "a/b/c/d/e/f/", ".a/"] {
            assert!(!violations(prefix, Value::from(bad)).is_empty(), "{bad:?}");
        }
        let environment = find(&defs, "config.git.environment").unwrap();
        assert!(violations(environment, Value::from("staging")).is_empty());
        assert!(!violations(environment, Value::from("Staging")).is_empty());
        let path = find(&defs, "config.git.path").unwrap();
        for good in [".", "tenants/acme", ".config", "..x"] {
            assert!(violations(path, Value::from(good)).is_empty(), "{good:?}");
        }
        for bad in ["", "..", "a/../b", "/abs", "a/", "a//b", "./a"] {
            assert!(!violations(path, Value::from(bad)).is_empty(), "{bad:?}");
        }
    }

    /// Spec p3/15 C16: the connector's limits are platform settings with the spec's bounds.
    #[test]
    fn config_git_limits_have_bounds() {
        const BOUNDS: [(&str, u64, u64); 8] = [
            ("config.git.call-timeout-ms", 1_000, 60_000),
            ("config.git.deadline-seconds", 30, 900),
            ("config.git.max-response-bytes", 1_048_576, 268_435_456),
            ("config.git.max-request-bytes", 1_048_576, 67_108_864),
            ("config.git.max-tree-entries", 100, 100_000),
            ("config.git.push.max-attempts", 1, 10),
            ("config.git.push.backoff-seconds", 1, 3_600),
            ("config.git.pushes.keep", 1, 1_000),
        ];
        let defs = embedded();
        for (key, min, max) in BOUNDS {
            let d = find(&defs, key).unwrap();
            assert_eq!(d.allowed_scopes, [Scope::Platform], "{key}");
            assert_eq!(d.exposure, Exposure::Platform, "{key}");
            assert!(!d.local, "{key}");
            assert_eq!(d.schema["minimum"], min, "{key}");
            assert_eq!(d.schema["maximum"], max, "{key}");
            assert!(violations(d, Value::from(min)).is_empty(), "{key}");
            assert!(violations(d, Value::from(max)).is_empty(), "{key}");
            assert_eq!(violations(d, Value::from(min - 1)), ["minValue"], "{key}");
            assert_eq!(violations(d, Value::from(max + 1)), ["maxValue"], "{key}");
        }
    }

    /// Kn-dev spec p4/02 C27: the module signing and call settings are platform-only guard
    /// settings with their ranges and defaults, and `platform.public-base-url`, now the module
    /// issuer (C8), is a guard setting too.
    #[test]
    fn module_settings_are_guards() {
        let defs = embedded();
        for (key, min, max, default) in [
            ("modules.signing.rotation-days", 1, 365, 30),
            ("modules.signing.min-rotation-interval-seconds", 10, 3600, 60),
            ("modules.assertion.lifetime-seconds", 10, 60, 30),
            ("modules.jwks.max-age-seconds", 60, 3600, 300),
            ("modules.principal-token.timeout-ms", 500, 10000, 2000),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(sorted(d), [Scope::Platform], "{key} scopes");
            assert_eq!(d.default, Value::from(default), "{key} default");
            assert_eq!(d.schema["minimum"], Value::from(min), "{key} minimum");
            assert_eq!(d.schema["maximum"], Value::from(max), "{key} maximum");
        }
        let issuer = find(&defs, "platform.public-base-url").unwrap();
        assert!(issuer.guard, "platform.public-base-url is a guard setting");
    }

    /// Kn-dev spec p5/01 C19: the delegated token cache's bound is a platform guard setting, 100
    /// to 100000, default 10000 (`core_modules::token::DELEGATED_CACHE_ENTRIES`).
    #[test]
    fn delegated_token_settings_are_guards() {
        let defs = embedded();
        let key = "modules.delegated-token.cache-entries";
        let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
        assert!(d.guard, "{key} is a guard setting");
        assert_eq!(sorted(d), [Scope::Platform], "{key} scopes");
        assert_eq!(d.default, Value::from(10_000));
        assert_eq!(d.schema["minimum"], Value::from(100));
        assert_eq!(d.schema["maximum"], Value::from(100_000));
    }

    /// Kn-dev spec p4/13 C20: how many member quotas one collection may carry is a platform guard
    /// setting, 1 to 100, default 20.
    #[test]
    fn member_quota_settings_definitions() {
        let defs = embedded();
        let d = find(&defs, "quotas.member.max-per-collection").expect("the setting is defined");
        assert!(d.guard, "a guard setting");
        assert_eq!(sorted(d), [Scope::Platform]);
        assert_eq!(d.default, Value::from(20));
        assert_eq!(d.schema["minimum"], Value::from(1));
        assert_eq!(d.schema["maximum"], Value::from(100));
        assert_eq!(violations(d, Value::from(0)), ["minValue"]);
        assert_eq!(violations(d, Value::from(101)), ["maxValue"]);
    }

    /// Kn-dev spec p4/03 C33, Annex E: the lifecycle notice settings are platform-only guard
    /// settings with their ranges and defaults, and `quota.module-installs` is a quota.
    #[test]
    fn module_notice_settings_are_guards() {
        let defs = embedded();
        for (key, min, max, default) in [
            ("modules.notices.timeout-ms", 500, 30000, 10000),
            ("modules.notices.max-attempts", 1, 12, 8),
            ("modules.notices.backoff-seconds", 1, 60, 5),
            ("modules.calls.connect-timeout-ms", 500, 10000, 2000),
            ("modules.actions.max-response-bytes", 1024, 4194304, 1048576),
            ("modules.tasks.max-duration-seconds", 60, 604800, 86400),
            ("modules.tasks.max-pending-per-install", 1, 100000, 1000),
            ("modules.settings.max-bytes", 1024, 262144, 16384),
            ("modules.credential-reads.max-per-minute", 1, 6000, 60),
            ("modules.health.timeout-ms", 500, 10000, 2000),
            ("modules.health.checks-per-minute", 1, 600, 12),
            ("modules.breaker.failure-threshold", 1, 100, 5),
            ("modules.breaker.open-seconds", 5, 3600, 30),
            ("modules.breaker.max-open-seconds", 30, 86400, 300),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(sorted(d), [Scope::Platform], "{key} scopes");
            assert_eq!(d.default, Value::from(default), "{key} default");
            assert_eq!(d.schema["minimum"], Value::from(min), "{key} minimum");
            assert_eq!(d.schema["maximum"], Value::from(max), "{key} maximum");
        }
        let quota = find(&defs, "quota.module-installs").unwrap();
        assert_eq!(quota.default, Value::from(25));
        assert_eq!(quota.schema["maximum"], Value::from(1000));
    }

    /// Kn-dev spec p4/05 C25: the module event settings, their ranges, defaults and guards, and the
    /// delivery consumer's handler timeout at most its ack wait.
    #[test]
    fn module_event_settings_definitions() {
        let defs = embedded();
        for (key, min, max, default, guard) in [
            ("modules.events.max-in-flight", 1_u64, 256_u64, 8_u64, true),
            ("modules.events.max-payload-bytes", 1024, 1_048_576, 65_536, true),
            ("modules.events.publish-max-per-minute", 1, 60_000, 600, true),
            (
                "events.stream.kn-module-deliveries.max-age-ms",
                60_000,
                31_536_000_000,
                604_800_000,
                false,
            ),
            (
                "events.stream.kn-module-deliveries.duplicate-window-ms",
                1000,
                31_536_000_000,
                120_000,
                false,
            ),
            (
                "events.consumer.kn-module-deliveries.ack-wait-ms",
                31_000,
                3_600_000,
                45_000,
                true,
            ),
            (
                "events.consumer.kn-module-deliveries.handler-timeout-ms",
                30_001,
                3_600_000,
                40_000,
                true,
            ),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert_eq!(d.guard, guard, "{key} guard");
            assert_eq!(sorted(d), [Scope::Platform], "{key} scopes");
            assert_eq!(d.default, Value::from(default), "{key} default");
            assert_eq!(d.schema["minimum"], Value::from(min), "{key} minimum");
            assert_eq!(d.schema["maximum"], Value::from(max), "{key} maximum");
            assert!(violations(d, Value::from(min - 1)).contains(&"minValue"), "{key}");
            assert!(violations(d, Value::from(max + 1)).contains(&"maxValue"), "{key}");
        }
        let backoff = find(&defs, "modules.events.backoff-seconds").unwrap();
        assert!(backoff.guard);
        assert_eq!(backoff.default, serde_json::json!([5, 30, 120, 600, 3600]));
        assert!(violations(backoff, serde_json::json!([])).contains(&"minItems"));
        assert!(violations(backoff, serde_json::json!([0])).contains(&"minValue"));
        assert!(violations(backoff, serde_json::json!([86_401])).contains(&"maxValue"));
        assert!(violations(backoff, Value::from(vec![1_u64; 11])).contains(&"maxItems"));
        let handler = find(&defs, "events.consumer.kn-module-deliveries.handler-timeout-ms").unwrap();
        assert_eq!(
            handler.schema["x-kn-check"],
            serde_json::json!({"name": "window-of", "sibling": "ack-wait-ms"})
        );
    }

    /// Kn-dev spec p4/06 C22: the module route settings are platform-only guard settings with
    /// their ranges and defaults. The ranges keep the edge's timeouts above core's (C3).
    #[test]
    fn module_route_settings_ranges() {
        let defs = embedded();
        for (key, min, max, default) in [
            ("modules.routes.max-body-bytes", 1024_u64, 4_194_304_u64, 4_194_304_u64),
            ("modules.routes.max-response-bytes", 1024, 67_108_864, 16_777_216),
            (
                "modules.routes.max-stream-bytes",
                1_048_576,
                5_497_558_138_880,
                5_368_709_120,
            ),
            ("modules.routes.stream-idle-timeout-ms", 1000, 3_600_000, 300_000),
            ("modules.routes.stream-max-seconds", 60, 86_400, 3600),
            ("modules.routes.ws-max-message-bytes", 1024, 16_777_216, 1_048_576),
            ("modules.routes.max-in-flight", 1, 65_536, 512),
            ("modules.routes.max-in-flight-per-tenant", 1, 65_536, 64),
            ("modules.routes.max-in-flight-public-per-tenant", 1, 65_536, 16),
            ("modules.routes.max-streams", 1, 65_536, 1024),
            ("modules.routes.max-streams-per-tenant", 1, 65_536, 64),
            (
                "modules.routes.max-buffered-bytes",
                4_194_304,
                17_179_869_184,
                268_435_456,
            ),
        ] {
            let d = find(&defs, key).unwrap_or_else(|| panic!("{key} is not defined"));
            assert!(d.guard, "{key} is a guard setting");
            assert_eq!(sorted(d), [Scope::Platform], "{key} scopes");
            assert_eq!(d.schema["type"], "integer", "{key} type");
            assert_eq!(d.default, Value::from(default), "{key} default");
            assert_eq!(d.schema["minimum"], Value::from(min), "{key} minimum");
            assert_eq!(d.schema["maximum"], Value::from(max), "{key} maximum");
            assert!(violations(d, Value::from(min - 1)).contains(&"minValue"), "{key}");
            assert!(violations(d, Value::from(max + 1)).contains(&"maxValue"), "{key}");
        }
        let types = find(&defs, "modules.routes.response-media-types").unwrap();
        assert!(types.guard);
        assert_eq!(sorted(types), [Scope::Platform]);
        assert_eq!(
            types.default,
            serde_json::json!([
                "application/json",
                "application/*+json",
                "text/event-stream",
                "text/plain",
                "text/csv",
                "application/pdf",
                "application/octet-stream",
                "image/png",
                "image/jpeg",
                "image/gif",
                "image/webp"
            ])
        );
        assert!(violations(types, types.default.clone()).is_empty());
    }

    /// Kn-dev spec p4/06 C16, C22: the setting's schema refuses every type a browser runs or
    /// renders as a document on the platform's origin.
    #[test]
    fn response_media_types_refuse_active_content() {
        let defs = embedded();
        let types = find(&defs, "modules.routes.response-media-types").unwrap();
        for refused in [
            "text/html",
            "application/xhtml+xml",
            "image/svg+xml",
            "application/xml",
            "text/xml",
            "application/atom+xml",
            "application/*+xml",
            "text/javascript",
            "application/javascript",
            "application/x-javascript",
            "application/ecmascript",
            "text/css",
        ] {
            let found = violations(types, serde_json::json!(["application/json", refused]));
            assert_eq!(found, ["enum"], "{refused}");
        }
        for allowed in [
            "application/zip",
            "text/markdown",
            "application/vnd.ms-excel",
            "audio/*+ogg",
        ] {
            assert!(violations(types, serde_json::json!([allowed])).is_empty(), "{allowed}");
        }
        // Parameters, upper case and wildcards other than a structured suffix are not essences.
        for malformed in ["text/plain; charset=utf-8", "Text/Plain", "*/*", "image/*"] {
            assert!(
                !violations(types, serde_json::json!([malformed])).is_empty(),
                "{malformed}"
            );
        }
    }
}
