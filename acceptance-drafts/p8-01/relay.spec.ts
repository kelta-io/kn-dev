// Draft: spec p8/01 R33-R35. Not run (README.md). `natsSeen` reads the stream through the
// published NATS port; a hostile DBA writes the rows.
import { expect, test } from '@playwright/test';
import { asTenantDba, env } from './support';

const forge = (subject: string, id = 'gen_random_uuid()') =>
  asTenantDba(`INSERT INTO kn_data.outbox (partition, id, tenant_id, kind, headers, payload)
    SELECT 0, ${id}, tenant_id, '${subject}', '{"X-Tenant-Id":"${env('SECOND_TENANT_ID')}"}', '\\x7b7d'
    FROM kn_data.instance RETURNING id`);

const deadReason = (id: string) =>
  asTenantDba(`SELECT reason FROM kn_data.outbox_dead WHERE id = '${id}'`);

test.describe('forged rows', () => {
  for (const [name, subject] of [
    ['a config event', `kn.config.tenants.changed.${env('SECOND_TENANT_ID')}`],
    ['another tenant\'s record event', `kelta.record.changed.${env('SECOND_TENANT_ID')}.widgets`],
    ['a subject with extra tokens', `kelta.record.changed.${env('TENANT_ID')}.widgets.extra`],
    ['a system collection', `kelta.record.changed.${env('TENANT_ID')}.users`],
    ['a revocation', `$KV.KN_REVOCATIONS.j.${env('SECOND_TENANT_ID')}`],
  ] as const) {
    test(`${name} is never published`, async () => {
      const id = forge(subject);
      await expect.poll(() => deadReason(id), { timeout: 30_000 }).not.toBe('');
    });
  }

  test('the tenant header comes from the registry, not the row', async () => {
    forge(`kelta.record.changed.${env('TENANT_ID')}.widgets`);
    const { natsSeen } = await import('./nats');
    const message = await natsSeen(`kelta.record.changed.${env('TENANT_ID')}.widgets`);
    expect(message.headers['X-Tenant-Id']).toBe(env('TENANT_ID'));
  });

  test('a message id is scoped to the tenant', async () => {
    const id = forge(`kelta.record.changed.${env('TENANT_ID')}.widgets`);
    const { natsSeen } = await import('./nats');
    const message = await natsSeen(`kelta.record.changed.${env('TENANT_ID')}.widgets`);
    expect(message.headers['Nats-Msg-Id']).toBe(`${env('TENANT_ID')}:${id}`);
  });
});
