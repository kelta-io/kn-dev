/**
 * P8.23 R22: kn-notify's email-message log filters on the platform's record id grammar
 * (specs/p8/23-record-page-work-surface.md → D). `filter[record]` and `filter[flowRun]` take a wire
 * id (`<prefix>_<22 characters>`) or a UUID; a malformed value is `400`, not a failed activity feed.
 */
import { expect, test } from '@playwright/test';
import { call, tenantA } from '../../support/collections';
import { forSlice } from '../../support/slices';

const WIRE = 'abi_0000000000000000000000';

test.describe('P8.23 email log record filter', forSlice('p8/23'), () => {
  for (const filter of ['filter[record]', 'filter[flowRun]']) {
    test(`${filter} takes a prefixed id and a UUID, and refuses the rest`, async ({ request }) => {
      const type = filter === 'filter[record]' ? '&filter[recordType]=accounts' : '';
      const wire = await call(request, tenantA, 'GET', `/api/notify/email-messages?${filter}=${WIRE}${type}`);
      expect(wire.status, JSON.stringify(wire.body)).not.toBe(400);
      const bare = await call(request, tenantA, 'GET', `/api/notify/email-messages?${filter}=0197a4c8-1111-7000-8000-000000000001${type}`); // internal: kn-notify still stores bare UUIDs (p10/09 status)
      expect(bare.status, JSON.stringify(bare.body)).not.toBe(400);
      for (const bad of ['not-an-id', 'abi_short', '00000000-0000-0000-0000-000000000000']) { // internal: the nil UUID is refused
        const refused = await call(request, tenantA, 'GET', `/api/notify/email-messages?${filter}=${bad}${type}`);
        expect(refused.status, bad).toBe(400);
      }
    });
  }
});
