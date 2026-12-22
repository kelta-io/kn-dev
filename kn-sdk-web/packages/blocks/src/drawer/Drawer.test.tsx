import { Dialog, I18nProvider, uiMessages } from '@kn/ui';
import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { DrawerNode } from './Drawer.tsx';

/** What `CoreView`'s `DialogNode` draws for a node with `dialog.presentation: drawer`: mounted only while open. */
function Page({
  onClose,
  sheet = false,
  size = 'md',
}: {
  readonly onClose?: () => void;
  readonly sheet?: boolean;
  readonly size?: 'sm' | 'md' | 'lg';
}): ReactNode {
  const [open, setOpen] = useState(false);
  return (
    <I18nProvider messages={uiMessages}>
      <main>
        <h1>Orders</h1>
        <button type="button" onClick={() => setOpen(true)}>
          Open
        </button>
        {open ? (
          <Dialog
            open
            presentation="drawer"
            size={size}
            sheet={sheet}
            testId="d"
            title="Order 1"
            onOpenChange={(next) => {
              if (!next) {
                onClose?.();
                setOpen(false);
              }
            }}
          >
            <DrawerNode
              testId="n"
              nodeId="side"
              props={{}}
              slots={{ children: <input aria-label="Name" />, footer: <button type="button">Save</button> }}
              slotIds={{}}
              on={{}}
              dispatch={() => {}}
              pending={false}
            />
          </Dialog>
        ) : null}
      </main>
    </I18nProvider>
  );
}

describe('Drawer', () => {
  it('traps focus, returns it, escape and outside click close', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<Page onClose={onClose} />);
    const opener = screen.getByRole('button', { name: 'Open' });
    await user.click(opener);
    const dialog = screen.getByRole('dialog', { name: 'Order 1' });
    expect(dialog).toHaveAttribute('data-presentation', 'drawer');
    expect(dialog).toHaveAttribute('data-size', 'md');
    expect(dialog.contains(document.activeElement)).toBe(true);
    // Tab cycles inside the panel.
    for (let step = 0; step < 6; step += 1) {
      await user.tab();
      expect(dialog.contains(document.activeElement)).toBe(true);
    }
    // Escape closes and focus returns to the opener.
    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await vi.waitFor(() => expect(opener).toHaveFocus());
    // A click outside closes it too.
    await user.click(opener);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    await user.click(document.querySelector('[data-state="open"].fixed.inset-0') as HTMLElement);
    expect(onClose).toHaveBeenCalledTimes(2);
    // The close button closes it.
    await user.click(opener);
    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect(onClose).toHaveBeenCalledTimes(3);
  });

  it('opened with nothing focused, returns focus to the page heading', async () => {
    const onClose = vi.fn();
    const user = userEvent.setup();
    render(<Page onClose={onClose} />);
    (document.activeElement as HTMLElement | null)?.blur();
    // A deep link: the opener is not an element the user used.
    fireEvent.click(screen.getByRole('button', { name: 'Open' }));
    await user.keyboard('{Escape}');
    await vi.waitFor(() => expect(screen.getByRole('heading', { name: 'Orders' })).toHaveFocus());
  });

  it('draws a sheet at compact and closes it by swiping down on the title bar', () => {
    const onClose = vi.fn();
    render(<Page onClose={onClose} sheet />);
    fireEvent.click(screen.getByRole('button', { name: 'Open' }));
    expect(screen.getByRole('dialog')).toHaveAttribute('data-presentation', 'sheet');
    const bar = screen.getByTestId('d-bar');
    fireEvent.pointerDown(bar, { clientY: 100 });
    fireEvent.pointerMove(bar, { clientY: 140 });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerMove(bar, { clientY: 200 });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('places its content and footer', () => {
    render(<Page />);
    fireEvent.click(screen.getByRole('button', { name: 'Open' }));
    expect(screen.getByLabelText('Name')).toBeInTheDocument();
    expect(screen.getByTestId('kn-drawer-footer')).toHaveTextContent('Save');
  });
});
