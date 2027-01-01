// What is dragged over the shelves (kn-dev spec p11/04 R11). A browser shows a drop target nothing of
// what is carried, so the page keeps it.
import type { Source } from './actions.ts';
import type { ChipPlace } from './model.ts';

export type Carried =
  | { readonly kind: 'source'; readonly source: Source }
  | { readonly kind: 'chip'; readonly from: ChipPlace };

/** The name a drag carries: nothing of it is data another page could read. */
export const REPORT_DRAG = 'application/x-kn-report';

let carried: Carried | null = null;

export const carry = (what: Carried): void => {
  carried = what;
};
export const letGo = (): void => {
  carried = null;
};
export const inHand = (): Carried | null => carried;
