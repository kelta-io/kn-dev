// Isolated refs (kn-dev spec p4/14 C10, Annex D IL1–IL6): each check refuses a ref, the refs are
// replaced at a re-read, and a module id in both members refuses both.
import { describe, expect, it, vi } from 'vitest';
import { createIsolatedRefs, type IsolatedRefContext, partitionRefs, readIsolatedRef } from './refs.ts';

const HEX = 'a'.repeat(64);
const ISOLATED_ORIGIN = 'https://kelta-modules.example';
const CONTEXT: IsolatedRefContext = {
  origin: 'https://app.example',
  issuerOrigin: 'https://auth.app.example',
  slug: 'acme',
  firstParty: new Set(['kn.section', 'core.records.list']),
};

const CONTRACT = {
  version: '1.0.0',
  props: { type: 'object', additionalProperties: false, properties: { label: { type: 'string' } } },
  slots: [],
  events: ['selected'],
};

function isolatedResource(over: Record<string, unknown> = {}, id = '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c') {
  return {
    type: 'ui-isolated-modules',
    id,
    attributes: {
      moduleId: 'acc-example',
      version: '1.0.0',
      name: 'Example',
      frames: `${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${HEX}/frames/`,
      exposes: { 'acc-example.chart': { kind: 'block', contract: CONTRACT } },
      ...over,
    },
  };
}

const refused = (over: Record<string, unknown>, context = CONTEXT) =>
  'refused' in readIsolatedRef(isolatedResource(over), context)
    ? (readIsolatedRef(isolatedResource(over), context) as { refused: string }).refused
    : null;

describe('isolated refs', () => {
  it('accepts a ref that passes IL1–IL5', () => {
    const read = readIsolatedRef(isolatedResource(), CONTEXT);
    expect(read).toEqual({
      ref: {
        id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c',
        moduleId: 'acc-example',
        version: '1.0.0',
        name: 'Example',
        frames: `${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${HEX}/frames/`,
        exposes: { 'acc-example.chart': { kind: 'block', contract: CONTRACT } },
      },
    });
  });

  it('IL1: a module id off the grammar or reserved', () => {
    expect(refused({ moduleId: 'Acc' })).toBe('IL1');
    expect(refused({ moduleId: 'kn' })).toBe('IL1');
    expect(refused({ moduleId: 'shell' })).toBe('IL1');
    expect(refused({ moduleId: 7 })).toBe('IL1');
  });

  it("IL2: the frames URL is on its own origin, https or loopback http, at exactly this slug's frames path", () => {
    const frames = (value: string) => refused({ frames: value });
    expect(frames(`${CONTEXT.origin}/acme/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`${CONTEXT.issuerOrigin}/acme/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`http://kelta-modules.example/acme/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/other/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/acme/module-ui/other-module/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${'A'.repeat(64)}/frames/`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${HEX}/frames`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${HEX}/frames/?x=1`)).toBe('IL2');
    expect(frames(`${ISOLATED_ORIGIN}/acme/module-ui/acc-example/${HEX}/frames/#x`)).toBe('IL2');
    expect(frames(`https://user@kelta-modules.example/acme/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`/acme/module-ui/acc-example/${HEX}/frames/`)).toBe('IL2');
    expect(frames(`javascript:alert(1)`)).toBe('IL2');
    expect(frames(`http://module-ui.localhost:8080/acme/module-ui/acc-example/${HEX}/frames/`)).toBeNull();
  });

  it("IL3: every key is the module's and a component key, every kind is block", () => {
    expect(refused({ exposes: { 'other.chart': { kind: 'block', contract: CONTRACT } } })).toBe('IL3');
    expect(refused({ exposes: { 'acc-example': { kind: 'block', contract: CONTRACT } } })).toBe('IL3');
    expect(refused({ exposes: { 'acc-example.Chart': { kind: 'block', contract: CONTRACT } } })).toBe('IL3');
    expect(refused({ exposes: { 'acc-example.resend': { kind: 'action', contract: null } } })).toBe('IL3');
    expect(refused({ exposes: [] })).toBe('IL3');
  });

  it('IL4: every contract has slots: []', () => {
    expect(
      refused({
        exposes: {
          'acc-example.chart': { kind: 'block', contract: { ...CONTRACT, slots: [{ name: 'body', multiple: true }] } },
        },
      }),
    ).toBe('IL4');
  });

  it("IL5: no key of the shell's registry, compiled table or first-party bundle map", () => {
    const context = { ...CONTEXT, firstParty: new Set(['acc-example.chart']) };
    expect(refused({}, context)).toBe('IL5');
  });

  it('IL6: a module id in both members, or twice, refuses every ref of that id in both', () => {
    const bundle = { type: 'ui-module-bundles', id: 'b1', attributes: { moduleId: 'acc-example' } };
    const other = isolatedResource({ moduleId: 'acc-other' }, 'i2');
    const split = partitionRefs([bundle], [isolatedResource(), other]);
    expect(split.moduleBundles).toEqual([]);
    expect(split.isolatedModules).toEqual([other]);
    expect([...split.refused]).toEqual(['acc-example']);
    const twice = partitionRefs([], [isolatedResource({}, 'i1'), isolatedResource({}, 'i3')]);
    expect(twice.isolatedModules).toEqual([]);
  });

  it('replaces the refs at each re-read and logs a refusal once per check, with no value', () => {
    const log = vi.fn();
    const refs = createIsolatedRefs(CONTEXT, log);
    const listener = vi.fn();
    refs.subscribe(listener);
    refs.setRefs([isolatedResource()], []);
    expect(refs.refFor('acc-example.chart')?.name).toBe('Example');
    expect(listener).toHaveBeenCalledTimes(1);
    refs.setRefs([isolatedResource()], []);
    expect(listener).toHaveBeenCalledTimes(1);
    refs.setRefs(
      [isolatedResource({ moduleId: 'kn', name: 'secret-name' }), isolatedResource({ moduleId: 'core' })],
      [],
    );
    expect(refs.refs()).toEqual([]);
    expect(refs.refFor('acc-example.chart')).toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(2);
    expect(log).toHaveBeenCalledTimes(1);
    expect(log.mock.calls[0]?.[0]).toBe('kn-shell: an isolated module ref was refused (IL1)');
    expect(JSON.stringify(log.mock.calls)).not.toContain('secret-name');
    refs.setRefs(
      [isolatedResource()],
      [{ type: 'ui-module-bundles', id: 'b', attributes: { moduleId: 'acc-example' } }],
    );
    expect(refs.refs()).toEqual([]);
    expect(log).toHaveBeenLastCalledWith('kn-shell: an isolated module ref was refused (IL6)');
  });

  it('holds at most 32 frames per page', () => {
    const refs = createIsolatedRefs(CONTEXT);
    const releases = Array.from({ length: 32 }, () => refs.claimFrame());
    expect(releases.every((release) => release !== null)).toBe(true);
    expect(refs.claimFrame()).toBeNull();
    releases[0]?.();
    expect(refs.claimFrame()).not.toBeNull();
  });
});
