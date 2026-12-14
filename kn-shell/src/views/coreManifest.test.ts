/** The manifest the shell gives the shared core (kn-dev spec p2/46 R36, p2/44 R29). */
import { describe, expect, it } from 'vitest';
import { coreManifest } from './CoreRuntimeProvider.tsx';

const permissions = {
  systemPermissions: { API_ACCESS: true },
  objectPermissions: { tasks: { canRead: true, canCreate: false, canEdit: false, canDelete: false } },
  fieldPermissions: {},
};

// The web host offers module direct actions and flow.launch (spec p3/12 C13, p6/06 C15).
const adapters = { module: true, flow: ['flow.launch'] };

describe('coreManifest', () => {
  it("adds the caller's settings, permissions and the host's adapters to a served manifest", () => {
    const served = {
      data: { type: 'ui-manifests', id: 'u', attributes: { version: 'v' }, relationships: {} },
      included: [],
    };
    const made = coreManifest(served, { 'ui.manifest.recheck-seconds': 30 }, permissions, 'u-1') as typeof served & {
      data: { attributes: Record<string, unknown> };
    };
    expect(made.data.attributes).toEqual({
      version: 'v',
      settings: { 'ui.manifest.recheck-seconds': 30 },
      principal: { id: 'u-1', permissions },
      adapters,
    });
    expect(made.included).toEqual([]);
  });

  it('adds them to a flat manifest and to none at all; a guest has no id', () => {
    expect(coreManifest({ routes: [] }, {}, permissions, 'u-1')).toEqual({
      routes: [],
      settings: {},
      principal: { id: 'u-1', permissions },
      adapters,
    });
    expect(coreManifest(undefined, {}, permissions, null)).toEqual({
      settings: {},
      principal: { permissions },
      adapters,
    });
  });

  it('hands the core the binding node as principal.orgNode, and omits it when absent (kn-dev spec p9/13 R5)', () => {
    const node = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701';
    expect(coreManifest({}, {}, permissions, 'u-1', node)).toEqual({
      settings: {},
      principal: { id: 'u-1', orgNode: node, permissions },
      adapters,
    });
    expect(coreManifest({}, {}, permissions, 'u-1', null)).toEqual({
      settings: {},
      principal: { id: 'u-1', permissions },
      adapters,
    });
  });
});
