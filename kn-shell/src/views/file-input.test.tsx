// kn-dev spec p6/09 C18: `kn.file-input` reads one file, base64-encodes it into
// `{name, mediaType, content}`, and refuses a file over `maxBytes` before reading it.
import { RecordForm } from '@kn/blocks';
import { I18nProvider } from '@kn/ui';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { MESSAGES } from '../i18n/messages.ts';
import { jsonApi, list, renderWithShell } from '../testing/shell.tsx';
import { effectiveLimit, FileInputBlock, FileInputEditor, mediaTypeOf, readFileValue } from './fileInput.tsx';
import { SHELL_VIEW_BLOCKS, withShellBlocks } from './shellBlocks.tsx';

const XLSX = 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet';
const FIELD = {
  name: 'file',
  displayName: 'File',
  type: 'JSON',
  required: true,
  unique: false,
  immutable: false,
  isRelationship: false,
  description: null,
  systemMaintained: false,
};

function editor(options: { readonly accept?: readonly string[]; readonly maxBytes?: number | null } = {}) {
  const onChange = vi.fn();
  const onBlur = vi.fn();
  const user = userEvent.setup();
  render(
    <I18nProvider messages={MESSAGES}>
      <FileInputEditor
        id="field-file"
        field={FIELD}
        value=""
        onChange={onChange}
        onBlur={onBlur}
        disabled={false}
        recordValues={{}}
        {...options}
      />
    </I18nProvider>,
  );
  return { onChange, onBlur, user, input: screen.getByTestId('file-input-control') as HTMLInputElement };
}

