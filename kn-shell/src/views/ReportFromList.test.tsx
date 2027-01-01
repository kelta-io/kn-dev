// A report begun from a list (kn-dev spec p11/07 R12, R13).
import { BlocksProvider, blocksMessages, NO_FILES } from '@kn/blocks';
import { I18nProvider, Toaster, uiMessages } from '@kn/ui';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { clearWorkspaceKeys } from '../auth/logout.ts';
import { shellEditing } from '../router/editing.tsx';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { ReportFromList } from './ReportFromList.tsx';

const DEFINITION = { schemaVersion: 1, datasets: [] };

function open(leftOut: readonly string[], storage = new MemoryStorage()) {
  const navigate = vi.fn();
  const onDone = vi.fn();
  render(
    <I18nProvider messages={{ ...uiMessages, ...blocksMessages }}>
      <BlocksProvider
        navigation={{ href: () => '#', navigate, openExternal: vi.fn() }}
        permissions={{ systemPermissions: {} } as never}
        fallbacks={{ notFound: null, forbidden: null } as never}
        files={NO_FILES}
        userId="u1"
        editing={shellEditing(SLUG, storage)}
      >
        <ReportFromList begun={{ definition: DEFINITION, leftOut }} onDone={onDone} />
      </BlocksProvider>
      <Toaster />
    </I18nProvider>,
  );
  return { navigate, onDone, storage };
}

describe('views/ReportFromList', () => {
  it('goes straight to the builder when nothing is left out', () => {
    const { navigate, onDone, storage } = open([]);
    expect(navigate).toHaveBeenCalledWith('core.app.report-new', {}, { query: { from: 'list' } });
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(storage.length).toBe(1);
    clearWorkspaceKeys(SLUG, new MemoryStorage(), storage);
    expect(JSON.stringify([storage.key(0), storage.length])).not.toContain('report');
  });

  it('says what stays behind before the builder opens', async () => {
    const user = userEvent.setup();
    const { navigate } = open(['The search for “acme”', 'The column Margin']);
    const dialog = screen.getByRole('dialog', { name: 'Some of this list stays behind' });
    expect(dialog).toHaveTextContent('The search for “acme”');
    expect(dialog).toHaveTextContent('The column Margin');
    expect(navigate).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('report-left-out-go'));
    expect(navigate).toHaveBeenCalledTimes(1);
  });

  it('a cancel begins nothing', async () => {
    const user = userEvent.setup();
    const { navigate, onDone, storage } = open(['The column Margin']);
    await user.click(screen.getByTestId('report-left-out-cancel'));
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(navigate).not.toHaveBeenCalled();
    expect(storage.length).toBe(0);
  });

  it('says when the tab cannot keep it', async () => {
    const full = new MemoryStorage();
    vi.spyOn(full, 'setItem').mockImplementation(() => {
      throw new Error('full');
    });
    const { navigate } = open([], full);
    expect(await screen.findByText('The report could not be started. Try again.')).toBeInTheDocument();
    expect(navigate).not.toHaveBeenCalled();
  });
});
