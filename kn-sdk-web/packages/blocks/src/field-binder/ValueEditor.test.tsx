import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { jsonResponse } from '../testing/fakeServer.ts';
import { ALL_ALLOWED, TASK_RECORDS } from '../testing/fixtures.ts';
import { sampleServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { FieldBinder } from './LazyFieldBinder.tsx';
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './FieldBinder.tsx';
import './FieldPicker.tsx';
import './ValueEditor.tsx';

const CHECK = {
  valid: true,
  inferredType: 'NUMBER',
  nullable: true,
  fieldRefs: ['estimate'],
  diagnostics: [],
  environment: { now: '2026-11-03T00:30:00.123Z', tz: 'UTC' },
  limits: { maxExpressionBytes: 65536, maxNesting: 512, maxEvaluationSteps: 1000000, maxOutputBytes: 1048576 },
  engineVersion: '1.0.0',
  tzdbVersion: '2026e',
  preview: { value: '1234.5' },
};
const COLLECTION = { type: 'collections', id: 'collection-1', attributes: { name: 'tasks' } };
const server = () =>
  sampleServer({
    intercept: (request) => {
      if (request.path === '/api/collections') {
        return jsonResponse(200, {
          data: [COLLECTION],
          meta: { page: { number: 1, size: 1, total: 1, totalPages: 1 } },
        });
      }
      if (request.path !== '/api/formula-checks') return undefined;
      const { returnType } = (request.body as { data: { attributes: { returnType: string } } }).data.attributes;
      const attributes =
        returnType === 'NUMBER'
          ? CHECK
          : {
              ...CHECK,
              valid: false,
              preview: undefined,
              diagnostics: [{ code: 'RETURN_TYPE', message: 'Expected NUMBER' }],
            };
      return jsonResponse(201, { data: { type: 'formula-checks', id: 'check-1', attributes } });
    },
  });
const [RECORD] = TASK_RECORDS;

function Host({ initial, hops = 2 }: { readonly initial?: unknown; readonly hops?: number }) {
  const [value, setValue] = useState<unknown>(initial);
  return (
    <>
      <FieldBinder
        label="Titles"
        collection="tasks"
        multiple
        hops={hops}
        takesValues
        value={value}
        onChange={setValue}
        {...(RECORD === undefined ? {} : { sample: { collection: 'tasks', record: RECORD } })}
      />
      <output data-testid="stored">{JSON.stringify(value) ?? 'nothing'}</output>
    </>
  );
}
const stored = (): unknown => JSON.parse(screen.getByTestId('stored').textContent ?? 'null');

describe('ValueEditor (kn-dev spec p8/40 R16, R17, R22)', () => {
  it('drafts kept, formats by type', async () => {
    const user = userEvent.setup();
    const view = renderBlock(<Host initial={['title']} />, { server: server() });
    await user.click(await screen.findByRole('button', { name: 'Actions for Title' }));
    await user.click(screen.getByRole('menuitem', { name: 'Format' }));
    await screen.findByTestId('value-editor');
    // Text takes no format; a number takes the number kinds, and "Field default" stores none.
    await screen.findByTestId('field-binder-row-estimate');
    expect(screen.queryByLabelText('Format')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('field-binder-row-estimate'));
    const kind = await screen.findByLabelText('Format');
    expect([...kind.querySelectorAll('option')].map((option) => option.textContent)).toEqual([
      'Field default',
      expect.any(String),
      expect.any(String),
      expect.any(String),
    ]);
    await user.selectOptions(kind, 'number');
    await user.type(screen.getByTestId('value-editor-label'), 'Hours');

    // Switching to a formula and back keeps both drafts until the editor closes.
    await user.click(screen.getByTestId('value-editor-mode-formula'));
    expect(screen.getByTestId('value-editor-page-only')).toBeInTheDocument();
    expect(screen.getByTestId('value-editor-apply')).toBeDisabled();
    await user.type(await screen.findByRole('textbox', { name: /expression/i }), 'estimate * 2');
    await user.type(screen.getByTestId('value-editor-label'), 'Doubled');
    await user.click(screen.getByTestId('value-editor-mode-field'));
    expect(screen.getByTestId('value-editor-label')).toHaveValue('Hours');
    expect(screen.getByLabelText('Format')).toHaveValue('number');
    await user.click(screen.getByTestId('value-editor-mode-formula'));
    expect(screen.getByTestId('value-editor-label')).toHaveValue('Doubled');
    expect(screen.getByRole('textbox', { name: /expression/i })).toHaveValue('estimate * 2');

    // The surface stores no return type: the check's own is taken, and the result is formatted by it.
    await user.type(screen.getByRole('textbox', { name: /expression/i }), ' ');
    await waitFor(() => expect(screen.getByTestId('value-editor-result')).toHaveTextContent('1,234.5'), {
      timeout: 3000,
    });
    const sent = view.server.requests.filter((request) => request.path === '/api/formula-checks');
    expect(sent.at(-1)?.body).toMatchObject({ data: { attributes: { usedBy: 'page-value', returnType: 'NUMBER' } } });

    await user.click(screen.getByTestId('value-editor-mode-field'));
    await user.click(screen.getByTestId('value-editor-apply'));
    expect(stored()).toEqual([{ path: 'estimate', label: 'Hours', format: { kind: 'number' } }]);
  });

  it('stores a string when only a path is set', async () => {
    const user = userEvent.setup();
    renderBlock(<Host initial={[{ path: 'estimate', label: 'Hours', format: { kind: 'number' } }]} />, {
      server: server(),
    });
    await user.click(await screen.findByRole('button', { name: 'Actions for Hours' }));
    await user.click(screen.getByRole('menuitem', { name: 'Format' }));
    await user.clear(await screen.findByTestId('value-editor-label'));
    await user.selectOptions(await screen.findByLabelText('Format'), 'Field default');
    await user.click(screen.getByTestId('value-editor-apply'));
    expect(stored()).toEqual(['estimate']);
  });

  it('a formula from the binder’s footer', async () => {
    const user = userEvent.setup();
    renderBlock(<Host />, { server: server() });
    await user.click(await screen.findByTestId('field-binder-add'));
    await user.click(await screen.findByTestId('field-binder-use-formula'));
    const box = await screen.findByRole('textbox', { name: /expression/i });
    // The tree beside it inserts into the expression.
    await user.click(await screen.findByTestId('field-binder-row-estimate'));
    await waitFor(() => expect(box).toHaveValue('estimate'));
    await user.type(screen.getByTestId('value-editor-label'), 'Total');
    await user.click(screen.getByTestId('value-editor-apply'));
    expect(stored()).toEqual([{ formula: 'estimate', label: 'Total' }]);
  });

  it('paths expand only where the surface reads them', async () => {
    const user = userEvent.setup();
    renderBlock(<Host hops={0} />, { server: server() });
    await user.click(await screen.findByTestId('field-binder-add'));
    await user.click(await screen.findByTestId('field-binder-format'));
    await screen.findByTestId('field-binder-row-owner');
    expect(screen.queryByTestId('field-binder-toggle-owner')).not.toBeInTheDocument();
    // A page's formula reads through a relationship whatever the field may do.
    await user.click(screen.getByTestId('value-editor-mode-formula'));
    expect(await screen.findByTestId('field-binder-toggle-owner')).toBeInTheDocument();
  });

  it('keeps a stored formula that this person may not edit', async () => {
    const entry = { formula: 'estimate * 2', label: 'Doubled' };
    const user = userEvent.setup();
    renderBlock(<Host initial={[entry]} />, { permissions: { ...ALL_ALLOWED, systemPermissions: {} } });
    await user.click(await screen.findByRole('button', { name: 'Actions for Doubled' }));
    expect(screen.queryByRole('menuitem', { name: 'Format' })).not.toBeInTheDocument();
    await user.keyboard('{Escape}');
    await user.click(screen.getByRole('button', { name: 'Titles, Doubled' }));
    expect(screen.queryByRole('textbox', { name: /expression/i })).not.toBeInTheDocument();
    expect(stored()).toEqual([entry]);
  });
});
