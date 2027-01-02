// The block editors' inspector (kn-dev specs p6/12 C32, p8/45 R26): the page setup when no block
// is selected, else the selected block's form, as the editor's profile has it. Every control writes the stored member it shows;
// a member the form has no control for stays as loaded.
import { useApi } from '@kn/sdk/react';
import { Button, ErrorMessage, Icon, Input, NativeSelect, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { DOCUMENT_ASSETS } from '../../api.ts';
import { detailOf } from '../flows/model.ts';
import { base64Of } from './base64.ts';
import { ConditionEditor, InlinesEditor, NumberInput, ProblemsAt, useEditor } from './editors.tsx';
import { FieldPath, type PathOption, PathSelect } from './fields.tsx';
import { GridInspector } from './GridInspector.tsx';
import { CheckField, Labeled } from './labels.tsx';
import {
  DEFAULT_MARGIN,
  FILE_NAME_INLINES,
  FONTS,
  getAt,
  isObject,
  type Json,
  type JsonObject,
  PAGE_SIZES,
  type Path,
} from './model.ts';
import { has } from './profiles.ts';

const ALIGNS = ['start', 'center', 'end'] as const;
const TEXT_ALIGNS = ['start', 'center', 'end', 'justify'] as const;

const listOf = (value: Json | undefined): readonly Json[] => (Array.isArray(value) ? (value as readonly Json[]) : []);
const objectOf = (value: Json | undefined): JsonObject => (isObject(value) ? value : {});

function AlignSelect({
  path,
  value,
  options,
}: {
  readonly path: Path;
  readonly value: Json | undefined;
  readonly options: readonly string[];
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  return (
    <Labeled label={t('setup.documents.align')}>
      <NativeSelect
        value={typeof value === 'string' ? value : ''}
        onChange={(event) => update(path, event.target.value === '' ? undefined : event.target.value)}
      >
        <option value="">{t('setup.documents.formatDefault')}</option>
        {options.map((align) => (
          <option key={align} value={align}>
            {t(`setup.documents.align.${align}`)}
          </option>
        ))}
      </NativeSelect>
    </Labeled>
  );
}

/** A list of rows with add and remove: each row's form comes from `row`. */
function Rows({
  label,
  path,
  value,
  blank,
  min = 1,
  max,
  row,
}: {
  readonly label: string;
  readonly path: Path;
  readonly value: Json | undefined;
  readonly blank: () => JsonObject;
  readonly min?: number;
  readonly max: number;
  readonly row: (item: JsonObject, at: Path, index: number) => ReactNode;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const list = listOf(value);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between text-sm">
        <span className="font-medium">{label}</span>
        <Button
          variant="ghost"
          size="sm"
          disabled={list.length >= max}
          onClick={() => update(path, [...list, blank()])}
        >
          <Icon name="plus" />
          {t('setup.documents.add')}
        </Button>
      </div>
      {list.map((item, index) => (
        <div key={index} className="flex flex-col gap-2 rounded border border-border p-2">
          <div className="flex justify-end">
            <Button
              variant="ghost"
              size="icon"
              aria-label={t('setup.documents.remove')}
              disabled={list.length <= min}
              onClick={() =>
                update(
                  path,
                  list.filter((_, i) => i !== index),
                )
              }
            >
              <Icon name="x" />
            </Button>
          </div>
          {row(objectOf(item), [...path, index], index)}
        </div>
      ))}
    </div>
  );
}

/** The page setup: size, orientation, margins, the base font, its size and colour, first page. */
export function PageSetup({
  item,
  children,
}: {
  readonly item: JsonObject;
  /** What the editor asks of the whole beside the page. */
  readonly children?: ReactNode;
}): ReactNode {
  const t = useT();
  const { update, profile } = useEditor();
  const { root } = profile;
  const page = objectOf(getAt(item, [...root, 'page']));
  const style = objectOf(getAt(item, [...root, 'style']));
  const size = page.size;
  const custom = isObject(size);
  const margin = isObject(page.margin) ? page.margin : DEFAULT_MARGIN;
  const firstPage = objectOf(getAt(item, [...root, 'firstPage']));
  return (
    <div className="flex flex-col gap-3" data-testid="document-editor-page">
      <h3 className="font-semibold text-sm">{t('setup.documents.page')}</h3>
      <div className="flex flex-wrap gap-2">
        <Labeled label={t('setup.documents.size')}>
          <NativeSelect
            value={custom ? 'custom' : typeof size === 'string' ? size : ''}
            onChange={(event) => {
              const next = event.target.value;
              update(
                [...root, 'page', 'size'],
                next === '' ? undefined : next === 'custom' ? { width: 210, height: 297 } : next,
              );
            }}
            testId="document-editor-page-size"
          >
            <option value="">{t('setup.documents.formatDefault')}</option>
            {PAGE_SIZES.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
            <option value="custom">{t('setup.documents.customSize')}</option>
          </NativeSelect>
        </Labeled>
        {custom ? (
          <>
            <NumberInput
              label={t('setup.documents.width')}
              value={size.width}
              min={50}
              max={1000}
              onChange={(next) => update([...root, 'page', 'size', 'width'], next ?? 210)}
            />
            <NumberInput
              label={t('setup.documents.height')}
              value={size.height}
              min={50}
              max={1000}
              onChange={(next) => update([...root, 'page', 'size', 'height'], next ?? 297)}
            />
          </>
        ) : null}
        <Labeled label={t('setup.documents.orientation')}>
          <NativeSelect
            value={typeof page.orientation === 'string' ? page.orientation : ''}
            onChange={(event) =>
              update([...root, 'page', 'orientation'], event.target.value === '' ? undefined : event.target.value)
            }
          >
            <option value="">{t('setup.documents.formatDefault')}</option>
            <option value="portrait">{t('setup.documents.portrait')}</option>
            <option value="landscape">{t('setup.documents.landscape')}</option>
          </NativeSelect>
        </Labeled>
      </div>
      <div className="flex flex-wrap gap-2">
        {(['top', 'right', 'bottom', 'left'] as const).map((side) => (
          <NumberInput
            key={side}
            label={t(`setup.documents.margin.${side}`)}
            value={(margin as JsonObject)[side]}
            min={0}
            max={100}
            onChange={(next) =>
              update([...root, 'page', 'margin'], { ...DEFAULT_MARGIN, ...margin, [side]: next ?? 0 })
            }
          />
        ))}
      </div>
      <div className="flex flex-wrap gap-2">
        <Labeled label={t('setup.documents.font')}>
          <NativeSelect
            value={typeof style.font === 'string' ? style.font : ''}
            onChange={(event) =>
              update([...root, 'style', 'font'], event.target.value === '' ? undefined : event.target.value)
            }
          >
            <option value="">{t('setup.documents.formatDefault')}</option>
            {FONTS.map((font) => (
              <option key={font} value={font}>
                {t(`setup.documents.fontName.${font}`)}
              </option>
            ))}
          </NativeSelect>
        </Labeled>
        <NumberInput
          label={t('setup.documents.fontSize')}
          value={style.size}
          min={6}
          max={72}
          onChange={(next) => update([...root, 'style', 'size'], next)}
        />
        <Labeled label={t('setup.documents.color')}>
          <Input
            value={typeof style.color === 'string' ? style.color : ''}
            placeholder={t('setup.documents.colorExample')}
            onChange={(event) =>
              update([...root, 'style', 'color'], event.target.value === '' ? undefined : event.target.value)
            }
          />
        </Labeled>
      </div>
      <div className="flex flex-wrap gap-4 text-sm">
        {(['header', 'footer'] as const).map((region) => (
          <CheckField
            key={region}
            label={t(`setup.documents.firstPage.${region}`)}
            checked={firstPage[region] !== false}
            onCheckedChange={(checked) => update([...root, 'firstPage', region], checked === true ? undefined : false)}
          />
        ))}
      </div>
      {children}
      <ProblemsAt path={[...root, 'page']} />
      <ProblemsAt path={[...root, 'style']} />
    </div>
  );
}

/** The name of the PDF a document is given (C22). */
export function FileName({ item, collection }: { readonly item: JsonObject; readonly collection: string }): ReactNode {
  const t = useT();
  return (
    <>
      <h3 className="font-semibold text-sm">{t('setup.documents.fileName')}</h3>
      <InlinesEditor
        label={t('setup.documents.fileName')}
        path={['fileName']}
        value={item.fileName}
        collection={collection}
        types={FILE_NAME_INLINES}
      />
    </>
  );
}

interface AssetRow {
  readonly id: string;
  readonly attributes: { readonly key: string; readonly label: string };
}

const MEDIA_TYPES = ['image/png', 'image/jpeg'];

/** A file name as an asset key: lower-case letters, digits and dashes, starting with a letter. */
export function assetKeyOf(name: string): string {
  const stem = name
    .replace(/\.[^.]*$/, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^[^a-z]+/, '')
    .replace(/-+$/, '')
    .slice(0, 63);
  return stem === '' ? 'image' : stem;
}

/** The image picker: the tenant's `document-assets`, and an upload that creates one (C9). */
function AssetPicker({ path, value }: { readonly path: Path; readonly value: string }): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const { update } = useEditor();
  const [uploading, setUploading] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const assets = useQuery({
    queryKey: ['document-editor', 'assets'],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly AssetRow[] }>(`/api/${DOCUMENT_ASSETS}`, {
          signal,
          query: { [`fields[${DOCUMENT_ASSETS}]`]: 'key,label', sort: 'label', 'page[size]': '100' },
        })
      ).data.data,
  });
  const upload = async (file: File) => {
    setRefusal(null);
    if (!MEDIA_TYPES.includes(file.type)) {
      setRefusal(t('setup.documents.assetType'));
      return;
    }
    setUploading(true);
    try {
      const key = assetKeyOf(file.name);
      await api.post(`/api/${DOCUMENT_ASSETS}`, {
        data: {
          type: DOCUMENT_ASSETS,
          attributes: { key, label: file.name.slice(0, 100), mediaType: file.type, content: await base64Of(file) },
        },
      });
      await queries.invalidateQueries({ queryKey: ['document-editor', 'assets'] });
      update(path, key);
    } catch (error) {
      setRefusal(detailOf(error));
    } finally {
      setUploading(false);
    }
  };
  const options = (assets.data ?? []).map((row) => ({ path: row.attributes.key, label: row.attributes.label }));
  return (
    <div className="flex flex-col gap-2">
      <PathSelect
        label={t('setup.documents.asset')}
        value={value}
        options={options}
        onChange={(next) => update(path, next)}
        testId="document-editor-asset"
      />
      <Labeled label={t('setup.documents.uploadAsset')}>
        <input
          type="file"
          accept={MEDIA_TYPES.join(',')}
          disabled={uploading}
          data-testid="document-editor-asset-upload"
          onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = '';
            if (file !== undefined) void upload(file);
          }}
        />
      </Labeled>
      {refusal === null ? null : <ErrorMessage detail={refusal} />}
    </div>
  );
}

