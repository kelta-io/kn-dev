// `kn.file-input` (kn-dev spec p6/09 C18): a record form field that reads one file the user picks
// and sets the field to `{name, mediaType, content}`, `content` the file's bytes in standard base64
// with padding (RFC 4648 §4). The file comes through the host's `Files` port (kn-dev spec
// ops/ui-portability R33, R34): a pick, or a capture where the host offers one. A file over
// `maxBytes` (or over the `client` setting `maxBytesSetting` names, the smaller wins) is refused
// from its size, before a byte is read, with the words of the server's `422`. The form sends the
// value through the shell's API client like any other field; the server stays the judge of size
// and type. Generic: any form that sends a small file as an attribute may place it.
import {
  captureKind,
  type FieldEditor,
  type FieldEditorProps,
  overLimit,
  type PickedFile,
  useBlocks,
  useRecordForm,
} from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { Button, ErrorMessage, Field, Icon, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { useShell } from '../shell/context.tsx';

/** What the field holds once a file is read. */
export interface FileValue {
  readonly name: string;
  readonly mediaType: string;
  readonly content: string;
}

/** The media type of a file the browser gives none, by its extension; `''` when unknown. */
const BY_EXTENSION: Readonly<Record<string, string>> = {
  csv: 'text/csv',
  json: 'application/json',
  xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
};

/** The file's `type`, else the media type of its extension, else `''`. */
export function mediaTypeOf(file: Pick<PickedFile, 'name' | 'type'>): string {
  if (file.type !== '') return file.type;
  const dot = file.name.lastIndexOf('.');
  return dot < 0 ? '' : (BY_EXTENSION[file.name.slice(dot + 1).toLowerCase()] ?? '');
}

/** Standard base64 with padding of `bytes`, in chunks so a large file never overflows the stack. */
export function base64Of(bytes: Uint8Array): string {
  const CHUNK = 0x8000;
  let binary = '';
  for (let at = 0; at < bytes.length; at += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(at, at + CHUNK));
  }
  return btoa(binary);
}

/** The smallest of the limits that are positive integers; `null` when none is. */
export function effectiveLimit(...limits: readonly unknown[]): number | null {
  const valid = limits.filter((limit): limit is number => Number.isInteger(limit) && (limit as number) >= 1);
  return valid.length === 0 ? null : Math.min(...valid);
}

export type FileRead =
  | { readonly ok: true; readonly value: FileValue }
  | { readonly ok: false; readonly limit: number };

/** Reads `file` into its value; a file over `maxBytes` is refused from its size, before any read. */
export async function readFileValue(file: PickedFile, maxBytes: number | null): Promise<FileRead> {
  if (maxBytes !== null && overLimit(file, maxBytes)) {
    return { ok: false, limit: maxBytes };
  }
  const content = base64Of(await file.bytes());
  return { ok: true, value: { name: file.name, mediaType: mediaTypeOf(file), content } };
}

/** The name of the file the control value holds, if it holds one. */
function chosenName(value: unknown): string | null {
  if (typeof value !== 'string' || value === '') return null;
  try {
    const parsed: unknown = JSON.parse(value);
    if (typeof parsed === 'object' && parsed !== null && 'name' in parsed && typeof parsed.name === 'string') {
      return parsed.name;
    }
  } catch {
    // Not a value this control wrote.
  }
  return null;
}

export interface FileInputOptions {
  /** The media types the picker offers (`accept`); the server checks the type either way. */
  readonly accept?: readonly string[] | undefined;
  /** The largest file the control reads, in bytes. */
  readonly maxBytes?: number | null | undefined;
}

/**
 * The field editor: a file picker in place of the field's control, and a capture button when the
 * host offers one. The control value is the JSON text of `{name, mediaType, content}` (a `JSON`
 * field's control value is its text), `''` when no file is chosen or the chosen one was refused.
 */
export function FileInputEditor({
  field,
  recordValues: _recordValues,
  ...rest
}: FieldEditorProps & FileInputOptions): ReactNode {
  return <FilePicker {...rest} label={field.displayName || field.name} required={field.required === true} />;
}

interface FilePickerProps extends FileInputOptions {
  readonly id: string;
  readonly label: string;
  readonly required: boolean;
  readonly value: unknown;
  readonly onChange: (value: string) => void;
  readonly onBlur: () => void;
  readonly error?: string | null | undefined;
  readonly disabled: boolean;
}

/** The picker itself, for the standalone form's editor and the core's control model alike. */
function FilePicker({
  id,
  label,
  required,
  value,
  onChange,
  onBlur,
  error,
  disabled,
  accept,
  maxBytes = null,
}: FilePickerProps): ReactNode {
  const t = useT();
  const { files } = useBlocks();
  const [refused, setRefused] = useState<number | null>(null);
  const [reading, setReading] = useState(false);
  const name = chosenName(value);
  const types = accept ?? [];

  async function choose(chosen: Promise<PickedFile | undefined>): Promise<void> {
    let file: PickedFile | undefined;
    try {
      file = await chosen;
    } catch {
      file = undefined;
    }
    if (file === undefined) return;
    setReading(true);
    try {
      const read = await readFileValue(file, maxBytes);
      if (read.ok) {
        setRefused(null);
        onChange(JSON.stringify(read.value));
      } else {
        setRefused(read.limit);
        onChange('');
      }
    } finally {
      setReading(false);
      onBlur();
    }
  }

  const pick = (): Promise<PickedFile | undefined> =>
    files.pick({ accept: types, maxBytes, multiple: false }).then((picked) => picked[0]);
  const capture = files.capture?.bind(files);

  const shown = refused === null ? (error ?? undefined) : t('shell.fileInput.tooLarge', { limit: refused });
  return (
    <Field
      id={id}
      label={label}
      description={
        reading ? t('shell.fileInput.reading') : name === null ? undefined : t('shell.fileInput.chosen', { name })
      }
      error={shown}
      required={required}
      testId="file-input"
    >
      {(control) => (
        <div className="flex flex-wrap gap-2">
          <Button
            id={control.id}
            aria-describedby={control['aria-describedby']}
            variant="secondary"
            disabled={disabled || reading}
            onClick={() => void choose(pick())}
            testId="file-input-control"
          >
            <Icon name="file" />
            {t('shell.fileInput.choose')}
          </Button>
          {capture === undefined ? null : (
            <Button
              variant="secondary"
              disabled={disabled || reading}
              onClick={() => void choose(capture({ kind: captureKind(types) }).then((file) => file ?? undefined))}
              testId="file-input-capture"
            >
              {t('shell.fileInput.capture')}
            </Button>
          )}
        </div>
      )}
    </Field>
  );
}

