import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { renderShell } from '../testing/shell.tsx';
import { focusHeadingWhenReady } from './effects.ts';

function row(name: string, path: string, title: string | null): UiRouteRow {
  return {
    id: name,
    name,
    path,
    area: 'app',
    chrome: 'none',
    target: { kind: 'component', ref: `test.${name}` },
    title,
    description: null,
    icon: null,
    permissions: [],
    setupCategory: null,
    enabled: true,
    sortOrder: 0,
  };
}

function Heading({ text }: { readonly text: string }) {
  return (
    <div>
      <button type="button">{'Before'}</button>
      <h1>{text}</h1>
    </div>
  );
}

const ROWS = [row('a', '/a', 'Page A'), row('b', '/b', 'Page B'), row('c', '/c', null)];
const REGISTRY = {
  'test.a': () => Promise.resolve(() => <Heading text="Heading A" />),
  'test.b': () => Promise.resolve(() => <Heading text="Heading B" />),
  'test.c': () => Promise.resolve(() => <Heading text="Heading C" />),
};

describe('router/effects', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it('the first page sets the title, keeps focus and announces nothing', async () => {
    renderShell('/a', { rows: ROWS, registry: REGISTRY });
    expect(await screen.findByRole('heading', { name: 'Heading A' })).toBeVisible();
    await waitFor(() => expect(document.title).toBe('Page A · Acme Co'));
    expect(document.activeElement).toBe(document.body);
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('');
  });

  it('a navigation sets the title, moves focus to the h1 and announces the title', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });

    await act(() => router.navigate('/b'));

    const heading = await screen.findByRole('heading', { name: 'Heading B' });
    await waitFor(() => expect(document.activeElement).toBe(heading));
    expect(heading).toHaveAttribute('tabindex', '-1');
    expect(document.title).toBe('Page B · Acme Co');
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('Page B');
  });

  it('a route without a title uses its name', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });
    await act(() => router.navigate('/c'));
    await screen.findByRole('heading', { name: 'Heading C' });
    await waitFor(() => expect(document.title).toBe('c · Acme Co'));
  });

  it('a change of the hash alone moves no focus', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });
    const before = screen.getByRole('button', { name: 'Before' });
    before.focus();
    await act(() => router.navigate('/a#main'));
    expect(document.activeElement).toBe(before);
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('');
  });

  it('a query-only replace keeps focus', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });
    const before = screen.getByRole('button', { name: 'Before' });
    before.focus();
    await act(() => router.navigate('/a?sort=name', { replace: true }));
    await act(() => router.navigate('/a?sort=-name&page=2', { replace: true }));
    expect(router.state.location.search).toBe('?sort=-name&page=2');
    expect(document.activeElement).toBe(before);
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('');
  });

  it('a replace to another path still moves focus to the h1', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });
    screen.getByRole('button', { name: 'Before' }).focus();
    await act(() => router.navigate('/b?sort=name', { replace: true }));
    const heading = await screen.findByRole('heading', { name: 'Heading B' });
    await waitFor(() => expect(document.activeElement).toBe(heading));
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('Page B');
  });

  it('a pushed query change still moves focus to the h1', async () => {
    const { router } = renderShell('/a', { rows: ROWS, registry: REGISTRY });
    const heading = await screen.findByRole('heading', { name: 'Heading A' });
    screen.getByRole('button', { name: 'Before' }).focus();
    await act(() => router.navigate('/a?sort=name'));
    await waitFor(() => expect(document.activeElement).toBe(heading));
  });

  it('a panel change is the same page', async () => {
    const { router } = renderShell('/a?sort=name', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Heading A' });
    const before = screen.getByRole('button', { name: 'Before' });
    before.focus();
    // A drawer opens (push), changes (replace) and closes (back): no focus move, no announcement.
    await act(() => router.navigate('/a?sort=name&panel=side&panelValue=r1'));
    await act(() => router.navigate('/a?sort=name&panel=other', { replace: true }));
    await act(() => router.navigate(-1));
    expect(router.state.location.search).toBe('?sort=name');
    expect(document.activeElement).toBe(before);
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('');
    // A change of another parameter on the push still is a navigation.
    await act(() => router.navigate('/a?sort=-name&panel=side'));
    await waitFor(() => expect(screen.getByTestId('route-announcer')).toHaveTextContent('Page A'));
  });

  it('focusHeadingWhenReady waits for a heading rendered later, then stops', async () => {
    const main = document.createElement('main');
    document.body.append(main);
    const stop = focusHeadingWhenReady(document, 1_000);
    const heading = document.createElement('h1');
    main.append(heading);
    await waitFor(() => expect(document.activeElement).toBe(heading));
    stop();
    main.remove();
  });

  it('a delayed route heading does not steal focus from an opened dialog', async () => {
    const main = document.createElement('main');
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    dialog.setAttribute('data-state', 'open');
    const input = document.createElement('input');
    dialog.append(input);
    document.body.append(main, dialog);
    const stop = focusHeadingWhenReady(document, 1_000);
    try {
      input.focus();
      const heading = document.createElement('h1');
      await act(async () => {
        main.append(heading);
      });
      expect(input).toHaveFocus();
      expect(heading).not.toHaveAttribute('tabindex');
    } finally {
      stop();
      main.remove();
      dialog.remove();
    }
  });

  it('a closing dialog still allows navigation to focus the destination heading', async () => {
    const main = document.createElement('main');
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    dialog.setAttribute('data-state', 'closed');
    const input = document.createElement('input');
    dialog.append(input);
    document.body.append(main, dialog);
    const stop = focusHeadingWhenReady(document, 1_000);
    try {
      input.focus();
      const heading = document.createElement('h1');
      await act(async () => {
        main.append(heading);
      });
      expect(heading).toHaveFocus();
    } finally {
      stop();
      main.remove();
      dialog.remove();
    }
  });

  it('focusHeadingWhenReady gives up after the wait', async () => {
    vi.useFakeTimers();
    const main = document.createElement('main');
    document.body.append(main);
    focusHeadingWhenReady(document, 100);
    vi.advanceTimersByTime(150);
    const heading = document.createElement('h1');
    main.append(heading);
    await vi.runAllTimersAsync();
    expect(document.activeElement).not.toBe(heading);
    main.remove();
  });
});
