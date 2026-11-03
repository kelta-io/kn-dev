/** Draft production progress contract. GET observes committed work; it cannot advance it. */
import assert from 'node:assert/strict';
import type { APIRequestContext, APIResponse } from '@playwright/test';
import { isRecord, issuerOf, reach, type ApiClient } from './identity';
import type { AutoInviteObservation } from './invitation-fixtures';

export async function awaitSuppressedCreation(
  request: APIRequestContext,
  api: ApiClient,
  user: { id: string; identityWorkId?: string; identityWorkGeneration?: string },
  setting: AutoInviteObservation,
): Promise<void> {
  assert.ok(user.identityWorkId && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(user.identityWorkId), 'create response must supply committed work identity');
  assert.ok(user.identityWorkGeneration, 'create response must supply its authoritative subject generation');
  const issuer = issuerOf(api);
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    const response: APIResponse = await request.get(reach(`${issuer}/user-delivery-work/${user.identityWorkId}`, issuer), {
      headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json' },
      timeout: Math.max(1, Math.min(5000, deadline - Date.now())),
      maxRedirects: 0, failOnStatusCode: false,
    });
    const status: number = response.status();
    assert.ok([200, 404, 503].includes(status), 'progress read must succeed or remain explicitly pending/unavailable');
    if (status === 200) {
      assert.ok(response.headers()['cache-control']?.includes('no-store'), 'work projection must not be cached');
      const body: unknown = await response.json();
      assert.ok(isRecord(body) && isRecord(body.data), 'work response has one JSON:API resource');
      const data = body.data;
      assert.equal(data.type, 'user-delivery-work');
      assert.ok(data.id === user.identityWorkId, 'work identity matches this committed creation');
      assert.ok(isRecord(data.attributes), 'work response has attributes');
      const attrs = data.attributes;
      const allowed = new Set(['userId', 'tenantId', 'expectedGeneration', 'decidedGeneration', 'revision',
        'decision', 'reason', 'intentId', 'messageId', 'deliveryState', 'autoInviteSetting']);
      assert.ok(Object.keys(attrs).every(key => allowed.has(key)), 'work exposes only the closed safe projection');
      assert.ok(attrs.userId === user.id, 'work belongs to the created user');
      assert.ok(attrs.expectedGeneration === user.identityWorkGeneration, 'work is bound to this creation generation');
      if (attrs.decision !== 'PENDING') {
        assert.equal(attrs.decision, 'SUPPRESSED_AUTO_DISABLED', 'this source work must commit the no-send branch');
        assert.ok(attrs.decidedGeneration === user.identityWorkGeneration, 'no-send decision belongs to the current creation generation');
        assert.ok(attrs.intentId === undefined && attrs.messageId === undefined, 'suppressed work cannot claim a mail intent/acceptance');
        assert.ok(isRecord(attrs.autoInviteSetting), 'decision records its actual policy observation');
        const observed = attrs.autoInviteSetting;
        assert.ok(observed.id === setting.id && observed.etag === setting.etag && observed.value === false && observed.scope === 'tenant',
          'decision uses the exact committed false tenant override, not a stale cached value');
        return;
      }
    }
    await new Promise(resolve => setTimeout(resolve, Math.min(250, Math.max(0, deadline - Date.now()))));
  }
  throw new Error('creation work did not commit the required suppression within the fixed deadline');
}