/** The core's model of the node (`kn.record-control`'s, kn-dev spec p6/09 C18), as this block reads it. */
export type FileInputModel =
  | {
      readonly status: 'ready';
      readonly field: string;
      readonly label: string;
      readonly value: unknown;
      readonly error: string | null;
      readonly required: boolean;
      readonly disabled: boolean;
    }
  | { readonly status: 'unknown'; readonly errorText: string }
  | { readonly status: 'other' };

/** Reads the core's model; anything but a ready or unknown control draws nothing. */
export function fileInputModel(model: Readonly<Record<string, unknown>>): FileInputModel {
  if (model.status === 'unknown') {
    return { status: 'unknown', errorText: typeof model.errorText === 'string' ? model.errorText : '' };
  }
  if (model.status !== 'ready' || typeof model.field !== 'string') return { status: 'other' };
  return {
    status: 'ready',
    field: model.field,
    label: typeof model.label === 'string' ? model.label : model.field,
    value: model.value,
    error: typeof model.error === 'string' ? model.error : null,
    required: model.required === true,
    disabled: model.disabled === true,
  };
}

/** The limits the props and the `client` setting `maxBytesSetting` names give. */
function useOptions(props: Readonly<Record<string, unknown>>): { accept: string; maxBytes: number | null } {
  const { settings } = useShell();
  const accept = Array.isArray(props.accept)
    ? props.accept.filter((item): item is string => typeof item === 'string').join(',')
    : '';
  const setting = typeof props.maxBytesSetting === 'string' ? settings[props.maxBytesSetting] : undefined;
  return { accept, maxBytes: effectiveLimit(props.maxBytes, setting) };
}

/**
 * The view block. Drawn by the core (a view's `kn.record-form`), its model is its form's control
 * of `field`, as `kn.record-control`'s is: the picker shows its value and error, and a chosen file
 * is the form's `change {field, value}`. Inside the standalone `RecordForm`, it is the `field`
 * prop's control with the file picker in its place. Outside a form, or on a field the collection
 * lacks, it says so; on a field the caller may not change it shows nothing, as `kn.record-control`
 * does.
 */
export function FileInputBlock({ props, model, dispatch }: ViewComponentProps): ReactNode {
  return model === undefined ? (
    <FormFileInput props={props} />
  ) : (
    <CoreFileInput props={props} model={fileInputModel(model)} dispatch={dispatch} />
  );
}

function CoreFileInput({
  props,
  model,
  dispatch,
}: {
  readonly props: Readonly<Record<string, unknown>>;
  readonly model: FileInputModel;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const { accept, maxBytes } = useOptions(props);
  if (model.status === 'unknown') {
    return <ErrorMessage testId="file-input-unknown" title={model.errorText} />;
  }
  if (model.status !== 'ready') return null;
  const { field } = model;
  return (
    <div data-testid="file-input-block">
      <FilePicker
        id={`record-field-${field}`}
        label={model.label}
        required={model.required}
        value={model.value}
        onChange={(value) => dispatch('change', { field, value })}
        onBlur={() => undefined}
        error={model.error}
        disabled={model.disabled}
        accept={accept === '' ? [] : accept.split(',')}
        maxBytes={maxBytes}
      />
    </div>
  );
}

function FormFileInput({ props }: { readonly props: Readonly<Record<string, unknown>> }): ReactNode {
  const t = useT();
  const { accept, maxBytes } = useOptions(props);
  const form = useRecordForm();
  const name = typeof props.field === 'string' ? props.field : '';
  const field = form?.editable.find((candidate) => candidate.name === name);
  if (form === null || field === undefined) {
    return form?.schema.fields.some((candidate) => candidate.name === name) === true ? null : (
      <ErrorMessage testId="file-input-unknown" title={t('blocks.record.unknownField')} />
    );
  }
  return <div data-testid="file-input-block">{form.control(field, editorFor(accept, maxBytes))}</div>;
}

/** One editor component per options, so a re-render keeps the mounted control and its state. */
const EDITORS = new Map<string, FieldEditor>();

function editorFor(accept: string, maxBytes: number | null): FieldEditor {
  const key = `${accept}\n${maxBytes ?? ''}`;
  let editor = EDITORS.get(key);
  if (editor === undefined) {
    const types = accept === '' ? [] : accept.split(',');
    editor = (props: FieldEditorProps) => <FileInputEditor {...props} accept={types} maxBytes={maxBytes} />;
    EDITORS.set(key, editor);
  }
  return editor;
}
