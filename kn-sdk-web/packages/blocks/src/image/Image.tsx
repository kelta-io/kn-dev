/**
 * `kn.image`, the web renderer (kn-dev spec p2/45 R20–R22, p2/46 R25): draws the core's `src`, or
 * its fallback (an icon and the alt text) in the same box, so a failed load moves nothing. What
 * may load was decided in the core (an `https` URL, or a kn-files attachment's download link) and
 * in the shell's CSP (`img-src`); this renderer adds `referrerpolicy="no-referrer"`, lazy loading
 * and async decoding. An attachment's link is asked for (`show`) when the image comes near the
 * view, and again when a load fails on a link the core marked expired.
 */
import type { RenderModelImage } from '@kn/protocol';
import { Dialog, Icon, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { useSizeClass } from '../layout/useSizeClass.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

const ASPECT_CLASS: Readonly<Record<string, string>> = {
  '1:1': 'aspect-square',
  '4:3': 'aspect-[4/3]',
  '3:2': 'aspect-[3/2]',
  '16:9': 'aspect-video',
};
const SIZE_CLASS: Readonly<Record<string, string>> = {
  sm: 'max-w-48',
  md: 'max-w-sm',
  lg: 'max-w-2xl',
  full: 'max-w-none',
};
const RADIUS_CLASS: Readonly<Record<string, string>> = {
  none: 'rounded-none',
  sm: 'rounded-sm',
  md: 'rounded-md',
  lg: 'rounded-lg',
};

const FALLBACK_MODEL: RenderModelImage = { source: 'url', status: 'fallback', src: null, expired: false, alt: '' };

type Shown = 'loading' | 'loaded' | 'fallback';

function choice(table: Readonly<Record<string, string>>, value: unknown, fallback: string): string {
  return typeof value === 'string' && Object.hasOwn(table, value) ? (table[value] ?? fallback) : fallback;
}

/** `kn.image` in a view: one image with its alt text, or a fallback of the same size. */
export function ImageNode({
  props,
  model = FALLBACK_MODEL,
  dispatch,
}: ViewComponentProps<RenderModelImage>): ReactNode {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  const sizeClass = useSizeClass(box);
  const [loaded, setLoaded] = useState<Shown>('loading');
  const [open, setOpen] = useState(false);
  const { status, src, expired, alt, source } = model;
  const decorative = props.decorative === true;

  // A new src loads again.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the src is what restarts the load.
  useEffect(() => setLoaded('loading'), [src]);

  // An attachment not asked for yet asks when the box comes near the view (R21).
  useEffect(() => {
    if (source !== 'attachment' || status !== 'idle') return undefined;
    const element = box.current;
    if (element === null || typeof IntersectionObserver === 'undefined') {
      dispatch('show');
      return undefined;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          observer.disconnect();
          dispatch('show');
        }
      },
      { rootMargin: '200px' },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [source, status, dispatch]);

  const shown: Shown = status === 'fallback' ? 'fallback' : status === 'ready' && src !== null ? loaded : 'loading';
  const size = sizeClass === 'compact' && (props.size === 'md' || props.size === 'lg') ? 'full' : props.size;
  const aspect = choice(ASPECT_CLASS, props.aspect, '');
  const radius = choice(RADIUS_CLASS, props.radius, 'rounded-none');
  const fit = props.fit === 'contain' ? 'object-contain' : 'object-cover';
  const failed = () => {
    // A link that expired since: ask for a fresh one instead of giving up.
    if (expired) dispatch('show');
    else setLoaded('fallback');
  };

  const image =
    src === null || status !== 'ready' ? null : (
      <img
        src={src}
        alt={decorative ? '' : alt}
        referrerPolicy="no-referrer"
        loading="lazy"
        decoding="async"
        draggable={false}
        onLoad={() => setLoaded('loaded')}
        onError={failed}
        className={`h-full w-full ${fit} ${shown === 'loaded' ? '' : 'invisible'}`}
      />
    );
  const fallback =
    shown === 'fallback' ? (
      <span
        data-testid="kn-image-fallback"
        className="absolute inset-0 flex flex-col items-center justify-center gap-1 bg-surface p-2 text-center text-muted-fg text-sm"
      >
        <Icon name="file" className="h-6 w-6" />
        {decorative || alt === '' ? null : <span>{alt}</span>}
      </span>
    ) : null;
  const inner = (
    <>
      {image}
      {fallback}
    </>
  );
  const zoom = props.zoom === true && !decorative && shown === 'loaded';

  return (
    <div
      ref={box}
      data-testid="kn-image"
      data-state={shown}
      aria-busy={shown === 'loading' ? 'true' : undefined}
      className={`relative w-full overflow-hidden border border-border ${choice(SIZE_CLASS, size, 'max-w-sm')} ${aspect === '' ? (image === null ? 'h-32' : '') : aspect} ${radius}`}
    >
      {zoom ? (
        <button
          type="button"
          aria-label={t('blocks.image.zoom', { alt })}
          className="block h-full w-full cursor-zoom-in"
          onClick={() => {
            if (expired) dispatch('show');
            setOpen(true);
          }}
        >
          {inner}
        </button>
      ) : (
        inner
      )}
      {zoom ? (
        <Dialog open={open} onOpenChange={setOpen} title={alt} testId="kn-image-zoom" className="max-w-[90vw]">
          {src === null ? null : (
            <img
              src={src}
              alt={alt}
              referrerPolicy="no-referrer"
              decoding="async"
              className="max-h-[80vh] w-full object-contain"
            />
          )}
        </Dialog>
      ) : null}
    </div>
  );
}
