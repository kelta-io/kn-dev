// What the collection's Pages screen knows of a slot (kn-dev spec p8/38 R4, R6, R7): only what the
// server's own rules say of it (spec p2/34 R15, R16). Which slots exist comes from the collection
// definition, never from here: one this file has no label for shows its raw name.
import { type Assignment, FORM_PAGE, PAGE_KINDS, type PageSlot } from '../../builder/recordPage.ts';

/** The message of each slot's label. */
export const SLOT_LABELS: Readonly<Record<string, string>> = {
  'detail.page': 'core.assignments.slotDetailPage',
  'form.page': 'core.assignments.slotFormPage',
  'detail.tab': 'core.assignments.slotDetailTab',
  'detail.rail': 'core.assignments.slotDetailRail',
  'detail.actions': 'core.assignments.slotDetailActions',
  'list.toolbar': 'core.assignments.slotListToolbar',
  'form.section': 'core.assignments.slotFormSection',
};

/** A slot that shows one view, the whole page. */
export const isPageSlot = (slot: string): slot is PageSlot => Object.hasOwn(PAGE_KINDS, slot);

/** A shell slot belongs to no collection (spec p2/34 R15), so a collection never offers it. */
export const isShellSlot = (slot: string): boolean => slot.startsWith('shell.');

/** Which targets a slot takes (spec p2/34 R16). */
export function takes(slot: string): { readonly views: boolean; readonly components: boolean } {
  if (isPageSlot(slot)) {
    return { views: true, components: false };
  }
  return { views: slot !== 'detail.actions' && slot !== 'list.toolbar', components: true };
}

/** Only a tab shows its row's title. */
export const takesTitle = (slot: string): boolean => slot === 'detail.tab';

const compare = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/**
 * A page slot's rows as they resolve (R4): a profile's by its name, then everyone's. The members'
 * rows come before setup's, and a row turned off after the one that applies.
 */
export function orderPages(rows: readonly Assignment[]): readonly Assignment[] {
  return [...rows].sort(
    (a, b) =>
      compare(a.area, b.area) ||
      Number(a.profile === null) - Number(b.profile === null) ||
      compare(a.profile ?? '', b.profile ?? '') ||
      Number(b.active) - Number(a.active) ||
      compare(a.name, b.name),
  );
}

/** The added parts as they render (R4): by slot, in the server's order, then `sortOrder`, then name. */
export function orderParts(rows: readonly Assignment[], slots: readonly string[]): readonly Assignment[] {
  const place = (slot: string): number => (slots.includes(slot) ? slots.indexOf(slot) : slots.length);
  return [...rows].sort(
    (a, b) =>
      place(a.slot) - place(b.slot) || compare(a.slot, b.slot) || a.sortOrder - b.sortOrder || compare(a.name, b.name),
  );
}

/** The row that applies to everyone in a members' page slot, if one does. */
export const generalPage = (
  rows: readonly Assignment[],
  slot: string,
  area: Assignment['area'] = 'app',
): Assignment | undefined =>
  rows.find((row) => row.slot === slot && row.area === area && row.active && row.profile === null);

export const isForm = (slot: string): boolean => slot === FORM_PAGE;
