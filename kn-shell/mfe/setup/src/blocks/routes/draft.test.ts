import { describe, expect, it } from 'vitest';
import { fieldErrors, routeAttributes, routeDraft, routeName } from './draft.ts';

describe('route form draft', () => {
  it('a new row is an enabled app view route', () => {
    const draft = routeDraft({});
    expect(draft).toMatchObject({ area: 'app', chrome: 'app', kind: 'view', enabled: true, newTab: true });
  });

  it('a row round-trips, its params kept', () => {
    const attributes = {
      path: '/a/:id',
      title: 'A',
      area: 'app',
      chrome: 'none',
      target: { kind: 'component', ref: 'kn.record-detail', params: { id: { $route: 'id' } } },
      permissions: ['VIEW_SETUP', 'API_ACCESS'],
      enabled: false,
    };
    expect(routeAttributes(routeDraft(attributes))).toEqual(attributes);
  });

  it('an external target has a url and no ref', () => {
    const draft = routeDraft({ target: { kind: 'external', url: 'https://example.com', newTab: false } });
    expect(routeAttributes(draft).target).toEqual({ kind: 'external', url: 'https://example.com', newTab: false });
  });

  it('a redirect has no params', () => {
    const draft = routeDraft({ target: { kind: 'redirect', ref: 'core.app' } });
    expect(routeAttributes(draft).target).toEqual({ kind: 'redirect', ref: 'core.app' });
  });

  it("a new name passes the row's grammar whatever the path", () => {
    const grammar = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
    for (const path of ['/', '/2024/Sales', '/a/:id/edit', `/${'x'.repeat(200)}`]) {
      const name = routeName(path, '0a1b2c3d');
      expect(name).toMatch(grammar);
      expect(name.length).toBeLessThanOrEqual(100);
    }
  });

  it('a refusal maps to its attributes, the first of each', () => {
    const error = {
      errors: [
        { detail: 'Taken', source: { pointer: '/data/attributes/path' } },
        { detail: 'Second', source: { pointer: '/data/attributes/path' } },
        { title: 'Bad url', source: { pointer: '/data/attributes/target/url' } },
        { detail: 'No pointer' },
      ],
    };
    expect(fieldErrors(error)).toEqual({ path: 'Taken', target: 'Bad url' });
    expect(fieldErrors(new Error('network'))).toEqual({});
  });
});
