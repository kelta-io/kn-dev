// The document template editor's canvas and palette (kn-dev spec p6/12 C32): the header, body and
// footer regions on a page of the template's size with its margins drawn, each block a card with
// its children inside, and a palette of C4's blocks that adds to the chosen list. The canvas shows
// the structure; the preview pane shows the exact pages.
import { Button, Icon, useT } from '@kn/ui';
import type { CSSProperties, ReactNode } from 'react';
import { useEditor } from './editors.tsx';
import { columnsOf, placedCells } from './grid.ts';
import {
  BLOCK_TYPES,
  type BlockType,
  childLists,
  DEFAULT_MARGIN,
  getAt,
  isObject,
  type Json,
  type JsonObject,
  type Path,
  pageMillimetres,
  pointerOf,
  REGIONS,
  within,
} from './model.ts';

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
                    : inline.type === 'checkbox'
                      ? '☐'
                      : inline.type === 'leader'
                        ? '…'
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
      return String(block.asset ?? '');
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
  return (
    <div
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

/** The page: its margins drawn as padding in proportion to its width. */
export function Canvas(props: CanvasProps): ReactNode {
  const t = useT();
  const { item } = props;
  const [width, height] = pageMillimetres(item.page);
  const page = isObject(item.page) ? item.page : {};
  const margin = isObject(page.margin) ? page.margin : DEFAULT_MARGIN;
  const percent = (mm: Json | undefined) => `${((Number(mm) || 0) / width) * 100}%`;
  const style: CSSProperties = {
    aspectRatio: `${width} / ${height}`,
    paddingTop: percent((margin as JsonObject).top),
    paddingRight: percent((margin as JsonObject).right),
    paddingBottom: percent((margin as JsonObject).bottom),
    paddingLeft: percent((margin as JsonObject).left),
  };
  return (
    <div
      className="relative mx-auto w-full max-w-xl bg-bg shadow"
      style={style}
      data-testid="document-editor-canvas"
      data-page={`${width}x${height}`}
    >
      <div className="flex h-full flex-col gap-2 overflow-auto outline outline-1 outline-border outline-dashed">
        {REGIONS.map((region) => (
          <BlockList
            key={region}
            item={item}
            listPath={[region]}
            label={t(`setup.documents.region.${region}`)}
            props={props}
          />
        ))}
      </div>
    </div>
  );
}

/** The palette: one button per block type, adding to the targeted list. */
export function Palette({ onAdd }: { readonly onAdd: (type: BlockType) => void }): ReactNode {
  const t = useT();
  return (
    <div
      className="flex flex-col gap-1"
      role="toolbar"
      aria-label={t('setup.documents.palette')}
      data-testid="document-editor-palette"
    >
      {BLOCK_TYPES.map((type) => (
        <Button key={type} variant="ghost" size="sm" onClick={() => onAdd(type)} testId={`document-editor-add-${type}`}>
          <Icon name="plus" />
          {t(`setup.documents.block.${type}`)}
        </Button>
      ))}
    </div>
  );
}
