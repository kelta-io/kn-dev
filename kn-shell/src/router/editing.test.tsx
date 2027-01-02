import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { createMemoryRouter, Link, RouterProvider } from 'react-router';
import { describe, expect, it } from 'vitest';
import { draftPrefix } from '../auth/keys.ts';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { shellEditing } from './editing.tsx';

const EDITING = shellEditing(SLUG, new MemoryStorage());

const answers: boolean[] = [];

function Asking() {
  const { Leaving } = EDITING;
  return (
    <Leaving
      when={() => true}
      asked
      description="The field is changed."
      onAnswer={(discard) => answers.push(discard)}
    />
  );
}

function open(unsaved: () => boolean) {
  const { Leaving } = EDITING;
  const router = createMemoryRouter(
    [
      {
        path: '/edit',
        element: (
          <>
            <Link to="/away">{'away'}</Link>
            <Leaving when={unsaved} />
          </>
        ),
      },
      { path: '/away', element: <p>{'elsewhere'}</p> },
    ],
    { initialEntries: ['/edit'] },
  );
  render(<RouterProvider router={router} />);
  return router;
}

describe('leaving a page with unsaved work (kn-dev spec p11/04 R4)', () => {
  it('asks, stays on "keep" and leaves on "discard"', async () => {
    const user = userEvent.setup();
    const router = open(() => true);
    await user.click(screen.getByText('away'));
    const dialog = await screen.findByRole('alertdialog');
    const [keep] = [...dialog.querySelectorAll('button')];
    await user.click(keep as HTMLElement);
    expect(router.state.location.pathname).toBe('/edit');
    await user.click(screen.getByText('away'));
    const buttons = [...(await screen.findByRole('alertdialog')).querySelectorAll('button')];
    await user.click(buttons.at(-1) as HTMLElement);
    expect(await screen.findByText('elsewhere')).toBeTruthy();
  });

  it('asks nothing when everything is saved, nor for a change of the query', async () => {
    const user = userEvent.setup();
    let unsaved = true;
    const router = open(() => unsaved);
    await act(() => router.navigate('/edit?tab=layout'));
    expect(router.state.location.search).toBe('?tab=layout');
    unsaved = false;
    await user.click(screen.getByText('away'));
    expect(await screen.findByText('elsewhere')).toBeTruthy();
  });

  it('holds a closing tab only while there is unsaved work', () => {
    let unsaved = true;
    open(() => unsaved);
    const close = (): boolean => {
      const event = new Event('beforeunload', { cancelable: true });
      window.dispatchEvent(event);
      return event.defaultPrevented;
    };
    expect(close()).toBe(true);
    unsaved = false;
    expect(close()).toBe(false);
  });
});

describe('a step inside the page that loses work (kn-dev spec p8/45 R5)', () => {
  it('is asked the same question, in the words of what is lost, and hears the answer', async () => {
    const user = userEvent.setup();
    const router = createMemoryRouter([{ path: '/', element: <Asking /> }]);
    render(<RouterProvider router={router} />);
    const dialog = await screen.findByTestId('kn-unsaved');
    expect(dialog).toHaveTextContent('The field is changed.');
    const [keep, discard] = [...dialog.querySelectorAll('button')];
    await user.click(keep as HTMLElement);
    expect(answers).toEqual([false]);
    await user.click(discard as HTMLElement);
    expect(answers.at(-1)).toBe(true);
    expect(router.state.location.pathname).toBe('/');
  });
});

it('keeps drafts under the workspace', () => {
  const storage = new MemoryStorage();
  const { drafts } = shellEditing(SLUG, storage);
  drafts?.setItem('report:new:u1', 'x');
  expect(storage.getItem(`${draftPrefix(SLUG)}report:new:u1`)).toBe('x');
  expect(drafts?.getItem('report:new:u1')).toBe('x');
  drafts?.removeItem('report:new:u1');
  expect(storage.length).toBe(0);
});
