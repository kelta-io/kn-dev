import { useApi } from '@kn/sdk/react';
import { Button, useMessages, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { JSON_API, parseAnswer, routeFor, routePath } from '../module-route-button/call.ts';
import { errorMessageKey, firstError } from '../module-route-button/redirect.ts';
import { useViewSource } from '../view-runtime/sourcePort.ts';
import { declaredType, putFile, sha256Hex, uploadLink } from './upload.ts';

/** A create's or a completion's answer is one resource: small. */
const MAX_ANSWER_BYTES = 65_536;

export interface UploadButtonProps {
  readonly module: string;
  /** The route that creates the file's row and answers `meta.upload` (a `POST`). */
  readonly route: string;
  /** The route that completes it (a `POST`, its one `*` the created id). */
  readonly complete: string;
  /** The JSON:API `data.type` of the create. */
  readonly type: string;
  readonly label: string;
  /** More attributes of the create, such as the record the file belongs to. */
  readonly attributes?: Readonly<Record<string, string | number | boolean | null>> | undefined;
  /** The file chooser's `accept` list. */
  readonly accept?: string | undefined;
  readonly testId?: string | undefined;
}

type Failure = { readonly message: string } | null;

/**
 * Uploads one file to a module's object storage (kn-dev spec p4/16 G7). The user picks a file; the
 * block hashes it, creates its row through the module's route as the user, `PUT`s the bytes
 * straight to the link the answer gives (`presigned-upload.v1`), then calls the complete route and
 * rereads the page's sources. A file over the answer's `maxBytes` is refused before any byte is
 * sent. Shown only when the UI manifest lists both routes for this user.
 */
export function UploadButton({
  module,
  route,
  complete,
  type,
  label,
  attributes,
  accept,
  testId = 'upload-button',
}: UploadButtonProps): ReactNode {
  const t = useT();
  const messages = useMessages();
  const client = useApi();
  const port = useViewSource();
  const { moduleRoutes } = useBlocks();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure>(null);
  const [done, setDone] = useState<string | null>(null);
  const create = routeFor(moduleRoutes, module, route, 'POST');
  const finish = routeFor(moduleRoutes, module, complete, 'POST');
  const createPath = create === null ? null : routePath(client.slug, create, []);
  if (create === null || finish === null || createPath === null) {
    return null;
  }
  const finishRoute = finish;
  const target = createPath;

  const moduleMessage = (document: unknown): string | null => {
    const { code, detail } = firstError(document);
    const key = code === null ? null : errorMessageKey(module, code);
    return key !== null && Object.hasOwn(messages, key) ? t(key) : detail;
  };

  async function upload(file: File): Promise<void> {
    setBusy(true);
    setFailure(null);
    setDone(null);
    try {
      const facts = {
        name: file.name,
        size: file.size,
        declaredType: declaredType(file),
        sha256: await sha256Hex(file),
      };
      const created = await client.moduleRoute({
        method: 'POST',
        path: target,
        headers: { 'content-type': JSON_API, accept: JSON_API, 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({ data: { type, attributes: { ...(attributes ?? {}), ...facts } } }),
        maxBodyBytes: MAX_ANSWER_BYTES,
      });
      const document = parseAnswer(created.body);
      if (created.status < 200 || created.status > 299) {
        setFailure({ message: moduleMessage(document) ?? t('blocks.upload.failed') });
        return;
      }
      const id = (document as { data?: { id?: unknown } } | null)?.data?.id;
      const link = uploadLink(document);
      const finishPath = routePath(client.slug, finishRoute, [id]);
      if (link === null || finishPath === null) {
        setFailure({ message: t('blocks.upload.failed') });
        return;
      }
      if (link.maxBytes !== null && file.size > link.maxBytes) {
        setFailure({ message: t('blocks.upload.tooLarge') });
        return;
      }
      if (!(await putFile(link, file))) {
        setFailure({ message: t('blocks.upload.failed') });
        return;
      }
      const completed = await client.moduleRoute({
        method: 'POST',
        path: finishPath,
        headers: { accept: JSON_API, 'idempotency-key': crypto.randomUUID() },
        maxBodyBytes: MAX_ANSWER_BYTES,
      });
      if (completed.status < 200 || completed.status > 299) {
        setFailure({ message: moduleMessage(parseAnswer(completed.body)) ?? t('blocks.upload.failed') });
        return;
      }
      setDone(t('blocks.upload.done', { name: file.name }));
      port?.reread();
    } catch {
      setFailure({ message: t('blocks.upload.failed') });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-col items-start gap-2">
      <input
        ref={input}
        data-testid={`${testId}-input`}
        type="file"
        className="sr-only"
        tabIndex={-1}
        aria-hidden
        {...(accept === undefined ? {} : { accept })}
        onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          event.currentTarget.value = '';
          if (file !== undefined) {
            void upload(file);
          }
        }}
      />
      <Button testId={testId} disabled={busy} aria-busy={busy} onClick={() => input.current?.click()}>
        {busy ? t('blocks.upload.uploading') : label}
      </Button>
      {failure === null ? null : (
        <p role="alert" data-testid={`${testId}-error`} className="text-danger text-sm">
          {failure.message}
        </p>
      )}
      {done === null ? null : (
        <p role="status" data-testid={`${testId}-done`} className="text-muted-fg text-sm">
          {done}
        </p>
      )}
    </div>
  );
}
