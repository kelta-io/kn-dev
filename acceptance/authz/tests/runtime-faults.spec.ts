/** P2/14 real two-Core/two-Edge outage, missing notification and active realtime regression.
 * Run only through ../runtime-faults.sh on a disposable candidate stack. Not acceptance evidence
 * until both actual topologies run this exact fixture. */
import { expect, test } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, grantSystem, grantObject, post, resourceOf,
  userOn, eventually, moveUser, deactivateUser, remove, deleteCollection, show,
  isRecord, resourcesOf, type ApiResult, type Client,
} from '../support/authz';
import { forSlice } from '../support/slices';
import { storedId } from '../../support/wire';
import { Socket } from '../../platform/support/realtime';
import {
  collect, eventsFor, expectRecordEvent, nextSeq, recordFilter, RECORDS_STREAM, run,
  NATS_KILL_CMD, NATS_RECOVER_CMD, waitForNats, RECOVER_TIMEOUT_MS,
  pauseRelay, sql,
} from '../support/faults';

/**
 * One cleanup step on a stack that may still converge after the broker outage. A `503` wrote
 * nothing and asks for a retry (as createProfile's does), so the step is asked again until it
 * answers otherwise, within the outage's recovery bound. Gate run 46718814366 threw here and handed
 * the next suite a stack still converging.
 */
