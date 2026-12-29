// One page of the PDF with a box per field (kn-dev spec p6/17 R37). The image is core's; a box is
// placed in PDF points and drawn in percent of the page, so any width shows the same place.
//
// - Pointer: drag a box to move it, its corner to resize it, an empty part of the page to draw one.
// - Keyboard: one tab stop, the selected box (else the page's first). Arrows move it by a point,
//   Shift+Arrow resizes it.
import { useT } from '@kn/ui';
import {
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useEffect,
  useRef,
  useState,
} from 'react';
import { useEditor } from '../documents/editors.tsx';
import { type Path, pointerOf, within } from '../documents/model.ts';
import { PageImage, type PreviewPage } from '../documents/Preview.tsx';
import { type FormBox, movePlace, onPage, type PageSize, type Place, resizePlace, type Unmapped } from './model.ts';

/** How far a pointer moves, in pixels, before a press is a drag. */
const SLOP = 3;
/** The smallest box a pointer draws, in points. */
const DRAWN_MIN = 4;

const ARROWS: Readonly<Record<string, readonly [number, number]>> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

type Drag =
  | {
      readonly mode: 'move' | 'size';
      readonly path: Path;
      readonly place: Place;
      readonly x: number;
      readonly y: number;
    }
  | { readonly mode: 'draw'; readonly x: number; readonly y: number };

export interface PageCanvasProps {
  readonly size: PageSize;
  readonly image: PreviewPage | undefined;
  readonly boxes: readonly FormBox[];
  readonly unmapped: readonly Unmapped[];
  readonly selected: Path | null;
  readonly check: ReadonlySet<Place>;
  /** The box to focus: a new object asks again. */
  readonly focus: { readonly pointer: string } | null;
  readonly nameOf: (box: FormBox) => string;
  readonly onSelect: (path: Path | null) => void;
  readonly onPlace: (path: Path, place: Place) => void;
  readonly onDraw: (place: Place) => void;
  readonly onMap: (entry: Unmapped) => void;
}

const shownPlace = (place: Place) => ({
  page: place.page,
  x: place.x,
  y: place.y,
  width: place.width,
  height: place.height,
});

