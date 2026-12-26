/** Draft production progress contract. GET observes committed work; it cannot advance it. */
import assert from 'node:assert/strict';
import type { APIRequestContext, APIResponse } from '@playwright/test';
import { storedId } from '../../support/wire';
import { isRecord, issuerOf, reach, type ApiClient } from './identity';
import type { AutoInviteObservation } from './invitation-fixtures';

interface CreatedUserWork {
  id: string;
  identityWorkId?: string;
  identityWorkGeneration?: string;
}
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
type Decision = 'SUPPRESSED_AUTO_DISABLED' | 'SUPPRESSED_INELIGIBLE' | 'INTENT_COMMITTED';

async function awaitCreationDecision(
  request: APIRequestContext, api: ApiClient, user: CreatedUserWork,
  decision: Decision, tenantId?: string,
): Promise<Record<string, unknown>> {
  assert.ok(user.identityWorkId && UUID.test(user.identityWorkId), 'create response must supply committed work identity');
  assert.ok(user.identityWorkGeneration, 'create response must supply its authoritative subject generation');
  // P2/17's work projection is explicitly a stored-UUID boundary. Public users, tenants
  // and setting-values use typed IDs under P10/09.
  const storedUserId = storedId('usr', user.id);
  const storedTenantId = tenantId === undefined ? undefined : storedId('tnt', tenantId);
  const issuer = issuerOf(api);
  const deadline = Date.now() + 60_000;
  let revision = -1;
  while (Date.now() < deadline) {
    const response: APIResponse = await request.get(reach(`${issuer}/user-delivery-work/${user.identityWorkId}${storedTenantId === undefined ? '' : `?tenantId=${encodeURIComponent(storedTenantId)}`}`, issuer), {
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
      assert.ok(attrs.userId === storedUserId, 'work belongs to the created user');
      assert.ok(typeof attrs.tenantId === 'string' && UUID.test(attrs.tenantId), 'work names its bound target tenant');
      if (storedTenantId !== undefined) assert.ok(attrs.tenantId === storedTenantId, 'work belongs to the expected target tenant');
      assert.ok(attrs.expectedGeneration === user.identityWorkGeneration, 'work is bound to this creation generation');
      assert.ok(typeof attrs.revision === 'number' && Number.isSafeInteger(attrs.revision) && attrs.revision >= revision && attrs.revision >= 0,
        'work revision is a nonnegative safe monotonic integer');
      revision = attrs.revision;
      if (attrs.decision !== 'PENDING') {
        assert.equal(attrs.decision, decision, 'this canonical source work commits the required branch');
        assert.ok(attrs.decidedGeneration === user.identityWorkGeneration, 'decision belongs to the current creation generation');
        if (decision === 'INTENT_COMMITTED') {
          assert.ok(typeof attrs.intentId === 'string' && UUID.test(attrs.intentId), 'accepted work names its committed intent');
          assert.ok(['PENDING', 'RETRYING', 'ACCEPTED'].includes(String(attrs.deliveryState)), 'allowed work has not been canceled or expired');
          if (attrs.deliveryState === 'ACCEPTED') {
            assert.ok(typeof attrs.messageId === 'string' && UUID.test(attrs.messageId), 'acceptance names its durable Notify message');
            return attrs;
          }
        } else {
          assert.ok(attrs.intentId === undefined && attrs.messageId === undefined && attrs.deliveryState === undefined,
            'suppressed work cannot claim a mail intent or acceptance');
          return attrs;
        }
      }
    }
    await new Promise(resolve => setTimeout(resolve, Math.min(250, Math.max(0, deadline - Date.now()))));
  }
  throw new Error('creation work did not commit the required decision within the fixed deadline');
}

export async function awaitSuppressedCreation(
  request: APIRequestContext, api: ApiClient, user: CreatedUserWork, setting: AutoInviteObservation,
): Promise<void> {
  const attrs = await awaitCreationDecision(request, api, user, 'SUPPRESSED_AUTO_DISABLED');
  assert.ok(isRecord(attrs.autoInviteSetting), 'decision records its actual policy observation');
  const observed = attrs.autoInviteSetting;
  assert.ok(observed.id === storedId('sva', setting.id) && observed.etag === setting.etag && observed.value === false && observed.scope === 'tenant',
    'decision uses the exact committed false tenant override, not a stale cached value');
}

export async function awaitPatSuppressedCreation(
  request: APIRequestContext, observer: ApiClient, user: CreatedUserWork, tenantId: string,
): Promise<void> {
  const attrs = await awaitCreationDecision(request, observer, user, 'SUPPRESSED_INELIGIBLE', tenantId);
  assert.equal(attrs.reason, 'PAT_ORIGIN', 'verified PAT creation cannot indirectly issue a credential');
}

export async function awaitCommittedCreation(
  request: APIRequestContext, observer: ApiClient, user: CreatedUserWork, tenantId: string,
): Promise<{ intentId: string; messageId: string }> {
  const attrs = await awaitCreationDecision(request, observer, user, 'INTENT_COMMITTED', tenantId);
  return { intentId: attrs.intentId as string, messageId: attrs.messageId as string };
}
