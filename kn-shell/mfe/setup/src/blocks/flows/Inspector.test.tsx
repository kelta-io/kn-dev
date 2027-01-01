import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { renderPart } from '../../testing.tsx';
import { type JsonObject, machineAt } from './document.ts';
import { FlowCanvas } from './FlowCanvas.tsx';
import { Inspector } from './Inspector.tsx';

const flow = (extra: JsonObject = {}): JsonObject => ({
  startAt: 'Call',
  states: {
    Call: { type: 'task', tool: 'flow.invoke', parameters: { flow: 'x' }, ...extra, next: 'Done' },
    Done: { type: 'succeed' },
  },
});

const TOOLS = [{ key: 'flow.invoke', displayName: 'Run a flow', kind: 'core', errors: ['Flow.Failed'] }];

/** The inspector of `Call` beside the canvas, over one definition; the returned function reads it. */
function render(initial: JsonObject): () => JsonObject | undefined {
  let current = initial;
  function Host() {
    const [definition, setDefinition] = useState(initial);
    current = definition;
    const machine = machineAt(definition, []);
    return (
      <>
        <FlowCanvas machine={machine} path={[]} positions={{}} testId="canvas" />
        <Inspector
          definition={definition}
          path={[]}
          machine={machine}
          name="Call"
          tools={TOOLS}
          flows={[]}
          suggestions={[]}
          errors={{}}
          onDefinition={setDefinition}
          onRename={() => undefined}
          onSetStart={() => undefined}
          onDelete={() => undefined}
          onOpen={() => undefined}
        />
        <button type="button" onClick={() => setDefinition(initial)}>
          Undo
        </button>
      </>
    );
  }
  renderPart(<Host />);
  return () => machineAt(current, []).states.Call;
}

const CAUGHT = { catch: [{ errorEquals: ['Flow.Failed'], next: 'Done', resultPath: '$.why' }] };

describe('catchers', () => {
  it('an added catcher takes every error and goes where it is sent', async () => {
    const state = render(flow());
    await userEvent.click(await screen.findByRole('button', { name: 'Add catcher' }));
    expect(screen.getByLabelText('Catcher 1 errors')).toHaveValue('States.ALL');
    await userEvent.selectOptions(screen.getByLabelText('Catcher 1 goes to'), 'Done');
    expect(state()?.catch).toEqual([{ errorEquals: ['States.ALL'], next: 'Done' }]);
  });

  it('a stored catcher shows its errors, and an edit writes errorEquals alone', async () => {
    const state = render(flow(CAUGHT));
    const field = await screen.findByLabelText('Catcher 1 errors');
    expect(field).toHaveValue('Flow.Failed');
    await userEvent.type(field, ', States.Timeout');
    expect(field).toHaveValue('Flow.Failed, States.Timeout');
    expect(state()?.catch).toEqual([
      { errorEquals: ['Flow.Failed', 'States.Timeout'], next: 'Done', resultPath: '$.why' },
    ]);
  });

  it('a change from elsewhere replaces the typed errors', async () => {
    render(flow(CAUGHT));
    const field = await screen.findByLabelText('Catcher 1 errors');
    await userEvent.type(field, ', States.Timeout');
    await userEvent.click(screen.getByRole('button', { name: 'Undo' }));
    expect(field).toHaveValue('Flow.Failed');
  });

  it('removing the last catcher removes the member', async () => {
    const state = render(flow(CAUGHT));
    await userEvent.click(await screen.findByRole('button', { name: 'Remove catcher 1' }));
    expect(state()).not.toHaveProperty('catch');
  });

  it('the canvas names the errors a catcher takes', async () => {
    render(flow(CAUGHT));
    expect(await screen.findByTitle('Catch Flow.Failed')).toBeInTheDocument();
  });
});
