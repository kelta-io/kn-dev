import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';

/** The copy the core reads for this control (kn-core's `ui-messages`, en). */
const MESSAGES = {
  'kn.scan-input.cancel': 'Cancel',
  'kn.scan-input.mismatch': 'This code does not match the expected format.',
  'kn.scan-input.scan': 'Scan {label}',
  'kn.scan-input.scanned': 'Scanned: {text}',
  'kn.scan-input.unavailable': 'Scanning is not available on this device.',
  'kn.scan-input.viewfinder': 'Camera view: hold the code inside the frame.',
};

function open(options: { scanner?: boolean; scan?: ReturnType<typeof vi.fn>; props?: Record<string, unknown> } = {}) {
  return renderCoreView({
    registry: createViewRegistry(),
    manifest: { messages: MESSAGES },
    context: { capabilities: options.scanner === false ? [] : ['scanner'] },
    ...(options.scan === undefined ? {} : { host: { scan: options.scan } as never }),
    definition: {
      state: {
        serial: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
        found: { schema: { type: ['string', 'null'], maxLength: 10 }, default: null },
      },
      actions: { find: { kind: 'setState', name: 'found', value: 'yes' } },
      nodes: [
        component(
          'serial',
          'kn.scan-input',
          { state: 'serial', label: 'Serial', pattern: '^SN-[0-9]+$', ...options.props },
          { events: { scan: ['find'] } },
        ),
        text('serial-echo', { $state: 'serial' }),
        text('found-echo', { $state: 'found' }),
      ],
    },
  });
}

describe('kn.scan-input through the core (kn-dev spec p2/45 R29–R31)', () => {
  it('a scanned result is written once and announced', async () => {
    const user = userEvent.setup();
    const scan = vi.fn(() => Promise.resolve({ format: 'qr', text: '  SN-42 ' }));
    const harness = await open({ scan });
    await user.click(screen.getByRole('button', { name: 'Scan Serial' }));
    await harness.settle();
    expect(scan).toHaveBeenCalledTimes(1);
    expect(scan).toHaveBeenCalledWith(
      {
        formats: ['qr', 'code-128', 'ean-13'],
        prompt: 'Scan Serial',
        cancelLabel: 'Cancel',
        viewfinderText: 'Camera view: hold the code inside the frame.',
      },
      expect.any(AbortSignal),
    );
    // Trimmed, written, the `scan` event's action run, and said in the polite region.
    expect(screen.getByTestId('view-node-serial-echo').textContent).toBe('SN-42');
    expect(screen.getByTestId('view-node-found-echo').textContent).toBe('yes');
    expect(screen.getByText('Scanned: SN-42')).toHaveAttribute('aria-live', 'polite');
    expect(screen.getByTestId('kn-scan-input-manual')).toHaveValue('SN-42');
  });

  it('a cancelled scan writes nothing; a manual mismatch shows why and writes nothing', async () => {
    const user = userEvent.setup();
    const scan = vi.fn(() => Promise.resolve(null));
    const harness = await open({ scan });
    await user.click(screen.getByRole('button', { name: 'Scan Serial' }));
    await harness.settle();
    expect(screen.getByTestId('view-node-serial-echo').textContent).toBe('');

    const manual = screen.getByRole('textbox', { name: 'Serial' });
    await user.type(manual, 'XX-1{Enter}');
    expect(screen.getByRole('alert').textContent).toBe('This code does not match the expected format.');
    expect(screen.getByTestId('view-node-serial-echo').textContent).toBe('');
    expect(screen.getByTestId('view-node-found-echo').textContent).toBe('');

    await user.clear(screen.getByRole('textbox', { name: 'Serial' }));
    await user.type(screen.getByRole('textbox', { name: 'Serial' }), 'SN-7{Enter}');
    expect(screen.getByTestId('view-node-serial-echo').textContent).toBe('SN-7');
    expect(screen.getByTestId('view-node-found-echo').textContent).toBe('yes');
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('without a scanner: no scan button; with manual off, says scanning is unavailable', async () => {
    const first = await open({ scanner: false });
    expect(screen.queryByTestId('kn-scan-input-scan')).toBeNull();
    expect(screen.getByTestId('kn-scan-input-manual')).toBeInTheDocument();
    first.unmount();
    await open({ scanner: false, props: { manual: false } });
    expect(screen.queryByTestId('kn-scan-input-manual')).toBeNull();
    expect(screen.getByText('Scanning is not available on this device.')).toBeInTheDocument();
  });
});
