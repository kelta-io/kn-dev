// "All places…" (kn-dev spec p9/13 R18, R23): a choice switches through 02 C16's `switchAssignment`.
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../testing/shell.tsx';
import { AssignmentDialog } from './AssignmentDialog.tsx';
import type { AssignmentChoice } from './assignments.ts';

const ASSIGNMENTS: readonly AssignmentChoice[] = [
  { id: 'a1', nodeId: 'n1', node: 'Acme Co', nodeType: 'root', profile: 'System Administrator' },
  { id: 'a2', nodeId: 'n2', node: 'East branch', nodeType: 'branch', profile: 'Marketing User' },
  { id: 'a3', nodeId: 'n3', node: 'West branch', nodeType: '', profile: 'Marketing User' },
];

describe('AssignmentDialog', () => {
  it('a choice switches', async () => {
    const onOpenChange = vi.fn();
    const view = renderWithShell(<AssignmentDialog open onOpenChange={onOpenChange} assignments={ASSIGNMENTS} />, {
      orgAssignmentId: 'a1',
    });
    // The active one is marked and cannot be chosen; a row without a type drops it.
    expect(await screen.findByTestId('assignment-row-a1')).toBeDisabled();
    expect(screen.getByTestId('assignment-row-a3')).toHaveTextContent('West branch · Marketing User');
    await view.user.click(screen.getByTestId('assignment-row-a2'));
    await waitFor(() => expect(view.switchAssignment).toHaveBeenCalledWith('a2'));
    expect(view.switchAssignment).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it.each([
    ['invalid-target', 'You can no longer work there. Nothing changed.'],
    ['failed', 'Could not switch where you work. Try again.'],
  ] as const)('a %s switch changes nothing and says so', async (kind, message) => {
    const view = renderWithShell(<AssignmentDialog open onOpenChange={() => {}} assignments={ASSIGNMENTS} />, {
      orgAssignmentId: 'a1',
    });
    view.switchAssignment.mockResolvedValueOnce(kind === 'failed' ? { kind, error: null } : { kind });
    await view.user.click(await screen.findByTestId('assignment-row-a3'));
    expect(await screen.findByText(message)).toBeVisible();
  });
});
