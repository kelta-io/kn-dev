import { fileNameOf } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Badge, Button, ErrorMessage, Skeleton, useMessages, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { ConfirmDialog } from '../ConfirmDialog.tsx';
import { useBlocks } from '../context.tsx';
import { JSON_API, parseAnswer, routeFor, routePath } from '../module-route-button/call.ts';
import { errorMessageKey, firstError, redirectTarget } from '../module-route-button/redirect.ts';
import { useViewSource } from '../view-runtime/sourcePort.ts';
import { useStateEntry } from '../view-runtime/statePort.ts';
import { type CellFormat, formatCell, type RowPath, statusTone, valueAt } from './format.ts';

/** An answer of a row action's call is small: an error document or a redirect. */
const MAX_ANSWER_BYTES = 65_536;

/** The largest file a save reads into memory before it hands it to the host's `Files`. */
export const MAX_SAVE_BYTES = 268_435_456;

/** A save's file name when the answer names none: from `fileName`'s path into the row. */
const DEFAULT_FILE_NAME: RowPath = ['attributes', 'name'];

export interface DataTableColumn {
  readonly label: string;
  /** A path into the row. */
  readonly path: RowPath;
  readonly format?: CellFormat | undefined;
}

export interface DataTableNavigate {
  readonly kind: 'navigate';
  readonly label: string;
  /** A `ui-routes` name. */
  readonly route: string;
  /** Each route param, from a path into the row. */
  readonly params?: Readonly<Record<string, RowPath>> | undefined;
}

export interface DataTableModuleRoute {
  readonly kind: 'moduleRoute';
  readonly label: string;
  readonly module: string;
  readonly route: string;
  /** `POST` (the default) or `DELETE`; `GET` only with `save`. */
  readonly method?: 'GET' | 'POST' | 'DELETE' | undefined;
  /**
   * A `GET` whose answer is a file: its bytes are handed to the host's `Files.save`, named by the
   * answer's `Content-Disposition`, else by `fileName`'s path into the row.
   */
  readonly save?: boolean | undefined;
  /** A save's fallback file name, a path into the row; default `["attributes", "name"]`. */
  readonly fileName?: RowPath | undefined;
  /** A `POST`'s JSON:API `data.type`; without it a `POST` sends no body. */
  readonly type?: string | undefined;
  /** One path into the row per `*` segment of the route's path, in order. */
  readonly params?: readonly RowPath[] | undefined;
  /** A message key: asked before the call when set. */
  readonly confirm?: string | undefined;
}

export type DataTableAction = DataTableNavigate | DataTableModuleRoute;

export interface DataTableProps {
  /** A declared view source; its result's `data` list is the rows. */
  readonly source: string;
  readonly columns: readonly DataTableColumn[];
  /** The path of a row's key; default `["id"]`. */
  readonly rowKey?: RowPath | undefined;
  /** A string state entry: choosing a row writes its key. */
  readonly select?: string | undefined;
  readonly rowActions?: readonly DataTableAction[] | undefined;
  /** The accessible name of the table. */
  readonly label?: string | undefined;
  /** A message key shown with no rows. */
  readonly empty?: string | undefined;
  readonly testId?: string | undefined;
}

const DEFAULT_KEY: RowPath = ['id'];

function keyText(value: unknown): string | null {
  if (typeof value === 'string' && value !== '') {
    return value;
  }
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : null;
}

/**
 * A table of any source's rows (kn-dev spec p4/16 G2): `query` or `module-route`. Columns are
 * data (a label, a path into the row, a format); cells are plain text. "Load more" follows the
 * source's `links.next` and appends. A row action navigates with params from the row, or calls a
 * module route as the user with the rules of `kn.module-route-button`: confirm when asked, reread
 * the page's sources after a `2xx`, go to a declared redirect, or show the module's message. A
 * `save` action `GET`s a file through the same call and hands its bytes to the host's `Files`
 * (kn-dev spec ops/ui-portability R33); a non-`2xx`, a cut-off or a failed transfer saves nothing.
 */
