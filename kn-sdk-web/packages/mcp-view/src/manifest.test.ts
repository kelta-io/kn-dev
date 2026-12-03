/** The View's synthetic manifest (kn-dev spec p8/08 R10). */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { clientSettingDefaults, permissionMaps, viewManifest } from './manifest.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const core = JSON.parse(
  readFileSync(path.resolve(here, '../../../../kn-protocol/packages/core/platform/setting-definitions.json'), 'utf8'),
) as { records: { key: string; default?: unknown; exposure?: string }[] };

const MAPS = {
  systemPermissions: { VIEW_SETUP: true },
  objectPermissions: { jobs: { read: true, create: false } },
  fieldPermissions: { jobs: { secret: 'HIDDEN' } },
};

describe('the View manifest', () => {
  it('no routes, settings defaults, permissions from the result', () => {
    const settings = clientSettingDefaults([core]);
    const clientKeys = core.records.filter((record) => record.exposure === 'client').map((record) => record.key);
    expect(Object.keys(settings).sort()).toEqual([...clientKeys].sort());
    for (const record of core.records.filter((entry) => entry.exposure === 'client')) {
      expect(settings[record.key]).toEqual(record.default);
    }
    // No setting another exposure holds reaches the View.
    expect(Object.keys(settings).some((key) => !clientKeys.includes(key))).toBe(false);

    const document = { data: { type: 'principal-permissions', id: 'u1', attributes: MAPS } };
    const manifest = viewManifest(document, settings) as Record<string, unknown>;
    expect(manifest.routes).toEqual([]);
    expect(manifest.menus).toEqual([]);
    expect(manifest.slotAssignments).toEqual([]);
    expect(manifest.adapters).toEqual({});
    expect(manifest.settings).toEqual(settings);
    expect(manifest.principal).toEqual({ permissions: MAPS });
    expect(manifest).not.toHaveProperty('messages');
  });

  it('reads the attributes alone, and anything else as no permission', () => {
    expect(permissionMaps(MAPS)).toEqual(MAPS);
    const none = { systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} };
    expect(permissionMaps(null)).toEqual(none);
    expect(permissionMaps('admin')).toEqual(none);
    expect(permissionMaps({ data: { attributes: { objectPermissions: [] } } })).toEqual(none);
  });
});
