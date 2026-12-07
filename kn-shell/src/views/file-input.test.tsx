// kn-dev spec p6/09 C18: `kn.file-input` reads one file, base64-encodes it into
// `{name, mediaType, content}`, and refuses a file over `maxBytes` before reading it. The file
// comes through the host's `Files` port (kn-dev spec ops/ui-portability R33, R34): a fake here.
import { type CaptureKind, type FilePick, type Files, type PickedFile, RecordForm } from '@kn/blocks';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { jsonApi, list, renderWithShell } from '../testing/shell.tsx';
import {
  effectiveLimit,
  FileInputBlock,
  FileInputEditor,
  fileInputModel,
  mediaTypeOf,
  readFileValue,
} from './fileInput.tsx';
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

/** A picked file of `text`; `read` counts the reads of its bytes. */
function picked(text: string | Uint8Array, name: string, type = '') {
  const data = typeof text === 'string' ? new TextEncoder().encode(text) : text;
  const read = vi.fn(() => Promise.resolve(data));
  const file: PickedFile = { name, type, size: data.length, bytes: read };
  return { file, read };
}

/** A host whose picker answers the queued files, one per pick, and records each pick's options. */
function fakeFiles(queue: PickedFile[], capture?: (kind: CaptureKind) => PickedFile | null) {
  const picks: FilePick[] = [];
  const kinds: CaptureKind[] = [];
  const files: Files = {
    pick: (options) => {
      picks.push(options);
      const next = queue.shift();
      return Promise.resolve(next === undefined ? [] : [next]);
    },
    save: () => Promise.resolve(),
    ...(capture === undefined
      ? {}
      : {
          capture: ({ kind }: { readonly kind: CaptureKind }) => {
            kinds.push(kind);
            return Promise.resolve(capture(kind));
          },
        }),
  };
  return { files, picks, kinds };
}

function editor(
  files: Files,
  options: { readonly accept?: readonly string[]; readonly maxBytes?: number | null } = {},
) {
  const onChange = vi.fn();
  const onBlur = vi.fn();
  const { user, unmount } = renderWithShell(
    <FileInputEditor
      id="field-file"
      field={FIELD}
      value=""
      onChange={onChange}
      onBlur={onBlur}
      disabled={false}
      recordValues={{}}
      {...options}
    />,
    { files },
  );
  return { onChange, onBlur, user, unmount, control: screen.getByTestId('file-input-control') };
}