export function DataTable({
  source,
  columns,
  rowKey = DEFAULT_KEY,
  select,
  rowActions = [],
  label,
  empty,
  testId = 'data-table',
}: DataTableProps): ReactNode {
  const t = useT();
  const port = useViewSource();
  const selection = useStateEntry(select ?? '');
  const status = port?.status(source) ?? { kind: 'missing' as const };
  if (status.kind === 'pending') {
    return (
      <div data-testid={testId} aria-busy="true" className="flex flex-col gap-2">
        <Skeleton testId={`${testId}-loading`} className="h-8 w-full" />
        <Skeleton className="h-8 w-full" />
      </div>
    );
  }
  if (status.kind === 'error') {
    return (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.dataTable.failed')}
        onRetry={() => port?.retry(source)}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  const data =
    status.kind === 'value' && typeof status.value === 'object' && status.value !== null
      ? (status.value as { data?: unknown }).data
      : undefined;
  const rows = Array.isArray(data) ? data : [];
  const paging = port?.paging(source) ?? { more: false, loading: false, failed: false };
  const width = columns.length + (rowActions.length > 0 ? 1 : 0);
  return (
    <div data-testid={testId} className="flex flex-col gap-2 overflow-x-auto">
      <table aria-label={label} className="w-full border-collapse text-sm">
        <thead>
          <tr>
            {columns.map((column, index) => (
              <th
                // biome-ignore lint/suspicious/noArrayIndexKey: columns are a fixed list of the definition
                key={index}
                scope="col"
                className="border-border border-b px-3 py-2 text-left font-medium text-muted-fg"
              >
                {column.label}
              </th>
            ))}
            {rowActions.length > 0 ? (
              <th scope="col" className="border-border border-b px-3 py-2">
                <span className="sr-only">{t('blocks.dataTable.actions')}</span>
              </th>
            ) : null}
          </tr>
        </thead>
        <tbody>
          {rows.length === 0 ? (
            <tr>
              <td colSpan={width} data-testid={`${testId}-empty`} className="px-3 py-6 text-center text-muted-fg">
                {t(empty ?? 'blocks.dataTable.empty')}
              </td>
            </tr>
          ) : (
            rows.map((row: unknown, index) => {
              const key = keyText(valueAt(row, rowKey));
              const chosen = select !== undefined && key !== null && selection.value === key;
              return (
                <tr
                  key={key ?? `#${index}`}
                  data-testid={`${testId}-row`}
                  aria-selected={select === undefined ? undefined : chosen}
                  className={chosen ? 'bg-primary/10' : undefined}
                >
                  {columns.map((column, at) => {
                    const text = formatCell(valueAt(row, column.path), column.format ?? 'text');
                    return (
                      // biome-ignore lint/suspicious/noArrayIndexKey: columns are a fixed list of the definition
                      <td key={at} className="border-border border-b px-3 py-2">
                        {at === 0 && select !== undefined && key !== null ? (
                          <button
                            type="button"
                            data-testid={`${testId}-select`}
                            aria-pressed={chosen}
                            className="text-left text-primary underline-offset-2 hover:underline"
                            onClick={() => selection.write(key)}
                          >
                            {text === '' ? key : text}
                          </button>
                        ) : column.format === 'status' && text !== '' ? (
                          <Badge tone={statusTone(text)}>{text}</Badge>
                        ) : (
                          text
                        )}
                      </td>
                    );
                  })}
                  {rowActions.length > 0 ? (
                    <td className="border-border border-b px-3 py-2">
                      <div className="flex flex-wrap justify-end gap-2">
                        {rowActions.map((action, at) => (
                          // biome-ignore lint/suspicious/noArrayIndexKey: actions are a fixed list of the definition
                          <RowAction key={at} action={action} row={row} testId={`${testId}-action`} />
                        ))}
                      </div>
                    </td>
                  ) : null}
                </tr>
              );
            })
          )}
        </tbody>
      </table>
      {paging.more || paging.loading || paging.failed ? (
        <div className="flex items-center gap-2">
          <Button
            testId={`${testId}-more`}
            variant="secondary"
            size="sm"
            disabled={paging.loading}
            aria-busy={paging.loading}
            onClick={() => port?.loadMore(source)}
          >
            {t('blocks.dataTable.loadMore')}
          </Button>
          {paging.failed ? (
            <span role="alert" className="text-danger text-sm">
              {t('blocks.dataTable.moreFailed')}
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** A row value as a file name: text with no path separator or control character, else null. */
export function safeFileName(value: unknown): string | null {
  if (typeof value !== 'string') {
    return null;
  }
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it drops.
  const name = value.replace(/[\u0000-\u001f\u007f/\\]/g, '').trim();
  return name === '' || name === '.' || name === '..' ? null : name;
}

function RowAction({
  action,
  row,
  testId,
}: {
  readonly action: DataTableAction;
  readonly row: unknown;
  readonly testId: string;
}): ReactNode {
  return action.kind === 'navigate' ? (
    <NavigateAction action={action} row={row} testId={testId} />
  ) : (
    <ModuleRouteAction action={action} row={row} testId={testId} />
  );
}

function NavigateAction({
  action,
  row,
  testId,
}: {
  readonly action: DataTableNavigate;
  readonly row: unknown;
  readonly testId: string;
}): ReactNode {
  const { navigation } = useBlocks();
  const params: Record<string, string> = {};
  for (const [name, path] of Object.entries(action.params ?? {})) {
    const value = keyText(valueAt(row, path));
    if (value === null) {
      // A param the row lacks: no link that would land on the wrong record.
      return null;
    }
    params[name] = value;
  }
  return (
    <Button testId={testId} variant="ghost" size="sm" onClick={() => navigation.navigate(action.route, params)}>
      {action.label}
    </Button>
  );
}

function ModuleRouteAction({
  action,
  row,
  testId,
}: {
  readonly action: DataTableModuleRoute;
  readonly row: unknown;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const messages = useMessages();
  const client = useApi();
  const port = useViewSource();
  const { moduleRoutes, navigation, files } = useBlocks();
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const save = action.save === true;
  const method = action.method ?? (save ? 'GET' : 'POST');
  // A save is a `GET`, and a `GET` is only a save.
  const route = save !== (method === 'GET') ? null : routeFor(moduleRoutes, action.module, action.route, method);
  const path =
    route === null
      ? null
      : routePath(
          client.slug,
          route,
          (action.params ?? []).map((param) => valueAt(row, param)),
        );
  // Not listed for this user, or the row lacks a param: no control.
  if (route === null || path === null) {
    return null;
  }
  const found = route;
  const target = path;

  async function call(): Promise<void> {
    if (inFlight.current) {
      return;
    }
    inFlight.current = true;
    setBusy(true);
    setError(null);
    if (save) {
      setError(await saveFile());
      inFlight.current = false;
      setBusy(false);
      return;
    }
    try {
      const body = method === 'POST' && action.type !== undefined ? { data: { type: action.type } } : undefined;
      const answer = await client.moduleRoute({
        method,
        path: target,
        headers: {
          accept: JSON_API,
          'idempotency-key': crypto.randomUUID(),
          ...(body === undefined ? {} : { 'content-type': JSON_API }),
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        maxBodyBytes: MAX_ANSWER_BYTES,
      });
      const document = parseAnswer(answer.body);
      if (answer.status >= 200 && answer.status <= 299) {
        if (found.answer?.kind === 'redirect') {
          const attributes = (document as { data?: { attributes?: { url?: unknown } } } | null)?.data?.attributes;
          const url = redirectTarget(attributes?.url, found);
          if (url !== null) {
            navigation.openExternal({ url, newTab: false });
            inFlight.current = false;
            setBusy(false);
            return;
          }
        } else {
          port?.reread();
          inFlight.current = false;
          setBusy(false);
          return;
        }
      } else {
        const { code, detail } = firstError(document);
        const key = code === null ? null : errorMessageKey(found.module, code);
        const shown = key !== null && Object.hasOwn(messages, key) ? t(key) : detail;
        if (shown !== null) {
          setError(shown);
          inFlight.current = false;
          setBusy(false);
          return;
        }
      }
    } catch {
      // A refused, timed-out or failed call: the generic message below.
    }
    setError(t('blocks.moduleRoute.failed'));
    inFlight.current = false;
    setBusy(false);
  }

  /** One `GET` of the file, saved through the host; the message to show, or null after a save. */
  async function saveFile(): Promise<string | null> {
    try {
      const answer = await client.moduleRoute({ method: 'GET', path: target, maxBodyBytes: MAX_SAVE_BYTES });
      if (answer.status < 200 || answer.status > 299) {
        const { code, detail } = firstError(parseAnswer(answer.body));
        const key = code === null ? null : errorMessageKey(found.module, code);
        return (key !== null && Object.hasOwn(messages, key) ? t(key) : detail) ?? t('blocks.moduleRoute.failed');
      }
      const name =
        fileNameOf(answer.headers.get('Content-Disposition')) ??
        safeFileName(valueAt(row, action.fileName ?? DEFAULT_FILE_NAME)) ??
        t('blocks.dataTable.fileName');
      const type = answer.headers.get('Content-Type')?.split(';')[0]?.trim() ?? '';
      await files.save({ name, type, data: new Uint8Array(answer.body) });
      return null;
    } catch {
      // A refused, cut-off, timed-out or failed transfer saves nothing.
      return t('blocks.moduleRoute.failed');
    }
  }

  return (
    <span className="inline-flex flex-col items-end gap-1">
      <Button
        testId={testId}
        variant="ghost"
        size="sm"
        disabled={busy}
        aria-busy={busy}
        onClick={() => {
          if (action.confirm === undefined) {
            void call();
          } else {
            setAsking(true);
          }
        }}
      >
        {action.label}
      </Button>
      {error === null ? null : (
        <span role="alert" data-testid={`${testId}-error`} className="text-danger text-xs">
          {error}
        </span>
      )}
      {action.confirm === undefined ? null : (
        <ConfirmDialog
          open={asking}
          onOpenChange={setAsking}
          title={action.label}
          description={t(action.confirm)}
          confirmLabel={action.label}
          onConfirm={call}
        />
      )}
    </span>
  );
}
