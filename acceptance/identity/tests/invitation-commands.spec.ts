/** P2/17 proposed identity commands. Extractor cases, not implementation/pass evidence.
 * Spec: specs/p2/17-invites-admin-reset.md. No token or mail URL is attached to reports. */
import { expect, test, type APIResponse } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { wire } from '../../support/wire';
import {
  adminForMutation, issuerOf, reach, isRecord, type ApiClient,
} from '../support/identity';
import { forSlice } from '../support/slices';

async function readResponse(response: APIResponse) {
  const value: unknown = await response.json();
  expect(isRecord(value), 'command response is a JSON:API object').toBe(true);
  return { status: response.status(), json: isRecord(value) ? value : {} };
}

const commands = ['user-invitations', 'admin-password-resets'] as const;

test.describe('P2.17 invitation and admin-reset command boundaries', forSlice('p2/17'), () => {
  for (const command of commands) {
    test(`${command}: anonymous callers are refused before target lookup`, async ({ request }) => {
      const administrator = adminForMutation();
      const issuer = issuerOf(administrator);
      const response = await request.post(reach(`${issuer}/${command}`, issuer), {
        headers: { Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
        data: { data: { type: command, attributes: { userId: wire('usr', randomUUID()) } } },
        failOnStatusCode: false, maxRedirects: 0,
      });
      const answer = await readResponse(response);
      expect(answer.status, 'anonymous command must not disclose target eligibility').toBe(401);
      expect(answer.json.data === undefined, 'denial must not contain a command result').toBe(true);
      const errors = Array.isArray(answer.json.errors) ? answer.json.errors.filter(isRecord) : [];
      expect(errors.map(error => error.code)).toContain('UNAUTHORIZED');
    });

    test(`${command}: authorized unknown target is 404 and never returns a link`, async ({ request }) => {
      const administrator: ApiClient = adminForMutation();
      const issuer = issuerOf(administrator);
      const response = await request.post(reach(`${issuer}/${command}`, issuer), {
        headers: {
          Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json',
          Authorization: `Bearer ${administrator.token}`,
        },
        data: { data: { type: command, attributes: { userId: wire('usr', randomUUID()) } } },
        failOnStatusCode: false, maxRedirects: 0,
      });
      const answer = await readResponse(response);
      expect(answer.status, 'a permitted missing target is not a successful queued action').toBe(404);
      expect(answer.json.data === undefined, 'no delivery intent for missing user').toBe(true);
      const errors = Array.isArray(answer.json.errors) ? answer.json.errors.filter(isRecord) : [];
      expect(errors.map(error => error.code)).toContain('NOT_FOUND');
      const malformed = await request.post(reach(`${issuer}/${command}`, issuer), {
        headers: {
          Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json',
          Authorization: `Bearer ${administrator.token}`,
        },
        data: { data: { type: command, attributes: { userId: randomUUID() } } },
        failOnStatusCode: false, maxRedirects: 0,
      });
      const invalid = await readResponse(malformed);
      expect(invalid.status, 'a malformed public user id is refused').toBe(400);
      expect(invalid.json.data === undefined).toBe(true);
      const invalidErrors = Array.isArray(invalid.json.errors) ? invalid.json.errors.filter(isRecord) : [];
      expect(invalidErrors).toEqual(expect.arrayContaining([expect.objectContaining({
        code: 'INVALID_ID', source: { pointer: '/data/attributes/userId' },
      })]));
      // Compare names/types only: a broken implementation must not print a secret in failure output.
      for (const key of ['url', 'token', 'actionUrl', 'variables']) {
        expect(typeof answer.json[key], `response must omit ${key}`).toBe('undefined');
      }
    });
  }
});
