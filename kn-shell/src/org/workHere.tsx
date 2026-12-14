// "Work here" (kn-dev spec p9/13 R19): the shell record action `shell.org.work-here` on `org-nodes`.
// It shows only when the caller holds a live assignment at that node (`GET /api/me/org-assignments`,
// by `orgNode`) that is not the active one, never for a node where it holds none: working somewhere
// is an assignment someone granted, never a console click. With one such assignment it switches to
// it; with several it asks which profile. The switch is `src/auth/switch.ts`'s (through
// `ShellValue.switchAssignment`), sending only an id read from that list (R23).
//
// A record action's `visible` is synchronous, so `ShellRoot` binds the action to the caller's
// assignments (`useWorkHere`); the table's static entry knows none and shows nowhere.
import type { RecordAction, RecordActionProps } from '@kn/blocks';
import { type ReactNode, useEffect, useMemo, useRef } from 'react';
import { AssignmentDialog } from '../chrome/AssignmentDialog.tsx';
import { type AssignmentChoice, useAssignments, useSwitchTo } from '../chrome/assignments.ts';
import { useShell } from '../shell/context.tsx';

export const WORK_HERE = 'shell.org.work-here';
/** The collection the action stands on. */
const ORG_NODES = 'org-nodes';

/** The caller's live assignments at `node` other than the active one, in served order. */
export function heldAt(
  assignments: readonly AssignmentChoice[],
  node: string,
  active: string | null,
): readonly AssignmentChoice[] {
  return assignments.filter((assignment) => assignment.nodeId === node && assignment.id !== active);
}

/** One held assignment: switch at once, then close. */
function SwitchNow({ id, close }: { readonly id: string; readonly close: () => void }): ReactNode {
  const switchTo = useSwitchTo();
  const sent = useRef(false);
  useEffect(() => {
    if (!sent.current) {
      sent.current = true;
      switchTo(id);
      close();
    }
  }, [id, close, switchTo]);
  return null;
}

/** The chosen node's held assignments (the user menu's cached list): one switches, several ask. */
function WorkHereDialog({ record, close }: RecordActionProps): ReactNode {
  const assignments = useAssignments(true);
  const active = useShell().principal.orgAssignmentId;
  const held = heldAt(assignments, record.id, active);
  if (held.length === 0) {
    return null;
  }
  if (held.length === 1 && held[0] !== undefined) {
    return <SwitchNow id={held[0].id} close={close} />;
  }
  return (
    <AssignmentDialog
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      assignments={held}
      titleKey="shell.org.workHereTitle"
    />
  );
}

/** The action bound to the caller's assignments and active one. */
export function workHereAction(assignments: readonly AssignmentChoice[], active: string | null): RecordAction {
  return {
    key: WORK_HERE,
    labelKey: 'shell.org.workHere',
    visible: ({ collection, record }) => collection === ORG_NODES && heldAt(assignments, record.id, active).length > 0,
    Dialog: WorkHereDialog,
  };
}

/** The table's entry before `ShellRoot` binds it: it knows no assignment, so it shows nowhere. */
export const workHereUnbound: RecordAction = workHereAction([], null);

/**
 * `actions` with `shell.org.work-here` bound to the caller's live assignments, read (the same query
 * as the user menu's) only when the table holds the action.
 */
export function useWorkHere(actions: Readonly<Record<string, RecordAction>>): Readonly<Record<string, RecordAction>> {
  const listed = actions[WORK_HERE] !== undefined;
  const assignments = useAssignments(listed);
  const active = useShell().principal.orgAssignmentId;
  return useMemo(
    () => (listed ? { ...actions, [WORK_HERE]: workHereAction(assignments, active) } : actions),
    [actions, listed, assignments, active],
  );
}