describe('kn.file-input', () => {
  it('reads a file and base64-encodes it into {name, mediaType, content}', async () => {
    const file = new File(['id,name\n1,ab\n'], 'rows.csv', { type: 'text/csv' });
    expect(await readFileValue(file, null)).toEqual({
      ok: true,
      value: { name: 'rows.csv', mediaType: 'text/csv', content: btoa('id,name\n1,ab\n') },
    });
    // Standard base64 with padding.
    expect(await readFileValue(new File(['ab'], 'a.json', { type: 'application/json' }), 10)).toMatchObject({
      value: { content: 'YWI=' },
    });
    const bytes = new Uint8Array([0, 255, 251, 128, 63]);
    expect(await readFileValue(new File([bytes], 'b.xlsx', { type: XLSX }), null)).toMatchObject({
      value: { content: 'AP/7gD8=' },
    });

    const { onChange, onBlur, user, input } = editor();
    await user.upload(input, file);
    await waitFor(() => expect(onChange).toHaveBeenCalled());
    expect(JSON.parse(onChange.mock.calls[0]?.[0] as string)).toEqual({
      name: 'rows.csv',
      mediaType: 'text/csv',
      content: btoa('id,name\n1,ab\n'),
    });
    expect(onBlur).toHaveBeenCalled();
  });

  it('infers the media type from the extension when the browser gives none', async () => {
    expect(mediaTypeOf({ name: 'rows.CSV', type: '' })).toBe('text/csv');
    expect(mediaTypeOf({ name: 'records.json', type: '' })).toBe('application/json');
    expect(mediaTypeOf({ name: 'sheet.v2.xlsx', type: '' })).toBe(XLSX);
    expect(mediaTypeOf({ name: 'notes.txt', type: '' })).toBe('');
    expect(mediaTypeOf({ name: 'noextension', type: '' })).toBe('');
    expect(mediaTypeOf({ name: 'rows.csv', type: 'application/vnd.ms-excel' })).toBe('application/vnd.ms-excel');
    expect(await readFileValue(new File(['[]'], 'records.json'), null)).toMatchObject({
      value: { name: 'records.json', mediaType: 'application/json' },
    });
  });

  it('refuses a file over maxBytes before reading it', async () => {
    const read = vi.spyOn(Blob.prototype, 'arrayBuffer');
    const reader = vi.spyOn(FileReader.prototype, 'readAsArrayBuffer');
    const big = new File(['12345'], 'rows.csv', { type: 'text/csv' });
    expect(await readFileValue(big, 4)).toEqual({ ok: false, limit: 4 });

    const { onChange, user, input } = editor({ maxBytes: 4 });
    await user.upload(input, big);
    expect(await screen.findByRole('alert')).toHaveTextContent('The file exceeds the limit of 4 bytes.');
    expect(onChange).toHaveBeenCalledWith('');
    expect(read).not.toHaveBeenCalled();
    expect(reader).not.toHaveBeenCalled();
    // A file at the limit is read.
    expect(await readFileValue(new File(['1234'], 'rows.csv'), 4)).toMatchObject({ ok: true });
  });

  it('passes accept through to the input element', () => {
    const { input } = editor({ accept: ['text/csv', 'application/json'] });
    expect(input).toHaveAttribute('type', 'file');
    expect(input).toHaveAttribute('accept', 'text/csv,application/json');
    expect(screen.getByLabelText(/^File/)).toBe(input);
  });

  it('takes the smaller of maxBytes and the setting', () => {
    expect(effectiveLimit(100, 40)).toBe(40);
    expect(effectiveLimit(undefined, 40)).toBe(40);
    expect(effectiveLimit(100, 'x')).toBe(100);
    expect(effectiveLimit(0, 1.5, undefined)).toBeNull();
  });

  it('is a registry entry with its compiled contract, added to every base', () => {
    const entry = SHELL_VIEW_BLOCKS.find((candidate) => candidate.key === 'kn.file-input');
    expect(entry).toMatchObject({ key: 'kn.file-input', version: '1.0.0', bundle: null, slots: [], events: [] });
    expect(withShellBlocks().get('kn.file-input')).toBe(entry);
    expect(withShellBlocks().has('kn.record-form')).toBe(true);
    const base = new Map();
    expect(withShellBlocks(base)).toBe(withShellBlocks(base));
    expect(withShellBlocks(base).get('kn.file-input')).toBe(entry);
  });

  it('sets the record form field, capped by the setting, and the form sends it', async () => {
    const schema = {
      name: 'imports',
      displayName: 'Imports',
      systemCollection: false,
      readOnly: false,
      displayField: 'label',
      fields: [
        { name: 'label', displayName: 'Label', type: 'STRING', required: false },
        { name: 'file', displayName: 'File', type: 'JSON', required: true },
      ],
    };
    const created = { type: 'imports', id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a', attributes: { label: null } };
    const { user, requests } = renderWithShell(
      <RecordForm
        collection="imports"
        routes={{ list: 'core.app', detail: 'core.app' }}
        sections={
          <FileInputBlock
            testId="view-node-file"
            nodeId="file"
            storageKey="t:v:file"
            props={{ field: 'file', accept: ['text/csv'], maxBytes: 100, maxBytesSetting: 'bulk.max-file-bytes' }}
            slots={{}}
            on={{}}
            pending={false}
            form={{}}
          />
        }
      />,
      {
        settings: { 'bulk.max-file-bytes': 4 },
        api: {
          'GET /api/field-types': () =>
            list(
              [
                ['STRING', 'text', 'string'],
                ['JSON', 'json', 'json'],
              ].map(([key, renderer, storageType]) => ({
                type: 'field-types',
                id: key,
                attributes: {
                  key,
                  displayName: key,
                  renderer,
                  formatter: null,
                  storageType,
                  companions: [],
                  active: true,
                },
              })),
              '/api/field-types',
            ),
          'GET /api/collection-definitions/imports': () =>
            jsonApi(200, { data: { type: 'collection-definitions', id: 'imports', attributes: schema } }),
          'POST /api/imports': () => jsonApi(201, { data: created }),
        },
      },
    );
    const input = (await screen.findByTestId('file-input-control')) as HTMLInputElement;
    expect(input).toHaveAttribute('accept', 'text/csv');
    await user.upload(input, new File(['12345'], 'big.csv', { type: 'text/csv' }));
    expect(await screen.findByText('The file exceeds the limit of 4 bytes.')).toBeVisible();
    await user.upload(input, new File(['a,b'], 'small.csv', { type: 'text/csv' }));
    expect(await screen.findByText('Chosen: small.csv')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(requests.some((request) => request.method === 'POST')).toBe(true));
    const post = requests.find((request) => request.method === 'POST');
    const body = post?.body as { readonly data?: { readonly attributes?: Readonly<Record<string, unknown>> } };
    expect(body.data?.attributes?.file).toEqual({
      name: 'small.csv',
      mediaType: 'text/csv',
      content: btoa('a,b'),
    });
  });
});
