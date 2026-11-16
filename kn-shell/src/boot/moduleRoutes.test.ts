// The manifest's `moduleRoutes` (kn-dev spec p4/12 C34): the shell hands `kn.module-route-button`
// only entries it has checked, and a document without the member is no routes.
import { describe, expect, it } from 'vitest';
import { moduleRoutesOf, readUiManifest } from './loads.ts';

const CHECKOUT = {
  module: 'acc-billing',
  key: 'checkout-sessions',
  path: '/checkout-sessions',
  methods: ['POST'],
  answer: { kind: 'redirect', hosts: ['pay.example.com'] },
};

describe('boot/loads › the manifest module routes (kn-dev spec p4/12 C34)', () => {
  it('reads the attribute, and a document without it is no routes', () => {
    const doc = (moduleRoutes: unknown) => ({
      data: {
        attributes: { version: 'v1', ...(moduleRoutes === undefined ? {} : { moduleRoutes }) },
        relationships: {},
      },
    });
    expect(
      readUiManifest(doc([CHECKOUT, { module: 'acc-billing', key: 'root', path: '/', methods: ['GET', 'POST'] }]))
        .moduleRoutes,
    ).toEqual([CHECKOUT, { module: 'acc-billing', key: 'root', path: '/', methods: ['GET', 'POST'] }]);
    expect(readUiManifest(doc(undefined)).moduleRoutes).toEqual([]);
    expect(readUiManifest(doc('routes')).moduleRoutes).toEqual([]);
  });

  it('drops a malformed entry and keeps the rest', () => {
    const bad: unknown[] = [
      null,
      'checkout',
      { ...CHECKOUT, module: 'Acc' },
      { ...CHECKOUT, key: 'Checkout' },
      { ...CHECKOUT, path: 'checkout-sessions' },
      { ...CHECKOUT, methods: [] },
      { ...CHECKOUT, methods: ['POST', 'OPTIONS'] },
      { ...CHECKOUT, answer: { kind: 'other', hosts: ['pay.example.com'] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: [] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: ['pay.example.com:8443'] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: ['*.example.com'] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: ['192.0.2.1'] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: ['Pay.Example.com'] } },
      { ...CHECKOUT, answer: { kind: 'redirect', hosts: Array.from({ length: 9 }, (_, n) => `h${n}.example.com`) } },
      { ...CHECKOUT, answer: null },
    ];
    expect(moduleRoutesOf([...bad, CHECKOUT])).toEqual([CHECKOUT]);
  });
});
