// The block canvas and its palette (kn-dev specs p6/12 C32, p8/45 R26), for the PDF template, form
// and mail editors: the profile's lists, on a page of the template's size with its margins drawn
// where there is paper, each block a card with its children inside, and a palette of the profile's
// blocks that adds to the chosen list. The canvas shows the structure; the preview shows the pages.
import { Button, Icon, useT } from '@kn/ui';
import type { CSSProperties, DragEvent, ReactNode } from 'react';
import { useEditor } from './editors.tsx';
import { columnsOf, placedCells } from './grid.ts';
import {
  childLists,
  DEFAULT_MARGIN,
  getAt,
  isObject,
  type Json,
  type JsonObject,
  type Path,
  pageMillimetres,
  pointerOf,
  within,
} from './model.ts';
import { mayStand } from './profiles.ts';

/** A one-line summary of a block's text: its static text and its fields as `{path}`. */
export function summaryOf(block: JsonObject): string {
  const inlines = (value: Json | undefined): string =>
    Array.isArray(value)
      ? (value as readonly Json[])
          .map((inline) =>
            isObject(inline)
              ? inline.type === 'text'
                ? String(inline.text ?? '')
                : inline.type === 'field'
                  ? `{${String(inline.path ?? '')}}`
                  : inline.type === 'lineBreak'
                    ? ' '
                    : inline.type === 'checkbox' || inline.type === 'answerMark'
                      ? '☐'
                      : inline.type === 'leader'
                        ? '…'
                        : inline.type === 'variable'
                          ? `{${String(inline.name ?? '')}}`
                          : inline.type === 'link'
                            ? isObject(inline.text)
                              ? `{${String(inline.text.variable ?? '')}}`
                              : String(inline.text ?? '')
                            : `{${String(inline.type)}}`
              : '',
          )
          .join('')
      : '';
  switch (block.type) {
    case 'heading':
    case 'paragraph':
      return inlines(block.content);
    case 'table':
    case 'richText':
      return String(block.type === 'table' ? (block.source ?? '') : (block.path ?? ''));
    case 'image':
      return String(block.asset ?? block.alt ?? '');
    case 'answer':
      return String(block.field ?? '');
    case 'button':
      return String(block.label ?? '');
    default:
      return '';
  }
}

export interface CanvasProps {
  readonly item: JsonObject;
  readonly selected: Path | null;
  readonly target: Path;
  readonly onSelect: (path: Path | null) => void;
  readonly onTarget: (list: Path) => void;
  readonly onMove: (path: Path, delta: number) => void;
  readonly onRemove: (path: Path) => void;
  /** Something of the editor's own that can be dragged into a list: its type, and what a drop does. */
  readonly drop?: {
    readonly type: string;
    readonly accepts: (list: Path) => boolean;
    readonly onDrop: (data: string, list: Path) => void;
  };
}

