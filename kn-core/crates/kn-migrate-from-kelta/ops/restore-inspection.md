# Restore-only source inspection

Use the approved isolated clone runbook in `homelab-argo/kelta-next/README.md`. The existing namespace is `kelta-next`, the restored CNPG cluster `prod-clone` and the source database `emf_control_plane`. This historical clone is suitable for initial schema inspection only. Repeat the rehearsal against a fresh restored production copy before any cutover decision. Verify the current Kubernetes context, namespace, cluster identity and restore status before granting the reader role or rendering the job. Do all private operations from the approved cluster environment. Never connect to the production service or send source values, credentials, identifiers or raw logs to a workstation or repository.

## Build and pin the job image

The converter image is independent of the application distribution until the full converter is reviewed. Build it from the exact reviewed Git checkout and publish to the approved operator image registry using the project's normal registry credentials. The image uses the existing pinned Rust/distroless bases, compiles the locked workspace and has no network listener or shell.

```sh
docker buildx build --platform linux/amd64 \
  -f kn-core/crates/kn-migrate-from-kelta/Dockerfile \
  -t "$CONVERTER_IMAGE_TAG" --push .
```

Resolve the published image digest and use only the immutable `name@sha256:...` reference in the job. Check the selected architecture against the restore node. Record the converter Git commit, image digest, approved source tag and restore identity in the private run evidence. Do not use a floating tag in the job.

## Clone reader role

The converter uses a separate login with `BYPASSRLS` for complete legacy source accounting and explicit tenant predicates. It needs only `CONNECT`, `USAGE`, table `SELECT`, and `EXECUTE` on `pg_catalog.pg_control_system()`. It must not have superuser, replication, role/database creation, schema creation, or table DML privileges. The source snapshot itself is always repeatable-read and read-only, independently of the role configuration.

The approved operator performs this setup only by opening `psql` **inside the restored clone pod** and checking `current_database()`, `cluster_name`, and the CNPG cluster label before executing any role changes. Do not obtain or print the production superuser password. The following SQL is for a dedicated new clone-only role. It creates access metadata in the clone and does not modify tenant rows.

```sql
CREATE ROLE kn_phase7_clone_reader LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS;
ALTER ROLE kn_phase7_clone_reader SET default_transaction_read_only = on;
ALTER ROLE kn_phase7_clone_reader SET search_path = pg_catalog;
GRANT CONNECT ON DATABASE emf_control_plane TO kn_phase7_clone_reader;
GRANT USAGE ON SCHEMA public TO kn_phase7_clone_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO kn_phase7_clone_reader;
GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO kn_phase7_clone_reader;
```

Use `\password kn_phase7_clone_reader` interactively inside the approved environment (or the approved Secret provisioning integration). The generated password belongs only in the protected descriptor credential store. Grant `USAGE` and `SELECT ON ALL TABLES` in the selected tenant's catalog-verified physical schema only. Quote the schema identifier with `format('%I',...)` in `psql` and verify the selected tenant record and slug before granting access. Do not grant privileges in peer tenant schemas. No grants on Cerbos or unrelated databases are needed. The clone reader role must not inherit another role. PostgreSQL's `PUBLIC` may retain `CREATE` on old schemas or databases; verify and remove that grant in the clone only with the restore owner's approval if it makes the reader writable. Do not change production grants.

Before the job, connect as the reader and verify it cannot write. Run this read-only privilege query without printing credentials.

```sql
SELECT NOT rolsuper AND rolbypassrls AND NOT rolcreaterole AND NOT rolcreatedb AND NOT rolreplication
FROM pg_catalog.pg_roles WHERE rolname=current_user;
SELECT NOT EXISTS (
  SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
  WHERE c.relkind IN ('r','p','f') AND n.nspname NOT IN ('pg_catalog','information_schema')
  AND has_table_privilege(c.oid,'INSERT,UPDATE,DELETE,TRUNCATE,TRIGGER,REFERENCES')
) AND NOT EXISTS (
  SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname NOT IN ('pg_catalog','information_schema')
  AND has_schema_privilege(n.oid,'CREATE')
) AND NOT has_database_privilege(current_database(),'CREATE');
```

