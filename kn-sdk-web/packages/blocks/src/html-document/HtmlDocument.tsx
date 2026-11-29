import type { RenderModelHtmlDocument } from '@kn/protocol';
import { Button, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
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

interface FrameProps {
  readonly content: string;
  readonly blocked: number;
  readonly loaded: boolean;
  readonly height: unknown;
  readonly title: string | undefined;
  readonly testId: string;
  readonly onLoadImages: () => void;
}

/**
 * The drawing both entries share: the Load images bar while parked images are blocked, and the
 * frame that can do nothing. Its document is always `frame.ts`'s (the web's own CSP), whoever
 * decided whether images load.
 */
function HtmlFrame({ content, blocked, loaded, height, title, testId, onLoadImages }: FrameProps): ReactNode {
  const t = useT();
  return (
    <div data-testid={testId} className="flex flex-col gap-2">
      {blocked > 0 && !loaded ? (
        <div
          data-testid={`${testId}-remote-images`}
          className="flex flex-wrap items-center gap-2 rounded-md border border-border bg-muted p-2 text-muted-fg text-sm"
        >
          <span>{t('blocks.htmlDocument.remoteImages', { count: blocked })}</span>
          <span>{t('blocks.htmlDocument.remoteImagesWarning')}</span>
          <Button testId={`${testId}-load-images`} variant="secondary" size="sm" onClick={onLoadImages}>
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

/**
 * Server-sanitized HTML in a frame that can do nothing (kn-dev spec p4/16 G8): web only. On a
 * native host the same component is a content-only web view with scripts and network off (Q1).
 * The standalone entry, outside a view: it keeps the Load images choice itself.
 */
export function HtmlDocument({
  content = '',
  blockedImages,
  height,
  title,
  testId = 'html-document',
}: HtmlDocumentProps): ReactNode {
  const blocked =
    typeof blockedImages === 'number' && Number.isInteger(blockedImages) && blockedImages > 0 ? blockedImages : 0;
  // Images load for the document the reader asked about only: another one starts blocked again.
  const [loadedFor, setLoadedFor] = useState<string | null>(null);
  return (
    <HtmlFrame
      content={content}
      blocked={blocked}
      loaded={blocked > 0 && loadedFor === content}
      height={height}
      title={title}
      testId={testId}
      onLoadImages={() => setLoadedFor(content)}
    />
  );
}

/**
 * `kn.html-document` in a view (kn-dev spec p2/46 R25): the core's model says how many images are
 * parked and whether the reader loaded them (`loadImages`); the frame's document is still built
 * here by `frame.ts`, so the web never shows a CSP it did not write.
 */
export function HtmlDocumentNode({
  testId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelHtmlDocument>): ReactNode {
  return (
    <HtmlFrame
      content={typeof props.content === 'string' ? props.content : ''}
      blocked={model?.blockedImages ?? 0}
      loaded={model?.imagesLoaded === true}
      height={model?.height ?? props.height}
      title={typeof props.title === 'string' ? props.title : undefined}
      testId={`${testId}-document`}
      onLoadImages={() => dispatch('loadImages')}
    />
  );
}
