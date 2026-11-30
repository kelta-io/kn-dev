/** The manifest the shell gives the shared core (kn-dev spec p2/46 R36, p2/44 R29). */
import { describe, expect, it } from 'vitest';
import { coreManifest } from './CoreRuntimeProvider.tsx';

const permissions = {
  systemPermissions: { API_ACCESS: true },
  objectPermissions: { tasks: { canRead: true, canCreate: false, canEdit: false, canDelete: false } },
  fieldPermissions: {},
};

describe('coreManifest', () => {
  it("adds the caller's settings and permissions to a served manifest", () => {
    const served = {
      data: { type: 'ui-manifests', id: 'u', attributes: { version: 'v' }, relationships: {} },
      included: [],
    };
    const made = coreManifest(served, { 'ui.manifest.recheck-seconds': 30 }, permissions) as typeof served & {
      data: { attributes: Record<string, unknown> };
    };
    expect(made.data.attributes).toEqual({
      version: 'v',
      settings: { 'ui.manifest.recheck-seconds': 30 },
      principal: { permissions },
    });
    expect(made.included).toEqual([]);
  });

  it('adds them to a flat manifest and to none at all', () => {
    expect(coreManifest({ routes: [] }, {}, permissions)).toEqual({
      routes: [],
      settings: {},
      principal: { permissions },
    });
    expect(coreManifest(undefined, {}, permissions)).toEqual({ settings: {}, principal: { permissions } });
  });
});
