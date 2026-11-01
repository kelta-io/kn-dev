#!/usr/bin/env python3
"""Spike (b), prod-clone half: load every tenant from a *clone* of production the way
`CerbosPolicySyncService.syncTenant` (commit f10ce99) does, and write the harness inputs.

Connects with the libpq environment (PGHOST/PGPORT/PGUSER/PGPASSWORD); it refuses any host
other than 127.0.0.1 / localhost, so it only ever reads the port-forwarded clone. The role must
bypass RLS; the script applies each tenant's RLS visibility itself (`tenant_id = T`, plus
`system_collection = true` rows for collection/field, as the `system_rows_read` policies do).

Everything it writes holds clone data and goes under the gitignored `prod/` directory:

  prod/out/fixtures/tNN.json        one Fixture per tenant with >= 1 profile (owner scope off:
                                    the PDP does not do owner scope, the worker does)
  prod/out/system-collections.json  ids of the system collections
  prod/tenants.json                 label -> tenant id, status, routable
  prod/owner/tNN.json               fixture with owner scope + users/records/shares (item 12)
  prod/records/tNN.json             sampled rows, mapped as the worker maps them (item 11)
  prod/stats.json                   SQL aggregates for the section 9 items

Usage: scripts/prod-extract.py [--sample N]   (rows sampled per tenant collection, default 200)
"""
import datetime as dt
import decimal
import json
import os
import re
import sys
from pathlib import Path

import psycopg2

ROOT = Path(__file__).resolve().parent.parent
PROD = ROOT / "prod"
SAMPLE = int(sys.argv[sys.argv.index("--sample") + 1]) if "--sample" in sys.argv else 200

if os.environ.get("PGHOST") not in ("127.0.0.1", "localhost"):
    sys.exit("refusing: PGHOST must be the local port-forward to the clone (127.0.0.1)")


def connect(db=None):
    kw = {"dbname": db} if db else {}
    c = psycopg2.connect(**kw)
    c.set_session(readonly=True, autocommit=True)
    return c


conn = connect()
cur = conn.cursor()


def q(sql, *args):
    cur.execute(sql, args if args else None)
    return cur.fetchall()


def to_bool(v):
    # CerbosPolicySyncService.toBoolean
    if isinstance(v, bool):
        return v
    if isinstance(v, (int, float)):
        return int(v) != 0
    if isinstance(v, str):
        return v.lower() == "true"
    return False


def snake(name):
    # PhysicalTableStorageAdapter.toSnakeCase (camelCase -> snake_case)
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name).lower()


system_ids = [r[0] for r in q("SELECT id FROM collection WHERE system_collection = true ORDER BY id")]
system_set = set(system_ids)

tenants = q(
    """SELECT t.id, t.status, t.slug,
              (SELECT count(*) FROM profile p WHERE p.tenant_id = t.id) AS profiles
       FROM tenant t ORDER BY t.status, t.id"""
)
labels = {}
n = 0
for tid, status, slug, profiles in tenants:
    if profiles == 0:
        continue  # syncTenant: "No profiles found ... skipping"
    n += 1
    labels[tid] = f"t{n:02d}"

for d in ("out/fixtures", "owner", "records"):
    p = PROD / d
    p.mkdir(parents=True, exist_ok=True)
    for f in p.glob("*.json"):
        f.unlink()


def fields_of(collection_ids):
    out = {}
    if not collection_ids:
        return out
    for cid, name, ty, column in q(
        "SELECT collection_id, name, type, column_name FROM field WHERE active = true AND collection_id = ANY(%s) ORDER BY collection_id, name",
        list(collection_ids),
    ):
        out.setdefault(cid, []).append({"name": name, "type": ty, "column": column})
    return out