async function settled(what: string, step: () => Promise<ApiResult>): Promise<ApiResult> {
  const deadline = Date.now() + RECOVER_TIMEOUT_MS;
  for (;;) {
    const answer = await step();
    if (answer.status !== 503) return answer;
    if (Date.now() > deadline) throw new Error(`${what}: still 503 after ${RECOVER_TIMEOUT_MS} ms: ${show(answer)}`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

test('P2.14 paired replicas refuse observed loss before revoke and never leak the queued record after resync', forSlice('p2/14'), async ({ playwright, request }, info) => {
  const bases = (process.env.AUTHZ_REPLICA_URLS ?? '').split(',').filter(Boolean);
  expect(process.env.ALLOW_MUTATION, 'disposable-stack mutation consent').toBe('1');
  expect(bases, 'runtime-faults.sh provides two explicitly paired paths').toHaveLength(2);
  expect((process.env.AUTHZ_CORE_CONTAINERS ?? '').split(' ').filter(Boolean).length).toBeGreaterThanOrEqual(2);
  expect(NATS_KILL_CMD).not.toBeNull();
  expect(NATS_RECOVER_CMD).not.toBeNull();
  const graph: unknown = JSON.parse(process.env.AUTHZ_RUNTIME_GRAPH ?? 'null');
  expect(isRecord(graph) && Array.isArray(graph.nodes) && Array.isArray(graph.paths) && graph.paths.length === 2).toBe(true);
  await info.attach('verified-runtime-graph', { body: Buffer.from(JSON.stringify(graph)), contentType: 'application/json' });
  const data = await createCollection(request, ['title']);
  const profile = await createProfile(request);
  const sockets: Socket[] = [];
  let userId: string | undefined;
  let brokerStopped = false;
  let release: (() => Promise<void>) | undefined;
  try {
    await grantSystem(request, profile, 'API_ACCESS');
    const grant = await grantObject(request, profile, data.id, { canCreate: true, canRead: true });
    const user = await userOn(playwright, request, profile, 'P2/14 runtime fault caller');
    userId = user.userId;
    const clients: Client[] = bases.map((base, index) => ({ ...user.client, base, label: `paired edge/core${index + 1}` }));
    for (const client of clients) {
      await eventually('both paired paths observe the initial read grant', async () => {
        const answer = await call(request, client, 'GET', `/api/${data.name}`);
        expect([200, 403, 503], show(answer)).toContain(answer.status);
        return answer.status === 200 ? answer : null;
      });
      sockets.push(await Socket.subscribed(client.base, client.token!, data.name));
    }
    const start = await nextSeq(RECORDS_STREAM);
    release = await pauseRelay();
    // This is a real authorized production write with NATS/config healthy. SQL is used only
    // to observe its queue row and later inject a notification gap, never to fabricate an event.
    const created = await post(request, clients[0], data.name, { title: 'Committed before observed transport loss' });
    expect(created.status, show(created)).toBe(201);
    const recordId = resourceOf(created).id;
    const storedRecordId = storedId(data.idPrefix, recordId);
    // Resolve the actual tenant binding from its owned metadata, independent of JWT naming.
    const rows = await sql("SELECT tenant_id::text FROM collection WHERE id = :'collection'::uuid", { collection: storedId('col', data.id) });
    expect(rows).toHaveLength(1);
    const tenantId = rows[0];
    const queued = await sql("SELECT count(*) FROM outbox WHERE tenant_id = :'tenant'::uuid AND convert_from(payload, 'UTF8')::jsonb->'payload'->>'recordId' = :'record'", { tenant: tenantId, record: storedRecordId });
    expect(queued, 'the committed API write owns one production outbox event while relay is paused').toEqual(['1']);
    await run(NATS_KILL_CMD!);
    brokerStopped = true;
    for (const client of clients) {
      await eventually('each paired path observes loss before revocation', async () => {
        const answer = await call(request, client, 'GET', `/api/${data.name}/${recordId}`);
        expect([200, 403, 503], show(answer)).toContain(answer.status);
        return answer.status === 200 ? null : answer;
      });
    }
    // Deliberate missing-notification fixture: SQL changes the real input and revision in
    // one transaction while every follower is disconnected. No artificial outbox event is
    // inserted; successful resynchronization must read the authoritative snapshot.
    const revoked = await sql("BEGIN; WITH removed AS (DELETE FROM profile_object_permission WHERE tenant_id = :'tenant'::uuid AND id = :'grant'::uuid RETURNING 1) SELECT count(*) FROM removed; UPDATE authz_revision SET revision = revision +1, last_xid = pg_current_xact_id(), updated_at = now() WHERE tenant_id = :'tenant'::uuid RETURNING revision; COMMIT;", { tenant: tenantId, grant: storedId('pop', grant) });
    expect(revoked[0]).toBe('1');
    expect(Number(revoked[1])).toBeGreaterThan(0);
    for (const client of clients) {
      const answer = await call(request, client, 'GET', `/api/${data.name}/${recordId}`);
      expect([403, 503], show(answer)).toContain(answer.status);
    }
    await release(); release = undefined;
    await run(NATS_RECOVER_CMD!); brokerStopped = false;
    await waitForNats(RECORDS_STREAM, RECOVER_TIMEOUT_MS);
    for (const client of clients) {
      await eventually('recovery reads the committed revoke without a notification', async () => {
        const answer = await call(request, client, 'GET', `/api/${data.name}/${recordId}`);
        expect([403, 503], 'recovery may remain closed but may never serve the revoked record').toContain(answer.status);
        const errors = Array.isArray(answer.body.errors) ? answer.body.errors : [];
        const denial = errors[0];
        const fromCurrentCore = isRecord(denial) && denial.detail === `Insufficient permissions for read on ${data.name}`;
        return answer.status === 403 && fromCurrentCore ? answer : null;
      });
      // A fresh handshake must also deny collection subscription after recovery.
      const socket = await Socket.open(client.base, client.token!);
      sockets.push(socket);
      const answer = await socket.subscribeReply(data.name);
      expect(answer.type).toBe('error');
      expect(answer.code).toBe('FORBIDDEN');
    }
    const published = await collect(RECORDS_STREAM, recordFilter(data.name), start, { expected: 1 });
    const own = eventsFor(published, storedRecordId);
    expect(own, 'the actual API write survives the relay pause and broker outage').toHaveLength(1);
    expectRecordEvent(own[0], tenantId, data.name);
    const observers: Socket[] = [];
    try {
      for (const base of bases) observers.push(await Socket.subscribed(base, admin.token!, data.name));
      const barrier = await post(request, admin, data.name, { title: 'Later authorized realtime barrier' });
      expect(barrier.status, show(barrier)).toBe(201);
      const barrierId = resourceOf(barrier).id;
      for (const observer of observers) {
        await observer.next('each Core consumes beyond the queued production event',
          (message) => message.type === 'record.changed' && message.recordId === barrierId);
      }
      // Existing realtime suite's negative observation window, after a later positive
      // event on both Core consumers; this is not a propagation retry or fixture sleep.
      await new Promise((resolve) => setTimeout(resolve, 1500));
    } finally { for (const observer of observers) observer.close(); }
    for (const socket of sockets) {
      expect(socket.received((message) => message.type === 'record.changed' && message.recordId === recordId),
        'the queued production event cannot cross an invalidated or revoked socket scope').toHaveLength(0);
    }
    const positive = await call(request, admin, 'GET', `/api/${data.name}/${recordId}`);
    expect(positive.status, show(positive)).toBe(200);
  } finally {
    const cleanup = await Promise.allSettled([
      release ? release() : Promise.resolve(),
      brokerStopped ? run(NATS_RECOVER_CMD!) : Promise.resolve(),
    ]);
    for (const socket of sockets) socket.close();
    for (const result of cleanup) expect(result.status, 'relay locks release and NATS recovery cleanup').toBe('fulfilled');
    if (userId) {
      const id = userId;
      const minimum = await settled('the Minimum Access profile', () =>
        call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Minimum Access')}`));
      const rows = resourcesOf(minimum);
      expect(rows, `one profile named Minimum Access: ${show(minimum)}`).toHaveLength(1);
      await settled('moving the caller to Minimum Access', () => moveUser(request, id, rows[0].id));
      await settled('deactivating the caller', () => deactivateUser(request, id));
    }
    await settled('removing the profile', () => remove(request, admin, 'profiles', profile));
    await settled('deleting the collection', () => deleteCollection(request, data.id));
    // The next suite starts on a converged stack: each paired path serves the admin again.
    for (const base of bases) {
      const served = await settled(`${base} serves the admin again`, () => call(request, { ...admin, base }, 'GET', '/api/profiles?page[size]=1'));
      expect(served.status, show(served)).toBe(200);
    }
  }
});
