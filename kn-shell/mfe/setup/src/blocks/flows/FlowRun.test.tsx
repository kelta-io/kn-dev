import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { FlowRun } from './FlowRun.tsx';

const RUN = '0190a000-0000-7000-8000-000000000a01';
const FLOW = '0190a000-0000-7000-8000-000000000f01';

const run = (status: string, flow: string | null = FLOW) =>
  jsonApi(
    200,
    {
      data: {
        type: 'flow-runs',
        id: RUN,
        attributes: { flowName: 'acc-flow', flowVersion: 1, status, test: false, trigger: { type: 'manual' } },
        relationships: { flow: { data: flow === null ? null : { type: 'flows', id: flow } } },
      },
    },
    { ETag: '"r1"' },
  );

const step = (sequence: number, stateName: string, status: string) => ({
  type: 'flow-run-steps',
  id: `step-${sequence}`,
  attributes: { sequence, stateName, stateType: 'pass', status, attempt: 1, input: { amount: 7 }, output: { echo: 7 } },
});

const version = () =>
  jsonApi(200, {
    data: {
      type: 'record-versions',
      id: 'v1',
      attributes: { snapshot: { definition: { startAt: 'Start', states: { Start: { type: 'pass', end: true } } } } },
    },
  });

function render(
  statuses: readonly string[],
  options: { readonly flow?: string | null; readonly requests?: ApiRequest[] } = {},
) {
  let call = 0;
  const requests = options.requests ?? [];
  const flow = options.flow === undefined ? FLOW : options.flow;
  return renderBlock(
    FlowRun,
    { run: RUN, pollSeconds: 1 },
    {
      system: { MANAGE_WORKFLOWS: true },
      api: {
        [`GET /api/flow-runs/${RUN}`]: (request) => {
          requests.push(request);
          const status = statuses[Math.min(call, statuses.length - 1)] as string;
          call += 1;
          return run(status, flow);
        },
        [`PATCH /api/flow-runs/${RUN}`]: (request) => {
          requests.push(request);
          return run('CANCELLED', flow);
        },
        'GET /api/flow-run-steps': () => list([step(1, 'Start', 'SUCCEEDED')], '/api/flow-run-steps'),
        'GET /api/flow-runs': () => list([], '/api/flow-runs'),
        [`GET /api/flows/${FLOW}/_history/1`]: () => version(),
      },
    },
  );
}

describe('FlowRun', () => {
  it('polling stops when the run is final', async () => {
    const requests: ApiRequest[] = [];
    render(['RUNNING', 'SUCCEEDED'], { requests });
    await waitFor(() => expect(screen.getByTestId('flow-run')).toHaveAttribute('data-status', 'SUCCEEDED'), {
      timeout: 4000,
    });
    const reads = requests.length;
    await new Promise((resolve) => setTimeout(resolve, 1500));
    expect(requests).toHaveLength(reads);
  });

  it('the steps are read once more when the run turns final', async () => {
    // The run is final at its second read; the last step is written only by then.
    let reads = 0;
    renderBlock(
      FlowRun,
      { run: RUN, pollSeconds: 1 },
      {
        system: { MANAGE_WORKFLOWS: true },
        api: {
          [`GET /api/flow-runs/${RUN}`]: () => {
            reads += 1;
            return run(reads === 1 ? 'RUNNING' : 'SUCCEEDED');
          },
          'GET /api/flow-run-steps': () =>
            list(
              reads === 1
                ? [step(1, 'Start', 'SUCCEEDED')]
                : [step(1, 'Start', 'SUCCEEDED'), step(2, 'Done', 'SUCCEEDED')],
              '/api/flow-run-steps',
            ),
          'GET /api/flow-runs': () => list([], '/api/flow-runs'),
          [`GET /api/flows/${FLOW}/_history/1`]: () => version(),
        },
      },
    );
    await waitFor(() => expect(screen.getByTestId('flow-run')).toHaveAttribute('data-status', 'SUCCEEDED'), {
      timeout: 4000,
    });
    await waitFor(() => expect(screen.getAllByTestId('flow-run-step')).toHaveLength(2));
  });

  it("a deleted flow's run shows its steps without a canvas", async () => {
    render(['SUCCEEDED'], { flow: null });
    expect(await screen.findByTestId('flow-run-version-missing')).toBeInTheDocument();
    expect(screen.queryByTestId('flow-run-canvas')).toBeNull();
    const row = await screen.findByTestId('flow-run-step');
    expect(row).toHaveAttribute('data-state', 'Start');
    await userEvent.click(row);
    expect(within(screen.getByTestId('flow-run-step-output')).getByText(/echo/)).toBeInTheDocument();
  });

  it('cancel and retry follow the status', async () => {
    const requests: ApiRequest[] = [];
    render(['RUNNING'], { requests });
    const cancel = await screen.findByTestId('flow-run-cancel');
    expect(screen.queryByTestId('flow-run-retry')).toBeNull();
    await userEvent.click(cancel);
    await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
    expect(requests.find((request) => request.method === 'PATCH')?.body).toMatchObject({
      data: { attributes: { status: 'CANCELLED' } },
    });
  });

  it('a failed run offers retry and no cancel', async () => {
    render(['FAILED']);
    expect(await screen.findByTestId('flow-run-retry')).toBeInTheDocument();
    expect(screen.queryByTestId('flow-run-cancel')).toBeNull();
  });
});