def build_fixture(tid, with_owner_scope):
    # findActiveCollections under RLS: the tenant's active collections + active system ones
    colls = q(
        """SELECT id, name, active, owner_field, owner_scope, owner_scope_reads
           FROM collection WHERE (tenant_id = %s OR system_collection = true) ORDER BY id""",
        tid,
    )
    fields = fields_of([c[0] for c in colls])
    collections = []
    for cid, name, active, owner_field, owner_scope, reads in colls:
        if not active and cid in system_set:
            continue
        c = {
            "id": cid,
            "name": name,
            "active": bool(active),
            "fields": [{"name": f["name"], "type": f["type"]} for f in fields.get(cid, [])],
        }
        if with_owner_scope and owner_field and (owner_scope or "NONE").upper() != "NONE":
            c["ownerField"] = owner_field
            c["ownerScope"] = owner_scope.upper()
            c["ownerScopeReads"] = reads is not False
        collections.append(c)
    profiles = []
    for pid, pname in q("SELECT id, name FROM profile WHERE tenant_id = %s ORDER BY id", tid):
        sysp = {}
        for name, granted in q(
            "SELECT permission_name, granted FROM profile_system_permission WHERE profile_id = %s AND tenant_id = %s ORDER BY permission_name",
            pid,
            tid,
        ):
            if name is not None and to_bool(granted):
                sysp[name] = True
        objp = {}
        for cid, cc, cr, ce, cd in q(
            """SELECT collection_id, can_create, can_read, can_edit, can_delete
               FROM profile_object_permission WHERE profile_id = %s AND tenant_id = %s ORDER BY collection_id""",
            pid,
            tid,
        ):
            if cid is None:
                continue
            objp[cid] = {"canCreate": to_bool(cc), "canRead": to_bool(cr), "canEdit": to_bool(ce), "canDelete": to_bool(cd)}
        fldp = {}
        # SELECT_PROFILE_FIELD_PERMISSIONS, with the RLS visibility of field/collection applied
        for cname, fname, vis in q(
            """SELECT COALESCE(c.name, pfp.collection_id), COALESCE(f.name, pfp.field_id), pfp.visibility
               FROM profile_field_permission pfp
               LEFT JOIN field f ON f.id = pfp.field_id
                    AND (f.tenant_id = %s OR EXISTS (SELECT 1 FROM collection sc WHERE sc.id = f.collection_id AND sc.system_collection))
               LEFT JOIN collection c ON c.id = pfp.collection_id AND (c.tenant_id = %s OR c.system_collection)
               WHERE pfp.profile_id = %s AND pfp.tenant_id = %s ORDER BY 1, 2""",
            tid,
            tid,
            pid,
            tid,
        ):
            if cname is None or fname is None or vis is None:
                continue
            fldp.setdefault(cname, {})[fname] = vis
        profiles.append({"id": pid, "name": pname, "systemPermissions": sysp, "objectPermissions": objp, "fieldPermissions": fldp})
    rules = []
    for rid, prof, cid, action, effect, cond, enabled in q(
        """SELECT id, profile_id, collection_id, action, effect, condition_json, enabled
           FROM profile_custom_rules WHERE tenant_id = %s ORDER BY id""",
        tid,
    ):
        if isinstance(cond, str):
            try:
                cond = json.loads(cond)
            except ValueError:
                pass
        rules.append(
            {"id": rid, "profileId": prof, "collectionId": cid, "action": action, "effect": effect, "condition": cond, "enabled": to_bool(enabled)}
        )
    return {"tenantId": tid, "collections": collections, "profiles": profiles, "customRules": rules}, colls, fields


def java_instant(v):
    # java.time.Instant.toString: UTC, fraction printed in groups of 3 digits, none when zero
    if v.tzinfo is None:
        v = v.replace(tzinfo=dt.timezone.utc)
    v = v.astimezone(dt.timezone.utc)
    base = v.strftime("%Y-%m-%dT%H:%M:%S")
    us = v.microsecond
    if us == 0:
        frac = ""
    elif us % 1000 == 0:
        frac = f".{us // 1000:03d}"
    else:
        frac = f".{us:06d}"
    return base + frac + "Z"


def worker_attr(v):
    """CerbosAuthorizationService.toAttributeValue applied to a QueryEngine value:
    String -> string, Number -> double, Boolean -> bool, anything else -> String.valueOf."""
    if v is None:
        return None
    if isinstance(v, bool):
        return v
    if isinstance(v, (int, float, decimal.Decimal)):
        return float(v)
    if isinstance(v, str):
        return v
    if isinstance(v, dt.datetime):
        return java_instant(v)  # Timestamp -> Instant -> String.valueOf
    if isinstance(v, dt.date):
        return v.isoformat()  # java.sql.Date.toString
    if isinstance(v, (dict, list)):
        return "<Map/List toString>"  # String.valueOf(Map|List): a string; the text is irrelevant here
    return str(v)