describe('kn.file-input', () => {
  it('reads a file and base64-encodes it into {name, mediaType, content}', async () => {
    const { file } = picked('id,name\n1,ab\n', 'rows.csv', 'text/csv');
    expect(await readFileValue(file, null)).toEqual({
      ok: true,
      value: { name: 'rows.csv', mediaType: 'text/csv', content: btoa('id,name\n1,ab\n') },
    });
    // Standard base64 with padding.
    expect(await readFileValue(picked('ab', 'a.json', 'application/json').file, 10)).toMatchObject({
      value: { content: 'YWI=' },
    });
    const bytes = new Uint8Array([0, 255, 251, 128, 63]);
    expect(await readFileValue(picked(bytes, 'b.xlsx', XLSX).file, null)).toMatchObject({
      value: { content: 'AP/7gD8=' },
    });

    const { onChange, onBlur, user, control } = editor(fakeFiles([file]).files);
    await user.click(control);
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
    expect(await readFileValue(picked('[]', 'records.json').file, null)).toMatchObject({
      value: { name: 'records.json', mediaType: 'application/json' },
    });
  });

  it('refuses an oversized file before reading', async () => {
    const big = picked('12345', 'rows.csv', 'text/csv');
    expect(await readFileValue(big.file, 4)).toEqual({ ok: false, limit: 4 });

    const { onChange, user, control } = editor(fakeFiles([big.file]).files, { maxBytes: 4 });
    await user.click(control);
    expect(await screen.findByRole('alert')).toHaveTextContent('The file exceeds the limit of 4 bytes.');
    expect(onChange).toHaveBeenCalledWith('');
    expect(big.read).not.toHaveBeenCalled();
    // A file at the limit is read.
    const atLimit = picked('1234', 'rows.csv');
    expect(await readFileValue(atLimit.file, 4)).toMatchObject({ ok: true });
    expect(atLimit.read).toHaveBeenCalledOnce();
  });

  it('passes accept and the limit to the host picker, one file at a time', async () => {
    const host = fakeFiles([]);
    const { user, control } = editor(host.files, { accept: ['text/csv', 'application/json'], maxBytes: 9 });
    expect(screen.getByLabelText(/^File/)).toBe(control);
    await user.click(control);
    expect(host.picks).toEqual([{ accept: ['text/csv', 'application/json'], maxBytes: 9, multiple: false }]);
  });

  it('capture shown only when offered', async () => {
    const none = editor(fakeFiles([]).files, { accept: ['image/png'] });
    expect(screen.queryByTestId('file-input-capture')).toBeNull();
    none.unmount();

    const shot = picked('png', 'shot.png', 'image/png');
    const host = fakeFiles([], () => shot.file);
    const { onChange, user } = editor(host.files, { accept: ['image/png', 'image/jpeg'] });
    await user.click(screen.getByTestId('file-input-capture'));
    await waitFor(() => expect(onChange).toHaveBeenCalled());
    expect(host.kinds).toEqual(['photo']);
    expect(JSON.parse(onChange.mock.calls[0]?.[0] as string)).toMatchObject({
      name: 'shot.png',
      mediaType: 'image/png',
    });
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
    const big = picked('12345', 'big.csv', 'text/csv');
    const small = picked('a,b', 'small.csv', 'text/csv');
    const host = fakeFiles([big.file, small.file]);
    const { user, requests } = renderWithShell(
      <RecordForm
        collection="imports"
        routes={{ list: 'core.app', detail: 'core.app' }}
        sections={
          <FileInputBlock
            testId="view-node-file"
            nodeId="file"
            slotIds={{}}
            dispatch={() => undefined}
            props={{ field: 'file', accept: ['text/csv'], maxBytes: 100, maxBytesSetting: 'bulk.max-file-bytes' }}
            slots={{}}
            on={{}}
            pending={false}
          />
        }
      />,
      {
        files: host.files,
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
    const control = await screen.findByTestId('file-input-control');
    await user.click(control);
    expect(await screen.findByText('The file exceeds the limit of 4 bytes.')).toBeVisible();
    expect(host.picks[0]).toMatchObject({ accept: ['text/csv'], maxBytes: 4 });
    expect(big.read).not.toHaveBeenCalled();
    await user.click(control);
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

  it('drawn by the core, shows its form control model and sends the file as the form change', async () => {
    const small = picked('a,b', 'small.csv', 'text/csv');
    const big = picked('12345', 'big.csv', 'text/csv');
    const host = fakeFiles([big.file, small.file]);
    const dispatch = vi.fn();
    const model = {
      status: 'ready',
      field: 'file',
      label: 'Rows file',
      renderer: 'json',
      value: '',
      error: 'File is required',
      required: true,
      help: null,
      disabled: false,
      span: 1,
    };
    const { user } = renderWithShell(
      <FileInputBlock
        testId="view-node-file"
        nodeId="file"
        slotIds={{}}
        dispatch={dispatch}
        model={model}
        props={{ field: 'file', accept: ['text/csv'], maxBytes: 100, maxBytesSetting: 'bulk.max-file-bytes' }}
        slots={{}}
        on={{}}
        pending={false}
      />,
      { files: host.files, settings: { 'bulk.max-file-bytes': 4 } },
    );
    const block = screen.getByTestId('file-input-block');
    expect(block).toHaveTextContent('Rows file');
    expect(block).toHaveTextContent('File is required');
    await user.click(screen.getByTestId('file-input-control'));
    expect(await screen.findByText('The file exceeds the limit of 4 bytes.')).toBeVisible();
    expect(host.picks[0]).toMatchObject({ accept: ['text/csv'], maxBytes: 4 });
    expect(dispatch).toHaveBeenLastCalledWith('change', { field: 'file', value: '' });
    await user.click(screen.getByTestId('file-input-control'));
    await waitFor(() =>
      expect(dispatch).toHaveBeenLastCalledWith('change', {
        field: 'file',
        value: JSON.stringify({ name: 'small.csv', mediaType: 'text/csv', content: btoa('a,b') }),
      }),
    );
  });

  it('drawn by the core, reads only a ready or unknown control', () => {
    expect(fileInputModel({ status: 'unknown', errorText: 'No such field' })).toEqual({
      status: 'unknown',
      errorText: 'No such field',
    });
    for (const status of ['hidden', 'loading', 'readOnly', 'notApplicable']) {
      expect(fileInputModel({ status, field: 'file' })).toEqual({ status: 'other' });
    }
    const { container } = renderWithShell(
      <FileInputBlock
        testId="view-node-file"
        nodeId="file"
        slotIds={{}}
        dispatch={() => undefined}
        model={{ status: 'hidden' }}
        props={{ field: 'file' }}
        slots={{}}
        on={{}}
        pending={false}
      />,
    );
    expect(container.querySelector('[data-testid="file-input-block"]')).toBeNull();
  });
});
