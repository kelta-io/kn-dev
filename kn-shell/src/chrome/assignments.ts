// The caller's live assignments as every switch reads them (kn-dev spec p9/02 C16, R27; p9/13
// R18, R19, R23): `GET /api/me/org-assignments` in its served order (most recently used first),
// never another source, and only an id read from it is ever sent to the switch. The bound on the
// user menu's group (`ui.org-switcher.menu-items`) and the dialog's filter are here too.
import { useApi } from '@kn/sdk/react';
import { toast, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { useCallback } from 'react';
import { useShell } from '../shell/context.tsx';

/** One of the caller's live assignments, as `GET /api/me/org-assignments` names it (R27). */
export interface AssignmentChoice {
  readonly id: string;
  /** The node's id (`orgNode`): "Work here" matches a node page by it (p9/13 R19). */
  readonly nodeId: string;
  /** The node's name. */
  readonly node: string;
  /** The node's type (`nodeType`), or the empty string when the include carries none. */
  readonly nodeType: string;
  readonly profile: string;
}

interface Linkage {
  readonly data?: { readonly type?: unknown; readonly id?: unknown } | null;
}

interface Resource {
  readonly type?: unknown;
  readonly id?: unknown;
  readonly attributes?: Readonly<Record<string, unknown>>;
  readonly relationships?: Readonly<Record<string, Linkage>>;
}

export interface AssignmentsDocument {
  readonly data?: readonly Resource[];
  readonly included?: readonly Resource[];
}

/**
 * The list's rows in served order with their node's and profile's names from `included`; a row
 * without both is left out.
 */
export function assignmentChoices(document: AssignmentsDocument): AssignmentChoice[] {
  const included = document.included ?? [];
  const find = (relationship: Linkage | undefined) => {
    const target = relationship?.data;
    return included.find((resource) => resource.type === target?.type && resource.id === target?.id);
  };
  const text = (value: unknown): string | null => (typeof value === 'string' ? value : null);
  return (document.data ?? []).flatMap((row): AssignmentChoice[] => {
    const node = find(row.relationships?.orgNode);
    const nodeName = text(node?.attributes?.name);
    const nodeId = text(node?.id);
    const profile = text(find(row.relationships?.profile)?.attributes?.name);
    return typeof row.id === 'string' && nodeName !== null && nodeId !== null && profile !== null
      ? [{ id: row.id, nodeId, node: nodeName, nodeType: text(node?.attributes?.nodeType) ?? '', profile }]
      : [];
  });
}

const NONE: readonly AssignmentChoice[] = [];

/** The caller's live assignments, read only when `enabled`; empty until read. */
export function useAssignments(enabled: boolean): readonly AssignmentChoice[] {
  const api = useApi();
  const listed = useQuery({
    queryKey: ['org-assignments', 'me'],
    queryFn: async () => {
      const answer = await api.get<AssignmentsDocument>('/api/me/org-assignments', {
        query: { include: 'orgNode,profile' },
      });
      return assignmentChoices(answer.data);
    },
    enabled,
  });
  return listed.data ?? NONE;
}

/** The client setting that bounds the menu's group (p9/13 R18): an integer 1–20, default 7. */
export const MENU_ITEMS_SETTING = 'ui.org-switcher.menu-items';
const MENU_ITEMS_DEFAULT = 7;

export function menuItemsLimit(value: unknown): number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 20 ? value : MENU_ITEMS_DEFAULT;
}

/**
 * The menu's bounded group (R18): the first `limit` in served order, the active one always among
 * them (in place of the last when it is further down), and whether more exist.
 */
export function boundedAssignments(
  all: readonly AssignmentChoice[],
  active: string | null,
  limit: number,
): { readonly shown: readonly AssignmentChoice[]; readonly more: boolean } {
  if (all.length <= limit) {
    return { shown: all, more: false };
  }
  const first = all.slice(0, limit);
  const current = all.find((assignment) => assignment.id === active);
  const shown =
    current === undefined || first.some((assignment) => assignment.id === active)
      ? first
      : [...first.slice(0, limit - 1), current];
  return { shown, more: true };
}

/** Case- and accent-insensitive folding for the dialog's filter. */
export function fold(text: string): string {
  return text
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLocaleLowerCase();
}

/**
 * Switches to `id` (02 C16); `invalid-target` and `failed` change nothing and say so. Only an id
 * the caller passes from `useAssignments` reaches here (R23); the active one is a no-op.
 */
export function useSwitchTo(): (id: string) => void {
  const t = useT();
  const shell = useShell();
  return useCallback(
    (id: string) => {
      if (id === shell.principal.orgAssignmentId) {
        return;
      }
      void shell.switchAssignment(id).then((outcome) => {
        if (outcome.kind === 'invalid-target') {
          toast(t('shell.assignment.invalid'), 'danger');
        } else if (outcome.kind === 'failed') {
          toast(t('shell.assignment.failed'), 'danger');
        }
      });
    },
    [shell, t],
  );
}