stats = {"tenants": {}, "rules": {}, "numeric": [], "datetime": [], "permRefs": {}}
tenant_rows = {}
for tid, status, slug, profiles in tenants:
    if tid not in labels:
        continue
    label = labels[tid]
    fixture, colls, fields = build_fixture(tid, with_owner_scope=False)
    (PROD / "out/fixtures" / f"{label}.json").write_text(json.dumps(fixture, indent=1))
    tenant_rows[label] = {"id": tid, "status": status, "routable": status != "DECOMMISSIONED" and slug is not None}

    # item 11 + 7: sampled rows of the tenant's own active collections, from its schema
    samples = []
    if slug:
        for cid, name, active, *_ in colls:
            if not active or cid in system_set:
                continue
            exists = q("SELECT 1 FROM information_schema.tables WHERE table_schema = %s AND table_name = %s", slug, name)
            if not exists:
                continue
            fl = fields.get(cid, [])
            rev = {}
            for f in fl:
                # tenant collections: the column is snake_case(field name) (reverse-mapped back)
                rev[snake(f["name"])] = f["name"]
            for col in ("created_by", "updated_by", "created_at", "updated_at"):
                rev.setdefault(col, re.sub(r"_([a-z])", lambda m: m.group(1).upper(), col))
            cur.execute(f'SELECT * FROM "{slug}"."{name}" ORDER BY id LIMIT %s', (SAMPLE,))
            cols = [d[0] for d in cur.description]
            for row in cur.fetchall():
                attrs = {}
                for col, v in zip(cols, row):
                    if col == "id":
                        continue
                    a = worker_attr(v)
                    if a is not None:
                        attrs[rev.get(col, col)] = a
                samples.append({"collection": name, "attrs": attrs})
            # item 7: range / scale of numeric fields, sub-millisecond datetimes (whole table)
            for f in fl:
                ty = (f["type"] or "").upper()
                col = snake(f["name"])
                if col not in cols:
                    continue
                if ty in ("CURRENCY", "DOUBLE", "PERCENT", "NUMBER", "DECIMAL"):
                    r = q(
                        f'''SELECT count("{col}"), max(abs("{col}"::numeric)),
                                   max(scale("{col}"::numeric)),
                                   count(*) FILTER (WHERE "{col}"::numeric <> round("{col}"::numeric, 4)),
                                   count(*) FILTER (WHERE abs("{col}"::numeric) > 922337203685477.5807)
                            FROM "{slug}"."{name}"'''
                    )[0]
                    stats["numeric"].append(
                        {"tenant": label, "type": ty, "nonNull": r[0], "maxAbs": float(r[1]) if r[1] is not None else None,
                         "maxScale": r[2], "beyond4dp": r[3], "outsideDecimalRange": r[4]}
                    )
                elif ty in ("DATETIME", "TIMESTAMP"):
                    r = q(
                        f'''SELECT count("{col}"),
                                   count(*) FILTER (WHERE (extract(microseconds FROM "{col}")::bigint % 1000) <> 0)
                            FROM "{slug}"."{name}"'''
                    )[0]
                    stats["datetime"].append({"tenant": label, "nonNull": r[0], "subMillisecond": r[1]})
    if samples:
        (PROD / "records" / f"{label}.json").write_text(json.dumps({"tenantId": tid, "samples": samples}))

    # item 12: owner-scoped collections and collections with record shares, on real data
    owner_colls = [c for c in colls if c[2] and c[3] and (c[4] or "NONE").upper() != "NONE" and c[0] not in system_set]
    share_colls = [r[0] for r in q("SELECT DISTINCT collection_id FROM record_share WHERE tenant_id = %s", tid)]
    picked = {c[0]: c for c in owner_colls}
    for c in colls:
        if c[0] in share_colls and c[2]:
            picked[c[0]] = c
    if picked and slug:
        fx, _, flds = build_fixture(tid, with_owner_scope=True)
        users = []
        for i, (uid, prof, utype) in enumerate(
            q("SELECT id, profile_id, user_type FROM platform_user WHERE tenant_id = %s AND status = 'ACTIVE' ORDER BY id", tid)
        ):
            groups = [g[0] for g in q("SELECT group_id FROM group_membership WHERE member_type = 'USER' AND member_id = %s ORDER BY 1", uid)]
            users.append({"email": f"u{i}@example.test", "userId": uid, "profile": prof or "", "portal": (utype or "").upper() == "PORTAL", "groups": groups})
        records = {}
        for cid, name, active, owner_field, *_ in picked.values():
            col = None
            if owner_field:
                f = next((f for f in flds.get(cid, []) if f["name"] == owner_field), None)
                col = (f["column"] if f and f["column"] else snake(owner_field))
            sel = f'"{col}"' if col else "created_by"
            if cid in system_set:
                # a system collection's rows live in one public table, filtered by tenant_id; the
                # table name is in the Java builder, so try the usual snake_case spellings
                base = name.replace("-", "_")
                table = next(
                    (t for t in (base, base[:-1] if base.endswith("s") else base)
                     if q("SELECT 1 FROM information_schema.columns WHERE table_schema = 'public' AND table_name = %s AND column_name = 'tenant_id'", t)),
                    None,
                )
                if table is None:
                    continue
                records[name] = [{"id": r[0], "owner": r[1]} for r in q(
                    f'SELECT id::text, {sel}::text FROM public."{table}" WHERE tenant_id = %s ORDER BY id LIMIT 5000', tid)]
                continue
            exists = q("SELECT 1 FROM information_schema.tables WHERE table_schema = %s AND table_name = %s", slug, name)
            if not exists:
                continue
            records[name] = [{"id": r[0], "owner": r[1]} for r in q(f'SELECT id::text, {sel}::text FROM "{slug}"."{name}" ORDER BY id LIMIT 5000')]
        shares = [
            {"collection": cname, "record": rec, "who": (who or "").upper(), "id": sid, "level": (lvl or "").upper()}
            for cname, rec, who, sid, lvl in q(
                """SELECT c.name, r.record_id, r.shared_with_type, r.shared_with_id, r.access_level
                   FROM record_share r JOIN collection c ON c.id = r.collection_id WHERE r.tenant_id = %s ORDER BY 1, 2, 4""",
                tid,
            )
        ]
        (PROD / "owner" / f"{label}.json").write_text(
            json.dumps({"fixture": fx, "data": {"tenantId": tid, "users": users, "records": records, "shares": shares}})
        )

    # item 9: permission rows pointing at collections the tenant cannot see as active
    refs = q(
        """SELECT CASE WHEN c.id IS NULL THEN 'missing'
                       WHEN NOT (c.tenant_id = %s OR c.system_collection) THEN 'other-tenant'
                       WHEN NOT c.active THEN 'inactive' ELSE 'active' END, count(*)
           FROM profile_object_permission o LEFT JOIN collection c ON c.id = o.collection_id
           WHERE o.tenant_id = %s GROUP BY 1""",
        tid,
        tid,
    )
    stats["permRefs"][label] = dict(refs)
    stats["tenants"][label] = {"status": status, "profiles": profiles, "customRules": len(fixture["customRules"])}

# items 2, 3, 6, 8: custom-rule aggregates (all tenants, including ones without profiles)
stats["rules"]["total"] = q("SELECT count(*) FROM profile_custom_rules")[0][0]
stats["rules"]["byEffect"] = {f"{e}|enabled={en}": c for e, en, c in q("SELECT effect, enabled, count(*) FROM profile_custom_rules GROUP BY 1, 2")}
stats["rules"]["byAction"] = {a: c for a, c in q("SELECT action, count(*) FROM profile_custom_rules GROUP BY 1")}

(PROD / "out/system-collections.json").write_text(json.dumps(system_ids))
(PROD / "tenants.json").write_text(json.dumps(tenant_rows, indent=1))
(PROD / "stats.json").write_text(json.dumps(stats, indent=1, default=str))
print(f"{len(labels)} tenant fixtures, {len(system_ids)} system collections, "
      f"{sum(1 for _ in (PROD / 'records').glob('*.json'))} record-sample files, "
      f"{sum(1 for _ in (PROD / 'owner').glob('*.json'))} owner-share files, custom rules: {stats['rules']['total']}")
