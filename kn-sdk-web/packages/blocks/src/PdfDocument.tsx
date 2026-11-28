import { useApi } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { useRef, useState } from 'react';
import { useBlocks } from './context.tsx';

interface Preview {
  name: string;
  pages: string[];
  attachmentId: string;
}

function isPreview(value: unknown): value is Preview {
  if (!value || typeof value !== 'object') return false;
  const preview = value as Partial<Preview>;
  return (
    typeof preview.name === 'string' &&
    typeof preview.attachmentId === 'string' &&
    Array.isArray(preview.pages) &&
    preview.pages.length > 0 &&
    preview.pages.every((page) => typeof page === 'string')
  );
}

export function PdfDocument({ value }: { value: unknown }) {
  const t = useT();
  const api = useApi();
  const { files } = useBlocks();
  const dialog = useRef<HTMLDialogElement>(null);
  const [page, setPage] = useState(0);
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  if (!isPreview(value)) return <span>{t('blocks.pdf.unavailable')}</span>;
  /** The kn-files presigned link (spec p6/04), handed to the host's `Files.save` (ops/ui-portability R34). */
  async function download(id: string, name: string) {
    setPending(true);
    setError('');
    try {
      const response = await api.moduleRoute({
        method: 'POST',
        path: `/${api.slug}/modules/kn-files/attachments/${encodeURIComponent(id)}/download-links`,
        query: [],
        headers: { accept: 'application/vnd.api+json' },
      });
      if (response.status < 200 || response.status >= 300) throw new Error();
      const link = new URL(JSON.parse(new TextDecoder().decode(response.body)).data.attributes.url);
      if (!['https:', 'http:'].includes(link.protocol)) throw new Error();
      await files.save({ name, type: 'application/pdf', data: { url: link.href } });
    } catch {
      setError(t('blocks.pdf.failure'));
    } finally {
      setPending(false);
    }
  }
  return (
    <div className="pdf-document">
      <div className="pdf-actions">
        <span>{value.name}</span>
        <button
          type="button"
          onClick={() => {
            setPage(0);
            setOpen(true);
            dialog.current?.showModal();
          }}
        >
          {t('blocks.pdf.view')}
        </button>
        <button
          type="button"
          data-testid="kn-files-download"
          disabled={pending}
          onClick={() => void download(value.attachmentId, value.name)}
        >
          {t('blocks.pdf.download')}
        </button>
      </div>
      {error && <span role="alert">{error}</span>}
      <dialog ref={dialog} aria-label={value.name} onClose={() => setOpen(false)}>
        {open && (
          <>
            <header className="pdf-actions">
              <strong>{value.name}</strong>
              {value.pages.length > 1 && (
                <>
                  <button type="button" disabled={page === 0} onClick={() => setPage(page - 1)}>
                    {t('blocks.pdf.previous')}
                  </button>
                  <span aria-live="polite">
                    {t('blocks.pdf.page', { current: page + 1, total: value.pages.length })}
                  </span>
                  <button type="button" disabled={page + 1 >= value.pages.length} onClick={() => setPage(page + 1)}>
                    {t('blocks.pdf.next')}
                  </button>
                </>
              )}
              <button type="button" onClick={() => dialog.current?.close()}>
                {t('blocks.pdf.close')}
              </button>
            </header>
            <img
              src={`data:image/webp;base64,${value.pages[page]}`}
              alt={t('blocks.pdf.image', { name: value.name, page: page + 1 })}
            />
          </>
        )}
      </dialog>
    </div>
  );
}
