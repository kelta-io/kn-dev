/**
 * P11.01 — reports at an org node, and the permission they need (kn-dev spec
 * specs/p11/01-report-engine.md §6, K7, R26, R45). The rest of the report engine is
 * acceptance/api/tests/reports/. Environment: support/org-tree.ts and support/sign-in.ts
 * (OIDC_ISSUER, OIDC_CLIENT_ID and OIDC_REDIRECT_URI required).
 *
 * The fixture is support/reach.ts's: a record of `nodeCol` at the root, A, A1, A2 and B; the root's
 * points with `ref` at B's and A's at A2's (a record may only point at one all its readers read).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { createProfile, grantSystem } from '../support/node-admin';
import { admin, call, expectError, expectStatus, isRecord, resourceOf, RUN, sleep, type Client } from '../support/org-tree';
import { asBearer, Browser, issuer, newPerson, oidcClient, redeem, retire, SIGN_IN_WAIT, signIn, type OidcClient } from '../support/sign-in';
import { buildWorld, postRecord, recordAt, tearDown, toNode, toRecord, type World } from '../support/reach';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

test.describe('P11.01 reports at a node', forSlice('p11/01'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);
  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(300_000);
    world = await buildWorld(playwright, request, 'rep');
    const { tree, nodeCol } = world;
    const b = await recordAt(request, nodeCol, 'b', tree.b);
    const a2 = await recordAt(request, nodeCol, 'a2', tree.a2);
    await recordAt(request, nodeCol, 'a1', tree.a1);
    for (const [name, node, ref] of [['root', tree.root, b], ['a', tree.a, a2]] as const) {
      expectStatus(await postRecord(request, admin, nodeCol, name, { ...toNode(node), ...toRecord(nodeCol, ref) }), 201);
    }
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function preview(request: APIRequestContext, client: Client, definition: Json, route = 'report-previews') {
    return call(request, client, 'POST', `/api/${route}`, { data: { type: route, attributes: { definition } } });
  }

  function definitionOf(rows?: readonly Json[]): Json {
    const dataset = { key: 'd', collection: (world as World).nodeCol.name, ...(rows === undefined ? {} : { rows, totals: ['rows'] }), values: [{ key: 'n', fn: 'count' }] };
    return { schemaVersion: 1, datasets: [dataset] };
  }

  /** Each row of the one dataset as `<label> <count>`. */
  async function counts(request: APIRequestContext, client: Client, rows?: readonly Json[]): Promise<string[]> {
    const reply = await preview(request, client, definitionOf(rows));
    expectStatus(reply, 201);
    const [dataset] = resourceOf(reply).attributes.datasets as Json[];
    expect(dataset.status, JSON.stringify(dataset)).toBe('ok');
    const cells = dataset.cells as Json[][][];
    return (dataset.rows as Json[]).map((row, r) => {
      const key = (row.keys as Json[])[0];
      const name = row.kind === 'group' && isRecord(key) ? String(key.state ?? key.label ?? key.value) : String(row.kind);
      return `${name} ${String(cells[r][0][0].value)}`;
    });
  }

  test('a node user counts their part', async ({ request }) => {
    const { atA, atA1 } = world as World;
    expect(await counts(request, admin)).toEqual(['total 5']);
    expect(await counts(request, atA)).toEqual(['total 3']);
    expect(await counts(request, atA1)).toEqual(['total 1']);
    // By what a record points at: A sees A2's and "none", never a name or a count of B's.
    const pointed = [{ key: 'to', field: 'ref' }];
    expect((await counts(request, admin, pointed)).map((line) => line.split(' ').at(-1)).sort()).toEqual(['1', '1', '3', '5']);
    expect((await counts(request, atA, pointed)).map((line) => line.split(' ').at(-1)).sort()).toEqual(['1', '2', '3']);
    expect((await counts(request, atA1, pointed)).map((line) => line.split(' ').at(-1))).toEqual(['1', '1']);
  });

  test('needs CREATE_REPORTS', async ({ playwright, request }) => {
    test.setTimeout(120_000);
    const name = `Acc reports ${RUN}`;
    const profile = await createProfile(request, name);
    await grantSystem(request, profile, 'API_ACCESS');
    const person = await newPerson(playwright, request, name);
    try {
      const browser = await Browser.open(playwright);
      const { stop, flow } = await signIn(browser, oidcClient as OidcClient, person).finally(() => browser.dispose());
      const caller = asBearer((await redeem(request, stop, flow)).accessToken, 'a person with API_ACCESS alone');
      const definition = { schemaVersion: 1, datasets: [{ key: 'd', collection: 'users', values: [{ key: 'n', fn: 'count' }] }] };
      for (const route of ['report-checks', 'report-previews']) {
        expectError(await preview(request, caller, definition, route), 403, 'FORBIDDEN');
      }
      await grantSystem(request, profile, 'CREATE_REPORTS');
      const deadline = Date.now() + 30_000;
      let allowed = await preview(request, caller, definition, 'report-checks');
      while (allowed.status !== 201 && Date.now() < deadline) {
        await sleep(250);
        allowed = await preview(request, caller, definition, 'report-checks');
      }
      expectStatus(allowed, 201);
    } finally {
      await retire(request, [person.id]);
      await call(request, admin, 'DELETE', `/api/profiles/${profile}`);
    }
  });
});
