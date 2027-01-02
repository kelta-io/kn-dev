// What the flow designer edits of a flow (kn-dev spec p3/13 C5, C10, C11): its editable attributes
// and canvas positions, what a save of them sends, and its edit session's port (spec p8/45 R1).
import { type Loaded as Read, type SessionPort, same } from '@kn/blocks/design';
import type { ApiClient } from '@kn/sdk';
import { FLOWS } from '../../api.ts';
import type { JsonObject, Positions } from './document.ts';
import { layoutForSave, positionsOf } from './layout.ts';
import { type Loaded, loadFlow, type Row } from './model.ts';

export interface Draft {
  /** The attributes the designer edits (C10, C13). */
  readonly attributes: JsonObject;
  /** The canvas positions (C5). */
  readonly positions: Positions;
  /** Every attribute as it was last read, which no edit changes. */
  readonly stored: JsonObject;
}

/** The attributes a save may send (flows.v1): everything but `name` and the server's own. */
export const EDITABLE = [
  'displayName',
  'description',
  'trigger',
  'runAs',
  'inputSchema',
  'outputSchema',
  'definition',
  'stepLogging',
  'timeoutSeconds',
  'retentionDays',
] as const;

/** The members of `attributes` that say something. */
const given = (attributes: JsonObject): JsonObject =>
  Object.fromEntries(Object.entries(attributes).filter(([, value]) => value !== undefined && value !== null));

export const draftOf = (stored: JsonObject): Draft => ({
  attributes: given(Object.fromEntries(EDITABLE.map((name) => [name, stored[name]]))),
  positions: positionsOf(stored.layout ?? null),
  stored,
});

/** The attributes of `draft` that differ from `saved` (C11: one PATCH with the changed ones). */
export const changedAttributes = (draft: JsonObject, saved: JsonObject): JsonObject =>
  Object.fromEntries(
    EDITABLE.filter((name) => !same(draft[name], saved[name])).map((name) => [name, draft[name] ?? null]),
  );

const layoutOf = ({ attributes, positions }: Draft) => layoutForSave(attributes.definition ?? null, positions);

export function changedDraft(now: Draft, base: Draft): Partial<Draft> | null {
  const attributes = changedAttributes(now.attributes, base.attributes);
  const changes = {
    ...(Object.keys(attributes).length === 0 ? {} : { attributes }),
    ...(same(layoutOf(now), layoutOf(base)) ? {} : { positions: now.positions }),
  };
  return Object.keys(changes).length === 0 ? null : changes;
}

export const mergedDraft = (onto: Draft, { attributes, positions }: Partial<Draft>): Draft => ({
  attributes: attributes === undefined ? onto.attributes : given({ ...onto.attributes, ...attributes }),
  positions: positions ?? onto.positions,
  stored: onto.stored,
});

export const readOf = ({ attributes, etag }: Loaded): Read<Draft> => ({ value: draftOf(attributes), etag });

/** What goes with a save and is no edit of the designer's: the Active switch (C12). */
export interface Activation {
  readonly active: boolean;
}

export const flowPort = (api: ApiClient, id: string): SessionPort<Draft> => ({
  load: async () => readOf(await loadFlow(api, id)),
  changed: changedDraft,
  merge: mergedDraft,
  save: async ({ changes, value, etag, extra }) => {
    const attributes = {
      ...changes.attributes,
      ...(changes.positions === undefined ? {} : { layout: layoutOf(value) }),
      ...(extra as Activation | undefined),
    };
    const answer = await api.patch<{ readonly data: Row }>(
      `/api/${FLOWS}/${encodeURIComponent(id)}`,
      { data: { type: FLOWS, id, attributes } },
      etag === null ? {} : { ifMatch: etag },
    );
    return { value: draftOf(answer.data.data.attributes), etag: answer.etag };
  },
});
