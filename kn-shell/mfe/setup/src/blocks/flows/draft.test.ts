import { describe, expect, it } from 'vitest';
import { changedAttributes, clearDraft, draftKey, readDraft, storeDraft } from './draft.ts';

describe('draft', () => {
  it('a refused draft survives a reload in the tab', () => {
    const storage = window.sessionStorage;
    const key = draftKey('acme', 'f1', 'u1');
    const draft = { attributes: { displayName: 'Mine' }, positions: { '/states/A': { x: 1, y: 2 } } };
    storeDraft(storage, key, draft, '"v1"');
    expect(readDraft(storage, key)).toEqual({ draft, etag: '"v1"' });
    expect(readDraft(storage, draftKey('acme', 'f1', 'u2'))).toBeNull();
    storage.setItem(key, '{not json');
    expect(readDraft(storage, key)).toBeNull();
    clearDraft(storage, key);
    expect(storage.getItem(key)).toBeNull();
  });

  it('a save sends the changed attributes only', () => {
    expect(
      changedAttributes(
        { displayName: 'a', description: 'x', name: 'n' },
        { displayName: 'a', description: 'y', name: 'm' },
      ),
    ).toEqual({
      description: 'x',
    });
    expect(changedAttributes({ definition: { b: 1, a: 2 } }, { definition: { a: 2, b: 1 } })).toEqual({});
  });
});
