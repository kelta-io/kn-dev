import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { JobRuns } from './JobRuns.tsx';

const JOB = '0190a000-0000-7000-8000-000000000b01';

const jobRun = (id: string, status: string) => ({
  type: 'job-runs',
  id,
  attributes: { status, trigger: 'MANUAL', queuedAt: '2026-11-09T10:00:00Z' },
});

describe('JobRuns', () => {
  it('run now posts a job run and shows a refusal', async () => {
    const posts: ApiRequest[] = [];
    let rows = [jobRun('r1', 'SUCCEEDED')];
    renderBlock(
      JobRuns,
      { scheduledJob: JOB, pollSeconds: 1 },
      {
        system: { MANAGE_WORKFLOWS: true },
        api: {
          'GET /api/job-runs': () => list(rows, '/api/job-runs'),
          'POST /api/job-runs': (request) => {
            posts.push(request);
            if (posts.length === 1) {
              rows = [jobRun('r2', 'SUCCEEDED'), ...rows];
              return jsonApi(201, { data: jobRun('r2', 'QUEUED') });
            }
            return apiError(409, 'JOB_RUN_IN_PROGRESS', 'A run of this job is in progress.');
          },
        },
      },
    );
    await waitFor(() => expect(screen.getAllByTestId('job-run')).toHaveLength(1));
    await userEvent.click(screen.getByTestId('job-runs-run-now'));
    await waitFor(() => expect(screen.getAllByTestId('job-run')).toHaveLength(2));
    expect(posts[0]?.body).toMatchObject({
      data: { type: 'job-runs', relationships: { scheduledJob: { data: { type: 'scheduled-jobs', id: JOB } } } },
    });
    await userEvent.click(screen.getByTestId('job-runs-run-now'));
    expect(await screen.findByTestId('job-runs-error')).toHaveTextContent('A run of this job is in progress.');
  });
});
