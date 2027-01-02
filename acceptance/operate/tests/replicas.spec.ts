/**
 * P8.44b: NATS keeps as many copies as `events.replicas` says (spec specs/p8/44-data-safety.md,
 * R19). Status: written with the spec; the setting is not built, so the cases cannot pass yet.
 */
import { expect, test } from '@playwright/test';

import { Stack, commitOf, enabled } from '../support/stack';

/** Two more servers beside the stack's own, in one cluster. */
const ARGS = (name: string) =>
  `[--jetstream, --store_dir, /data, --http_port, "8222", --server_name, ${name}, --cluster_name, operate, --cluster, "nats://0.0.0.0:6222", --routes, "nats://nats:6222,nats://nats-2:6222,nats://nats-3:6222"]`;
const IMAGE = 'nats:2.11.9-alpine@sha256:777787bbb4c7c4083ec2213b0b8b14151617610a3e0d85776bd995cd46599c73';
const CLUSTER = `services:
  nats:
    command: ${ARGS('nats')}
    depends_on: [nats-2, nats-3]
  nats-2:
    image: ${IMAGE}
    command: ${ARGS('nats-2')}
  nats-3:
    image: ${IMAGE}
    command: ${ARGS('nats-3')}
`;

interface Jsz {
  readonly account_details?: readonly { readonly stream_detail?: readonly { readonly name: string; readonly config: { readonly num_replicas: number } }[] }[];
}

/** Each stream and bucket with its copies, as this server reports them. */
function copies(stack: Stack, commit: string): Record<string, number> {
  const answer = stack.compose(commit, ['exec', '-T', 'nats', 'wget', '-q', '-O', '-', 'http://127.0.0.1:8222/jsz?streams=true&config=true']);
  const found = JSON.parse(answer.output.slice(answer.output.indexOf('{'), answer.output.lastIndexOf('}') + 1)) as Jsz;
  const streams = (found.account_details ?? []).flatMap((account) => account.stream_detail ?? []);
  return Object.fromEntries(streams.map((stream) => [stream.name, stream.config.num_replicas]));
}

async function ask(stack: Stack, replicas: number): Promise<void> {
  await stack.create('admin/setting-values', { key: 'events.replicas', scope: 'platform', value: replicas });
}

for (const clustered of [true, false]) {
  test.describe.serial(`P8.44b copies, ${clustered ? 'three servers' : 'one server'}`, () => {
    test.skip(!enabled || process.env.KN_OPERATE_REPLICAS !== '1', 'needs events.replicas (slice 44b): set KN_OPERATE=1 and KN_OPERATE_REPLICAS=1 (README.md)');

    let stack: Stack;
    let commit = '';
    test.beforeAll(async () => {
      commit = commitOf('KN_OPERATE_TO');
      stack = await Stack.create(clustered ? 'cluster' : 'single', clustered ? CLUSTER : null);
      stack.start(commit);
      await stack.signIn();
    });
    test.afterAll(() => {
      stack?.remove();
    });

    if (clustered) {
      test('every stream and bucket follows the setting, also after migrate', async () => {
        await ask(stack, 3);
        expect(stack.kn(commit, ['streams', 'sync']).status).toBe(0);
        // The server asked knows the streams it holds a copy of: with three copies, all of them.
        const synced = copies(stack, commit);
        expect(Object.keys(synced)).toContain('KV_KN_IDENTITY_SESSIONS');
        expect(new Set(Object.values(synced))).toEqual(new Set([3]));
        stack.migrate(commit);
        expect(copies(stack, commit)).toEqual(synced);
      });
    } else {
      test('too few servers changes nothing', async () => {
        const before = copies(stack, commit);
        await ask(stack, 3);
        const ran = stack.kn(commit, ['streams', 'sync']);
        expect(ran.status).toBe(1);
        expect(ran.output).toContain('events.replicas');
        expect(copies(stack, commit)).toEqual(before);
      });
    }
  });
}