Both queries must return true. The converter repeats these checks itself and refuses a login with any such grant. Do not run an actual write test on real tenant rows.

## TLS and protected approved descriptor

The expected clone read-write service hostname is `prod-clone-rw.kelta-next.svc`, port 5432. Use the restored CNPG cluster's generated CA Secret `prod-clone-ca`, mounting only its public `ca.crt` at `/run/kn-migration/source-ca.crt`. Independently verify this Secret belongs to the restored cluster and its TLS server certificate has the expected service hostname in its SAN. From an approved in-cluster diagnostic pod, `openssl s_client -starttls postgres -connect prod-clone-rw.kelta-next.svc:5432 -verify_hostname prod-clone-rw.kelta-next.svc -verify_return_error -CAfile /run/kn-migration/source-ca.crt` must validate. If required SAN or CA is absent, repair the clone's TLS configuration before inspection. Never weaken TLS to an unchecked certificate or a production CA/hostname.

The descriptor is a protected JSON Secret mounted read-only, mode `0440` or stricter, in an operator-only job. Its schema is [`../contracts/descriptor.schema.json`](../contracts/descriptor.schema.json). Its approved private fields include:

- DSN for the clone-reader login using `postgresql://...@prod-clone-rw.kelta-next.svc:5432/emf_control_plane?sslmode=verify-full&sslrootcert=/run/kn-migration/source-ca.crt`; the actual password is percent-encoded in the approved Secret provisioning path.
- `host: prod-clone-rw.kelta-next.svc`, `port: 5432`, `database: emf_control_plane`, `role: kn_phase7_clone_reader`.
- `deploymentKind: restored-clone`, `release: migration-source/v227-8c7ea76`, `productionClusterName` from approved production deployment metadata.
- `clusterName`, `systemIdentifier`, `databaseOid` from the independently verified restored database. Query those inside the clone pod, without emitting them to a public console:

```sql
SELECT current_setting('cluster_name'), system_identifier::text,
       (SELECT oid::text FROM pg_catalog.pg_database WHERE datname=current_database())
FROM pg_catalog.pg_control_system();
```

The physical restore can retain production's system identifier, therefore the independent clone CA, verified service hostname, distinct `cluster_name`, database OID, role and database name all participate in identity validation. If the clone's `cluster_name` is empty or matches production, stop and obtain an independently configured clone identity from the restore owner. The descriptor is evidence from the approved deployment, not a way for the converter to discover or authorize its own target. Keep its contents and credentials in Kubernetes Secrets, never in Git, a shell command line, rendered job YAML, stdout, or artifacts. The job should mount only this descriptor and the clone CA.

## Run and assess

Use [`inspect-job.template.yaml`](inspect-job.template.yaml) as a template, substituting the actual private approved values. Apply only within the approved restore namespace. The job runs under an unprivileged UID, with no service account token, no incoming access and egress only to the restored PostgreSQL pods and cluster DNS. Verify the DNS selector matches the cluster's actual DNS pods before applying. The descriptor Secret is mounted read-only with restrictive file permissions. Kubernetes Secret volume file access should use the dedicated group configured by the job. The selected tenant slug belongs in the private run manifest; the converter never includes it in the report.

Collect only the sanitized aggregate JSON report and process exit code. Source inspection can accept the tagged worker history and schema contract, or return typed blockers for additional independently managed schemas, unknown columns, unsupported physical storage, source-role privileges, unexpected references and deployment identity. A source inspection result always has `migrationReady: false`. An accepted inspection is neither a production rehearsal, accepted migration plan nor activation authorization. The current `plan` validates mappings and the pinned KN target SQLx histories but remains blocked until export/import and independent verification are complete. The supplied Job intentionally has no target descriptor or authorization to create one.

Remove the approved inspection Job and its short-lived role and descriptor Secret after collecting the private evidence, following the clone owner's cleanup process. Dropping the dedicated reader role requires revoking its explicit grants first. Do not delete the restore cluster or data until its owner has separately authorized teardown.
