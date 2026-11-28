import { DARK, LIGHT } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { readUiManifest } from './loads.ts';

const manifest = (theme: unknown, included: unknown[] = []) => ({
  data: {
    type: 'ui-manifests',
    id: 'u1',
    attributes: { version: 'v1' },
    relationships: {
      routes: { data: [] },
      setupCategories: { data: [] },
      menus: { data: [] },
      favorites: { data: null },
      slotAssignments: { data: [] },
      theme: { data: theme },
    },
  },
  included,
});

const attributes = {
  name: 'brand',
  tokens: { light: LIGHT, dark: DARK },
  logo: { light: 'https://images.example.com/logo.png' },
  density: 'normal',
  defaultMode: 'light',
};

describe('boot/loads › the manifest theme (kn-dev spec p2/23)', () => {
  it('reads the to-one theme from included', () => {
    const doc = manifest({ type: 'ui-themes', id: 't1' }, [{ type: 'ui-themes', id: 't1', attributes }]);
    expect(readUiManifest(doc).theme).toEqual({
      name: 'brand',
      tokens: { light: LIGHT, dark: DARK },
      logo: { light: 'https://images.example.com/logo.png', dark: 'https://images.example.com/logo.png' },
      density: 'normal',
      defaultMode: 'light',
      scale: null,
      chart: null,
    });
  });

  it('null, a missing resource or a malformed one is the built-in theme', () => {
    expect(readUiManifest(manifest(null)).theme).toBeNull();
    expect(readUiManifest(manifest({ type: 'ui-themes', id: 't1' })).theme).toBeNull();
    const bad = { ...attributes, tokens: { light: { bg: '#fff' }, dark: DARK } };
    expect(
      readUiManifest(manifest({ type: 'ui-themes', id: 't1' }, [{ type: 'ui-themes', id: 't1', attributes: bad }]))
        .theme,
    ).toBeNull();
    // A manifest from before the relationship existed.
    expect(readUiManifest({ data: { relationships: {} } }).theme).toBeNull();
  });

  it("reads isolatedModules' included resources in its order, unread (kn-dev spec p4/14 C9)", () => {
    const a = { type: 'ui-isolated-modules', id: 'a', attributes: { moduleId: 'acc-a' } };
    const b = { type: 'ui-isolated-modules', id: 'b', attributes: { moduleId: 'acc-b' } };
    const doc = {
      data: {
        relationships: {
          isolatedModules: {
            data: [
              { type: 'ui-isolated-modules', id: 'b' },
              { type: 'ui-isolated-modules', id: 'a' },
            ],
          },
        },
      },
      included: [a, b, { type: 'ui-module-bundles', id: 'a', attributes: {} }],
    };
    expect(readUiManifest(doc).isolatedModules).toEqual([b, a]);
    expect(readUiManifest({ data: { relationships: {} } }).isolatedModules).toEqual([]);
  });

  it("reads moduleBundles' included resources in its order, unread (kn-dev spec p4/08 C7)", () => {
    const a = { type: 'ui-module-bundles', id: 'a', attributes: { moduleId: 'acc-a' } };
    const b = { type: 'ui-module-bundles', id: 'b', attributes: { moduleId: 'acc-b' } };
    const doc = {
      data: {
        relationships: {
          moduleBundles: {
            data: [
              { type: 'ui-module-bundles', id: 'b' },
              { type: 'ui-module-bundles', id: 'a' },
            ],
          },
        },
      },
      included: [a, b],
    };
    expect(readUiManifest(doc).moduleBundles).toEqual([b, a]);
    expect(readUiManifest({ data: { relationships: {} } }).moduleBundles).toEqual([]);
  });
});