/** A table: its source, columns, sort, row condition, empty text, footer rows and stripes. */
function TableInspector({
  block,
  path,
  many,
  childOf,
  collection,
}: {
  readonly block: JsonObject;
  readonly path: Path;
  readonly many: readonly PathOption[];
  readonly childOf: (path: string) => string | undefined;
  /** The collection whose fields are offered. */
  readonly collection: string;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const source = typeof block.source === 'string' ? block.source : '';
  const child = childOf(source) ?? '';
  return (
    <div className="flex flex-col gap-3" data-testid="document-editor-table">
      <PathSelect
        label={t('setup.documents.source')}
        value={source}
        options={many}
        onChange={(next) => update([...path, 'source'], next)}
        testId="document-editor-table-source"
      />
      <Rows
        label={t('setup.documents.columns')}
        path={[...path, 'columns']}
        value={block.columns}
        max={20}
        blank={() => ({ header: [{ type: 'text', text: t('setup.documents.column') }], cell: [] })}
        row={(column, at) => (
          <>
            <InlinesEditor
              label={t('setup.documents.header')}
              path={[...at, 'header']}
              value={column.header}
              collection={collection}
            />
            <InlinesEditor
              label={t('setup.documents.cell')}
              path={[...at, 'cell']}
              value={column.cell}
              collection={child}
            />
            <div className="flex flex-wrap gap-2">
              <NumberInput
                label={t('setup.documents.widthFr')}
                value={column.width}
                min={0.1}
                max={100}
                onChange={(next) => update([...at, 'width'], next)}
              />
              <AlignSelect path={[...at, 'align']} value={column.align} options={ALIGNS} />
            </div>
          </>
        )}
      />
      <Rows
        label={t('setup.documents.sort')}
        path={[...path, 'sort']}
        value={block.sort}
        min={0}
        max={5}
        blank={() => ({ path: '', direction: 'asc' })}
        row={(entry, at) => (
          <div className="flex flex-wrap gap-2">
            <FieldPath
              label={t('setup.documents.field')}
              value={String(entry.path ?? '')}
              collection={child}
              onChange={(next) => update([...at, 'path'], next)}
            />
            <Labeled label={t('setup.documents.direction')}>
              <NativeSelect
                value={String(entry.direction ?? 'asc')}
                onChange={(event) => update([...at, 'direction'], event.target.value)}
              >
                <option value="asc">{t('setup.documents.asc')}</option>
                <option value="desc">{t('setup.documents.desc')}</option>
              </NativeSelect>
            </Labeled>
          </div>
        )}
      />
      <div className="flex flex-col gap-1 text-sm">
        <CheckField
          label={t('setup.documents.where')}
          checked={block.where !== undefined}
          onCheckedChange={(checked) =>
            update([...path, 'where'], checked === true ? { path: '', op: 'isNotNull' } : undefined)
          }
        />
        {block.where === undefined ? null : (
          <ConditionEditor path={[...path, 'where']} value={block.where} collection={child} />
        )}
      </div>
      <InlinesEditor
        label={t('setup.documents.empty')}
        path={[...path, 'empty']}
        value={block.empty}
        collection={collection}
      />
      <Rows
        label={t('setup.documents.footerRows')}
        path={[...path, 'footer']}
        value={block.footer}
        min={0}
        max={10}
        blank={() => ({ cells: [{ content: [] }] })}
        row={(footer, at) => (
          <Rows
            label={t('setup.documents.cells')}
            path={[...at, 'cells']}
            value={footer.cells}
            max={20}
            blank={() => ({ content: [] })}
            row={(cell, cellAt) => (
              <>
                <InlinesEditor
                  label={t('setup.documents.cell')}
                  path={[...cellAt, 'content']}
                  value={cell.content}
                  collection={collection}
                />
                <div className="flex flex-wrap gap-2">
                  <NumberInput
                    label={t('setup.documents.span')}
                    value={cell.span}
                    min={1}
                    max={20}
                    step={1}
                    onChange={(next) => update([...cellAt, 'span'], next)}
                  />
                  <AlignSelect path={[...cellAt, 'align']} value={cell.align} options={ALIGNS} />
                </div>
              </>
            )}
          />
        )}
      />
      <CheckField
        label={t('setup.documents.stripes')}
        checked={block.stripes === true}
        onCheckedChange={(checked) => update([...path, 'stripes'], checked === true ? true : undefined)}
      />
    </div>
  );
}

const NO_PATHS: readonly PathOption[] = [];
const noChild = () => undefined;

/** The selected block's form. */
export function BlockInspector({
  block,
  path,
  collection = '',
  many = NO_PATHS,
  childOf = noChild,
}: {
  readonly block: JsonObject;
  readonly path: Path;
  /** The collection whose fields are offered, its to-many paths and what each leads to. */
  readonly collection?: string;
  readonly many?: readonly PathOption[];
  readonly childOf?: (path: string) => string | undefined;
}): ReactNode {
  const t = useT();
  const { update, profile, forms } = useEditor();
  const type = String(block.type);
  const Own = forms[type];
  const set = (member: string, value: Json | undefined) => update([...path, member], value);
  return (
    <div className="flex flex-col gap-3" data-testid="document-editor-inspector" data-block={type}>
      <h3 className="font-semibold text-sm">{t(`setup.documents.block.${type}`)}</h3>
      {type === 'heading' ? (
        <>
          <Labeled label={t('setup.documents.level')}>
            <NativeSelect
              value={String(block.level ?? 1)}
              onChange={(event) => set('level', Number(event.target.value))}
            >
              {profile.headingLevels.map((level) => (
                <option key={level} value={level}>
                  {level}
                </option>
              ))}
            </NativeSelect>
          </Labeled>
          <InlinesEditor
            label={t('setup.documents.content')}
            path={[...path, 'content']}
            value={block.content}
            collection={collection}
          />
          {has(profile, type, 'align') ? (
            <AlignSelect path={[...path, 'align']} value={block.align} options={TEXT_ALIGNS} />
          ) : null}
        </>
      ) : null}
      {type === 'paragraph' ? (
        <>
          <InlinesEditor
            label={t('setup.documents.content')}
            path={[...path, 'content']}
            value={block.content}
            collection={collection}
          />
          {has(profile, type, 'align') ? (
            <AlignSelect path={[...path, 'align']} value={block.align} options={TEXT_ALIGNS} />
          ) : null}
        </>
      ) : null}
      {type === 'list' ? (
        <>
          <CheckField
            label={t('setup.documents.ordered')}
            checked={block.ordered === true}
            onCheckedChange={(checked) => set('ordered', checked === true)}
          />
          <Rows
            label={t('setup.documents.items')}
            path={[...path, 'items']}
            value={block.items}
            max={200}
            blank={() => ({ content: [{ type: 'text', text: t('setup.documents.item') }] })}
            row={(item, at) => (
              <InlinesEditor
                label={t('setup.documents.item')}
                path={[...at, 'content']}
                value={item.content}
                collection={collection}
              />
            )}
          />
        </>
      ) : null}
      {type === 'fields' ? (
        <>
          <Labeled label={t('setup.documents.gridColumns')}>
            <NativeSelect
              value={String(block.columns ?? 1)}
              onChange={(event) => set('columns', Number(event.target.value))}
            >
              {[1, 2, 3].map((count) => (
                <option key={count} value={count}>
                  {count}
                </option>
              ))}
            </NativeSelect>
          </Labeled>
          <Rows
            label={t('setup.documents.rows')}
            path={[...path, 'rows']}
            value={block.rows}
            max={100}
            blank={() => ({ label: [{ type: 'text', text: t('setup.documents.label') }], value: [] })}
            row={(row, at) => (
              <>
                <InlinesEditor
                  label={t('setup.documents.label')}
                  path={[...at, 'label']}
                  value={row.label}
                  collection={collection}
                />
                <InlinesEditor
                  label={t('setup.documents.value')}
                  path={[...at, 'value']}
                  value={row.value}
                  collection={collection}
                />
              </>
            )}
          />
        </>
      ) : null}
      {type === 'table' ? (
        <TableInspector block={block} path={path} many={many} childOf={childOf} collection={collection} />
      ) : null}
      {type === 'columns' ? (
        <>
          <Rows
            label={t('setup.documents.columns')}
            path={[...path, 'columns']}
            value={block.columns}
            max={4}
            blank={() => ({ blocks: [] })}
            row={(column, at) => (
              <NumberInput
                label={t('setup.documents.widthFr')}
                value={column.width}
                min={0.1}
                max={100}
                onChange={(next) => update([...at, 'width'], next)}
              />
            )}
          />
          <NumberInput
            label={t('setup.documents.gap')}
            value={block.gap}
            min={0}
            max={100}
            onChange={(next) => set('gap', next)}
          />
        </>
      ) : null}
      {type === 'grid' ? <GridInspector block={block} path={path} /> : null}
      {Own === undefined ? null : <Own node={block} path={path} />}
      {type === 'image' && Own === undefined ? (
        <>
          <AssetPicker path={[...path, 'asset']} value={typeof block.asset === 'string' ? block.asset : ''} />
          <div className="flex flex-wrap gap-2">
            <Labeled label={t('setup.documents.widthUnit')}>
              <NativeSelect
                value={isObject(block.width) ? ('mm' in block.width ? 'mm' : 'percent') : ''}
                onChange={(event) => {
                  const unit = event.target.value;
                  set('width', unit === '' ? undefined : unit === 'mm' ? { mm: 50 } : { percent: 50 });
                }}
              >
                <option value="">{t('setup.documents.formatDefault')}</option>
                <option value="mm">{t('setup.documents.mm')}</option>
                <option value="percent">{t('setup.documents.percent')}</option>
              </NativeSelect>
            </Labeled>
            {isObject(block.width) ? (
              <NumberInput
                label={t('setup.documents.width')}
                value={'mm' in block.width ? block.width.mm : block.width.percent}
                min={1}
                max={'mm' in block.width ? 1000 : 100}
                onChange={(next) =>
                  set(
                    'width',
                    isObject(block.width) && 'mm' in block.width ? { mm: next ?? 1 } : { percent: next ?? 1 },
                  )
                }
              />
            ) : null}
            <AlignSelect path={[...path, 'align']} value={block.align} options={ALIGNS} />
          </div>
        </>
      ) : null}
      {type === 'richText' ? (
        <FieldPath
          label={t('setup.documents.field')}
          value={typeof block.path === 'string' ? block.path : ''}
          collection={collection}
          onChange={(next) => set('path', next)}
        />
      ) : null}
      {type === 'if' ? (
        <>
          {Own === undefined ? (
            <ConditionEditor path={[...path, 'when']} value={block.when} collection={collection} />
          ) : null}
          <CheckField
            label={t('setup.documents.hasElse')}
            checked={block.else !== undefined}
            onCheckedChange={(checked) => set('else', checked === true ? [] : undefined)}
          />
        </>
      ) : null}
      {type === 'spacer' ? (
        <NumberInput
          label={t('setup.documents.heightMm')}
          value={block.height}
          min={0}
          max={1000}
          onChange={(next) => set('height', next ?? 0)}
        />
      ) : null}
      <ProblemsAt path={path} />
    </div>
  );
}