export function PageCanvas({
  size,
  image,
  boxes,
  unmapped,
  selected,
  check,
  focus,
  nameOf,
  onSelect,
  onPlace,
  onDraw,
  onMap,
}: PageCanvasProps): ReactNode {
  const t = useT();
  const { problems } = useEditor();
  const page = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const [drawn, setDrawn] = useState<Place | null>(null);
  const here = boxes.filter((box) => box.place.page === size.number);
  const selectedAt = selected === null ? null : pointerOf(selected);
  const tabStop = here.find((box) => pointerOf(box.path) === selectedAt) ?? here[0];
  const current = here.find((box) => pointerOf(box.path) === selectedAt);

  useEffect(() => {
    if (focus !== null) page.current?.querySelector<HTMLElement>(`[data-pointer="${focus.pointer}"]`)?.focus();
  }, [focus]);

  const style = (place: Place): CSSProperties => ({
    left: `${(place.x / size.width) * 100}%`,
    top: `${(place.y / size.height) * 100}%`,
    width: `${(place.width / size.width) * 100}%`,
    height: `${(place.height / size.height) * 100}%`,
  });
  /** PDF points per pixel, as the page is drawn now. */
  const scale = () => size.width / (page.current?.getBoundingClientRect().width || size.width);

  const start = (event: PointerEvent, next: Drag) => {
    if (event.button !== 0) return;
    event.stopPropagation();
    drag.current = next;
    // Keeps the drag when the pointer leaves the page; jsdom has no capture.
    page.current?.setPointerCapture?.(event.pointerId);
  };
  const move = (event: PointerEvent) => {
    const from = drag.current;
    if (from === null) return;
    const [px, py] = [event.clientX - from.x, event.clientY - from.y];
    const [dx, dy] = [px * scale(), py * scale()];
    if (from.mode === 'draw') {
      const rect = page.current?.getBoundingClientRect();
      if (rect === undefined || Math.abs(dx) < DRAWN_MIN || Math.abs(dy) < DRAWN_MIN) {
        setDrawn(null);
        return;
      }
      setDrawn(
        onPage(
          {
            page: size.number,
            x: (Math.min(from.x, event.clientX) - rect.left) * scale(),
            y: (Math.min(from.y, event.clientY) - rect.top) * scale(),
            width: Math.abs(dx),
            height: Math.abs(dy),
          },
          size,
        ),
      );
      return;
    }
    if (Math.max(Math.abs(px), Math.abs(py)) < SLOP) return;
    onPlace(from.path, (from.mode === 'move' ? movePlace : resizePlace)(from.place, dx, dy, size));
  };
  const end = () => {
    const from = drag.current;
    drag.current = null;
    if (from?.mode !== 'draw') return;
    if (drawn === null) onSelect(null);
    else onDraw(drawn);
    setDrawn(null);
  };
  const cancel = () => {
    drag.current = null;
    setDrawn(null);
  };
  const key = (event: KeyboardEvent, box: FormBox) => {
    const step = ARROWS[event.key];
    if (step === undefined || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    onSelect(box.path);
    onPlace(box.path, (event.shiftKey ? resizePlace : movePlace)(box.place, step[0], step[1], size));
  };

  return (
    <div className="flex flex-col gap-1">
      {/* biome-ignore lint/a11y/useSemanticElements: a page of boxes, not a form's fieldset. */}
      <div
        ref={page}
        role="group"
        aria-label={t('setup.forms.page', { number: size.number })}
        className="relative w-full select-none overflow-hidden border border-border bg-bg shadow"
        style={{ aspectRatio: `${size.width} / ${size.height}` }}
        data-testid="form-editor-page"
        data-page={size.number}
        onPointerDown={(event) => {
          // A finger scrolls the page; drawing is for a mouse or a pen.
          if (event.pointerType !== 'touch') start(event, { mode: 'draw', x: event.clientX, y: event.clientY });
        }}
        onPointerMove={move}
        onPointerUp={end}
        onPointerCancel={cancel}
      >
        {image === undefined ? null : (
          <PageImage
            page={image}
            testId="form-editor-page-image"
            className="pointer-events-none absolute inset-0 h-full w-full"
          />
        )}
        {unmapped
          .filter((entry) => entry.box.page === size.number)
          .map((entry) => (
            <button
              key={entry.key}
              type="button"
              // The list offers the same action to the keyboard.
              tabIndex={-1}
              className="absolute border border-muted-fg border-dashed bg-fg/5 hover:bg-primary/20"
              style={style(entry.box)}
              aria-label={t('setup.forms.map', { name: entry.pdf.label ?? entry.pdf.name })}
              title={entry.pdf.label ?? entry.pdf.name}
              data-testid="form-editor-unmapped-box"
              onPointerDown={(event) => event.stopPropagation()}
              onClick={() => onMap(entry)}
            />
          ))}
        {here.map((box) => {
          const at = pointerOf(box.path);
          const failing = problems.some((problem) => within(problem.pointer, box.path.slice(0, 2)));
          const marked = check.has(box.place);
          const chosen = at === selectedAt;
          const name = nameOf(box);
          return (
            <button
              key={at}
              type="button"
              tabIndex={box === tabStop ? 0 : -1}
              className={`absolute cursor-move touch-none border ${
                chosen
                  ? 'z-10 border-primary bg-primary/20 outline outline-2 outline-primary'
                  : failing
                    ? 'border-danger bg-danger/20'
                    : marked
                      ? 'border-warning bg-warning/30'
                      : 'border-primary bg-primary/10'
              }`}
              style={style(box.place)}
              aria-pressed={chosen}
              aria-label={t(marked ? 'setup.forms.boxToCheck' : 'setup.forms.box', { name })}
              title={name}
              data-testid="form-editor-box"
              data-pointer={at}
              data-check={marked ? 'true' : undefined}
              data-problem={failing ? 'true' : undefined}
              onClick={() => onSelect(box.path)}
              onKeyDown={(event) => key(event, box)}
              onPointerDown={(event) => {
                onSelect(box.path);
                start(event, { mode: 'move', path: box.path, place: box.place, x: event.clientX, y: event.clientY });
              }}
            >
              {chosen ? (
                <span
                  className="absolute -right-1 -bottom-1 h-2.5 w-2.5 cursor-nwse-resize touch-none border border-surface bg-primary"
                  data-testid="form-editor-resize"
                  onPointerDown={(event) =>
                    start(event, { mode: 'size', path: box.path, place: box.place, x: event.clientX, y: event.clientY })
                  }
                />
              ) : null}
            </button>
          );
        })}
        {drawn === null ? null : (
          <span className="pointer-events-none absolute border border-primary border-dashed" style={style(drawn)} />
        )}
      </div>
      <p className="min-h-4 text-muted-fg text-xs" role="status" data-testid="form-editor-position">
        {current === undefined
          ? t('setup.forms.canvasHint')
          : t('setup.forms.position', { name: nameOf(current), ...shownPlace(current.place) })}
      </p>
    </div>
  );
}
