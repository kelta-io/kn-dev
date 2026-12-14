// "All places…" (kn-dev spec p9/13 R18): every live assignment of the caller in the served order of
// `GET /api/me/org-assignments`, each "node — type — profile", with a text box that keeps the rows
// whose label holds the typed text, case- and accent-insensitively. A choice switches this sign-in
// (02 C16); `invalid-target` and `failed` change nothing and say so (`useSwitchTo`). The dialog
// sends only an id from the list it was given, which `useAssignments` read (R23).
import { Dialog, Field, Input, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { useShell } from '../shell/context.tsx';
import { type AssignmentChoice, fold, useSwitchTo } from './assignments.ts';

export function assignmentLabel(
  t: ReturnType<typeof useT>,
  assignment: Pick<AssignmentChoice, 'node' | 'nodeType' | 'profile'>,
): string {
  return assignment.nodeType === ''
    ? t('shell.menu.assignment', { node: assignment.node, profile: assignment.profile })
    : t('shell.assignment.row', { node: assignment.node, type: assignment.nodeType, profile: assignment.profile });
}

export interface AssignmentDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly assignments: readonly AssignmentChoice[];
  /** The dialog's title key; "Work here" asks which profile (R19). */
  readonly titleKey?: string;
}

export function AssignmentDialog({
  open,
  onOpenChange,
  assignments,
  titleKey = 'shell.assignment.dialogTitle',
}: AssignmentDialogProps): ReactNode {
  const t = useT();
  const shell = useShell();
  const switchTo = useSwitchTo();
  const [query, setQuery] = useState('');
  const wanted = fold(query.trim());
  const rows = assignments
    .map((assignment) => ({ assignment, label: assignmentLabel(t, assignment) }))
    .filter((row) => wanted === '' || fold(row.label).includes(wanted));
  const active = shell.principal.orgAssignmentId;
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) {
          setQuery('');
        }
        onOpenChange(next);
      }}
      title={t(titleKey)}
      testId="assignment-dialog"
    >
      <Field id="assignment-filter" label={t('shell.assignment.filter')}>
        {(aria) => (
          <Input
            {...aria}
            type="search"
            autoComplete="off"
            value={query}
            testId="assignment-filter"
            onChange={(event) => setQuery(event.target.value)}
          />
        )}
      </Field>
      {rows.length === 0 ? (
        <p data-testid="assignment-none" className="text-muted-fg text-sm">
          {t('shell.assignment.none')}
        </p>
      ) : (
        <ul className="flex flex-col gap-1" aria-label={t(titleKey)}>
          {rows.map(({ assignment, label }) => (
            <li key={assignment.id}>
              <button
                type="button"
                data-testid={`assignment-row-${assignment.id}`}
                {...(assignment.id === active ? { 'aria-current': 'true' as const } : {})}
                disabled={assignment.id === active}
                onClick={() => {
                  onOpenChange(false);
                  setQuery('');
                  switchTo(assignment.id);
                }}
                className="w-full rounded-sm px-2 py-1.5 text-left text-sm hover:bg-accent disabled:font-medium disabled:opacity-100"
              >
                {label}
              </button>
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}