function BlockList({
  item,
  listPath,
  label,
  props,
}: {
  readonly item: JsonObject;
  readonly listPath: Path;
  readonly label: string;
  readonly props: CanvasProps;
}): ReactNode {
  const t = useT();
  const { problems } = useEditor();
  const list = getAt(item, listPath);
  const blocks = Array.isArray(list) ? (list as readonly Json[]) : [];
  const targeted = pointerOf(props.target) === pointerOf(listPath);
  const { drop } = props;
  const dropping =
    drop === undefined || !drop.accepts(listPath)
      ? {}
      : {
          onDragOver: (event: DragEvent) => {
            if (!event.dataTransfer.types.includes(drop.type)) return;
            event.preventDefault();
            event.stopPropagation();
          },
          onDrop: (event: DragEvent) => {
            const data = event.dataTransfer.getData(drop.type);
            if (data === '') return;
            event.preventDefault();
            event.stopPropagation();
            drop.onDrop(data, listPath);
          },
        };
  return (
    <div
      {...dropping}
      className={`flex flex-col gap-1 rounded border border-dashed p-1 ${targeted ? 'border-primary' : 'border-border'}`}
      data-testid="document-editor-list"
      data-list={pointerOf(listPath)}
    >
      <button
        type="button"
        className="text-start text-muted-fg text-xs"
        aria-pressed={targeted}
        onClick={() => props.onTarget(listPath)}
      >
        {label}
      </button>
      {blocks.map((block, index) => {
        const path = [...listPath, index];
        if (!isObject(block)) return null;
        const selected = props.selected !== null && pointerOf(props.selected) === pointerOf(path);
        const failing = problems.some((problem) => within(problem.pointer, path));
        return (
          <div
            key={index}
            className={`flex flex-col gap-1 rounded border bg-surface p-1 ${
              selected ? 'border-primary' : failing ? 'border-danger' : 'border-border'
            }`}
            data-testid="document-editor-block"
            data-pointer={pointerOf(path)}
            data-problem={failing ? 'true' : undefined}
          >
            <div className="flex items-center gap-1">
              <button
                type="button"
                className="min-w-0 grow truncate text-start text-xs"
                aria-pressed={selected}
                onClick={() => props.onSelect(path)}
              >
                <span className="font-medium">{t(`setup.documents.block.${String(block.type)}`)}</span>
                <span className="ms-2 text-muted-fg">{summaryOf(block)}</span>
              </button>
              <Button
                variant="ghost"
                size="icon"
                aria-label={t('setup.documents.moveUp')}
                disabled={index === 0}
                onClick={() => props.onMove(path, -1)}
              >
                <Icon name="arrow-up" />
              </Button>
              <Button
                variant="ghost"
                size="icon"
                aria-label={t('setup.documents.moveDown')}
                disabled={index === blocks.length - 1}
                onClick={() => props.onMove(path, 1)}
              >
                <Icon name="arrow-down" />
              </Button>
              <Button
                variant="ghost"
                size="icon"
                aria-label={t('setup.documents.remove')}
                onClick={() => props.onRemove(path)}
              >
                <Icon name="trash" />
              </Button>
            </div>
            {block.type === 'grid' ? (
              <GridCells item={item} block={block} path={path} props={props} />
            ) : childLists(block, path).length === 0 ? null : (
              <div className={block.type === 'columns' ? 'flex gap-1' : 'flex flex-col gap-1'}>
                {childLists(block, path)
                  .filter((child) => child.label !== 'setup.documents.else' || block.else !== undefined)
                  .map((child) => (
                    <div key={pointerOf(child.path)} className="min-w-0 grow">
                      <BlockList item={item} listPath={child.path} label={t(child.label)} props={props} />
                    </div>
                  ))}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** A grid's cells where they stand, each the list of its blocks. */
function GridCells({
  item,
  block,
  path,
  props,
}: {
  readonly item: JsonObject;
  readonly block: JsonObject;
  readonly path: Path;
  readonly props: CanvasProps;
}): ReactNode {
  const t = useT();
  return (
    <div
      className="grid gap-1"
      style={{ gridTemplateColumns: `repeat(${columnsOf(block).length}, minmax(0, 1fr))` }}
      data-testid="document-editor-grid"
    >
      {placedCells(block).map((place) => (
        <div
          key={`${place.row}/${place.index}`}
          className="min-w-0"
          style={{
            gridColumn: `${place.x + 1} / span ${place.across}`,
            gridRow: `${place.y + 1} / span ${place.down}`,
          }}
        >
          <BlockList
            item={item}
            listPath={[...path, 'rows', place.row, 'cells', place.index, 'blocks']}
            label={t('setup.documents.grid.cellBlocks', { row: place.row + 1, cell: place.index + 1 })}
            props={props}
          />
        </div>
      ))}
    </div>
  );
}

/** The page, its margins drawn as padding in proportion to its width; a plain column without paper. */
export function Canvas(props: CanvasProps): ReactNode {
  const t = useT();
  const { item } = props;
  const { profile } = useEditor();
  const stored = getAt(item, [...profile.root, 'page']);
  const [width, height] = pageMillimetres(stored);
  const page = isObject(stored) ? stored : {};
  const margin = isObject(page.margin) ? page.margin : DEFAULT_MARGIN;
  const percent = (mm: Json | undefined) => `${((Number(mm) || 0) / width) * 100}%`;
  const style: CSSProperties = profile.paper
    ? {
        aspectRatio: `${width} / ${height}`,
        paddingTop: percent((margin as JsonObject).top),
        paddingRight: percent((margin as JsonObject).right),
        paddingBottom: percent((margin as JsonObject).bottom),
        paddingLeft: percent((margin as JsonObject).left),
      }
    : {};
  return (
    <div
      className="relative mx-auto w-full max-w-xl bg-bg shadow"
      style={style}
      data-testid="document-editor-canvas"
      data-page={profile.paper ? `${width}x${height}` : undefined}
    >
      <div className="flex h-full flex-col gap-2 overflow-auto outline outline-1 outline-border outline-dashed">
        {profile.lists.map((list) => (
          <BlockList key={list.label} item={item} listPath={list.path} label={t(list.label)} props={props} />
        ))}
      </div>
    </div>
  );
}

/** The palette: one button per block of the profile, adding to the chosen list. */
export function Palette({
  target,
  onAdd,
}: {
  readonly target: Path;
  readonly onAdd: (type: string) => void;
}): ReactNode {
  const t = useT();
  const { profile } = useEditor();
  return (
    <div
      className="flex flex-col gap-1"
      role="toolbar"
      aria-label={t('setup.documents.palette')}
      data-testid="document-editor-palette"
    >
      {profile.blocks.map((type) => (
        <Button
          key={type}
          variant="ghost"
          size="sm"
          disabled={!mayStand(profile, type, target)}
          onClick={() => onAdd(type)}
          testId={`document-editor-add-${type}`}
        >
          <Icon name="plus" />
          {t(`setup.documents.block.${type}`)}
        </Button>
      ))}
    </div>
  );
}
