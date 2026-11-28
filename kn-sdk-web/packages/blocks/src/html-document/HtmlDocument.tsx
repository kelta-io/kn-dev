import { Button, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { frameDocument, frameHeight } from './frame.ts';

export interface HtmlDocumentProps {
  /** The server's sanitized HTML: content shown in the frame, never styling of the page. */
  readonly content?: string | undefined;
  /** How many remote images the sanitizer parked as `data-kn-remote-src`. */
  readonly blockedImages?: number | undefined;
  /** The frame's fixed height in pixels. */
  readonly height?: number | undefined;
  /** The frame's accessible title. */
  readonly title?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * Server-sanitized HTML in a frame that can do nothing (kn-dev spec p4/16 G8): web only. On a
 * native host the same component is a content-only web view with scripts and network off (Q1).
 */
export function HtmlDocument({
  content = '',
  blockedImages,
  height,
  title,
  testId = 'html-document',
}: HtmlDocumentProps): ReactNode {
  const t = useT();
  const blocked =
    typeof blockedImages === 'number' && Number.isInteger(blockedImages) && blockedImages > 0 ? blockedImages : 0;
  // Images load for the document the reader asked about only: another one starts blocked again.
  const [loadedFor, setLoadedFor] = useState<string | null>(null);
  const loaded = blocked > 0 && loadedFor === content;
  return (
    <div data-testid={testId} className="flex flex-col gap-2">
      {blocked > 0 && !loaded ? (
        <div
          data-testid={`${testId}-remote-images`}
          className="flex flex-wrap items-center gap-2 rounded-md border border-border bg-muted p-2 text-muted-fg text-sm"
        >
          <span>{t('blocks.htmlDocument.remoteImages', { count: blocked })}</span>
          <span>{t('blocks.htmlDocument.remoteImagesWarning')}</span>
          <Button testId={`${testId}-load-images`} variant="secondary" size="sm" onClick={() => setLoadedFor(content)}>
            {t('blocks.htmlDocument.loadImages')}
          </Button>
        </div>
      ) : null}
      <iframe
        data-testid={`${testId}-frame`}
        title={title ?? t('blocks.htmlDocument.frameTitle')}
        sandbox=""
        referrerPolicy="no-referrer"
        srcDoc={frameDocument(content, loaded)}
        height={frameHeight(height)}
        className="w-full rounded-md border border-border bg-surface"
      />
    </div>
  );
}
