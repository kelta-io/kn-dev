// The Fields tab of a form designed as a layout (kn-dev spec p6/18 R24): the block canvas in place of
// the page image, the field list with the fields that have no box yet first, and the form of the
// chosen box, field or page. A field goes into the chosen cell with Place, or is dragged there.
import { Badge, Button, Icon, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { createContext, type DragEvent, type ReactNode, useContext, useState } from 'react';
import { Canvas, Palette } from '../documents/Canvas.tsx';
import { type NodeFormProps, NumberInput, ProblemsAt, useEditor } from '../documents/editors.tsx';
import type { PathOption } from '../documents/fields.tsx';
import { BlockInspector, PageSetup } from '../documents/Inspector.tsx';
import { Labeled } from '../documents/labels.tsx';
import { getAt, type Json, type JsonObject, moveAt, newBlock, type Path, within } from '../documents/model.ts';
import { FORM_PROFILE, mayStand } from '../documents/profiles.ts';
import type { BlockEditing } from '../documents/useBlockEditing.ts';
import { FieldInspector } from './FieldInspector.tsx';
import { layoutBoxes, missingBoxes, removeField, withField } from './layout.ts';
import { BORDERS, fieldName, listOf, namesOf, objectsOf, type Place, renameField, textOf } from './model.ts';

const DRAGGED = 'application/x-kn-form-field';
const NO_MARKS: ReadonlySet<Place> = new Set();

/** The form whose layout is edited, for the forms of its own blocks. */
export const DesignedForm = createContext<JsonObject>({});

const millimetres = (value: Json | undefined) => ({ value, min: 1, max: 1000 });

function FieldSelect({ node, path, marks }: NodeFormProps & { readonly marks: boolean }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const item = useContext(DesignedForm);
  const fits = objectsOf(item.fields).filter(
    (field) => (field.type === 'checkbox' || field.type === 'choice') === marks,
  );
  const value = textOf(node.field);
  return (
    <Labeled label={t('setup.forms.field')}>
      <NativeSelect
        value={value}
        onChange={(event) => {
          const field = fits.find((entry) => entry.name === event.target.value);
          const { option: _option, ...rest } = node;
          const [first] = objectsOf(field?.options);
          const chosen = field?.type === 'choice' ? { option: textOf(first?.value) } : {};
          update(path, { ...rest, field: event.target.value, ...chosen });
        }}
        testId="form-editor-box-field"
      >
        <option value="">{t('setup.documents.choose')}</option>
        {value !== '' && !fits.some((field) => field.name === value) ? <option value={value}>{value}</option> : null}
        {fits.map((field) => (
          <option key={textOf(field.name)} value={textOf(field.name)}>
            {textOf(field.label) || textOf(field.name)}
          </option>
        ))}
      </NativeSelect>
    </Labeled>
  );
}

function BoxSize({ node, path }: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  return (
    <div className="grid grid-cols-2 gap-2">
      <NumberInput
        label={t('setup.documents.heightMm')}
        {...millimetres(node.height)}
        onChange={(next) => update([...path, 'height'], next ?? 7)}
      />
      <NumberInput
        label={t('setup.forms.widthMm')}
        {...millimetres(node.width)}
        onChange={(next) => update([...path, 'width'], next)}
      />
    </div>
  );
}

function AnswerForm(props: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const { node, path } = props;
  return (
    <>
      <FieldSelect {...props} marks={false} />
      <BoxSize {...props} />
      <Labeled label={t('setup.forms.border')}>
        <NativeSelect
          value={textOf(node.border) || 'none'}
          onChange={(event) =>
            update([...path, 'border'], event.target.value === 'none' ? undefined : event.target.value)
          }
        >
          {BORDERS.map((border) => (
            <option key={border} value={border}>
              {t(`setup.forms.border.${border}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
    </>
  );
}

function MarkForm(props: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const item = useContext(DesignedForm);
  const { node, path } = props;
  const field = objectsOf(item.fields).find((entry) => entry.name === node.field);
  return (
    <>
      <FieldSelect {...props} marks />
      {field?.type === 'choice' ? (
        <Labeled label={t('setup.forms.optionOf')}>
          <NativeSelect
            value={textOf(node.option)}
            onChange={(event) => update([...path, 'option'], event.target.value)}
          >
            {objectsOf(field.options).map((option) => (
              <option key={textOf(option.value)} value={textOf(option.value)}>
                {textOf(option.label) || textOf(option.value)}
              </option>
            ))}
          </NativeSelect>
        </Labeled>
      ) : null}
      <NumberInput
        label={t('setup.documents.boxSize')}
        value={node.size}
        min={4}
        max={40}
        onChange={(next) => update([...path, 'size'], next)}
      />
    </>
  );
}

/** The words a person agrees to: one text, on the page and in the evidence (R14). */
function StatementForm(): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const item = useContext(DesignedForm);
  return (
    <>
      <Labeled label={t('setup.forms.statement')}>
        <Textarea
          value={textOf(getAt(item, ['signature', 'statement']))}
          maxLength={2000}
          onChange={(event) => update(['signature', 'statement'], event.target.value)}
          testId="form-editor-statement"
        />
      </Labeled>
      <ProblemsAt path={['signature']} />
    </>
  );
}

function SignatureForm(props: NodeFormProps): ReactNode {
  return (
    <>
      <BoxSize {...props} />
      <StatementForm />
    </>
  );
}

export const LAYOUT_FORMS = {
  answer: AnswerForm,
  answerMark: MarkForm,
  signature: SignatureForm,
  signedOn: BoxSize,
  statement: StatementForm,
};

/** What can stand in the list without a box: a field, or what every form needs. */
interface Unplaced {
  readonly key: string;
  readonly label: string;
  readonly blocks: readonly JsonObject[];
  readonly index: number | null;
}

export function LayoutDesign({
  item,
  editing,
  change,
  edit,
  paths,
  isEncrypted,
  preview,
}: {
  readonly item: JsonObject;
  readonly editing: BlockEditing;
  /** A step of its own. */
  readonly change: (next: (now: JsonObject) => JsonObject) => void;
  /** Typing: one step with what was typed just before. */
  readonly edit: (next: (now: JsonObject) => JsonObject) => void;
  readonly paths: readonly PathOption[];
  readonly isEncrypted: (path: string) => boolean;
  readonly preview: ReactNode;
}): ReactNode {
  const t = useT();
  const { problems } = useEditor();
  const [chosen, setChosen] = useState<number | null>(null);
  const { selected, target, block } = editing;
  const fields = listOf(item.fields);
  const boxes = layoutBoxes(item);
  const field = chosen === null ? undefined : objectsOf(fields)[chosen];

  const entries = objectsOf(fields).map((entry, index): Unplaced => {
    const label = textOf(entry.label) || textOf(entry.name);
    return { key: textOf(entry.name), label, blocks: missingBoxes(entry, boxes), index };
  });
  const needed: readonly Unplaced[] = [
    ...(boxes.some((box) => box.type === 'signature')
      ? []
      : [
          {
            key: '#signature',
            label: t('setup.forms.signature'),
            blocks: [newBlock('signature', FORM_PROFILE)],
            index: null,
          },
        ]),
    ...(boxes.some((box) => box.type === 'statement')
      ? []
      : [
          {
            key: '#statement',
            label: t('setup.forms.statement'),
            blocks: [{ type: 'paragraph', content: [{ type: 'statement' }] }],
            index: null,
          },
        ]),
  ];
  const unplaced = [...entries.filter((entry) => entry.blocks.length > 0), ...needed];
  const placed = entries.filter((entry) => entry.blocks.length === 0);

  /** Shows a field's form, and its box on the canvas when it has one. */
  const choose = (index: number) => {
    const name = textOf(objectsOf(fields)[index]?.name);
    editing.select(boxes.find((box) => box.field === name)?.block ?? null);
    setChosen(index);
  };
  const place = (entry: Unplaced, list: Path) => {
    // A header and a footer repeat on every page, so no box may stand there (R15).
    editing.insert(entry.blocks, mayStand(FORM_PROFILE, 'answer', list) ? list : FORM_PROFILE.main);
    setChosen(entry.index);
  };
  const addField = () => {
    const label = t('setup.forms.newField');
    const added: JsonObject = { name: fieldName(label, namesOf(item)), label, type: 'text' };
    const list = mayStand(FORM_PROFILE, 'answer', target) ? target : FORM_PROFILE.main;
    editing.insert(missingBoxes(added, []), list, (now) => ({ ...now, fields: [...listOf(now.fields), added] }));
    setChosen(fields.length);
  };
  const select = (path: Path | null) => {
    editing.select(path);
    const node = path === null ? undefined : getAt(item, path);
    const name = (node as JsonObject | undefined)?.type === 'answer' ? (node as JsonObject).field : undefined;
    const index = objectsOf(fields).findIndex((entry) => entry.name === name);
    setChosen(index < 0 ? null : index);
  };

  const row = (entry: Unplaced, isPlaced: boolean) => {
    const failing =
      entry.index !== null && problems.some((problem) => within(problem.pointer, ['fields', entry.index as number]));
    const isChosen = entry.index !== null && entry.index === chosen;
    return (
      <li
        key={entry.key}
        className={`flex items-center gap-1 rounded border p-1 text-xs ${
          isChosen ? 'border-primary' : failing ? 'border-danger' : 'border-border'
        }`}
        draggable={!isPlaced}
        onDragStart={(event: DragEvent) => {
          event.dataTransfer.setData(DRAGGED, entry.key);
          event.dataTransfer.effectAllowed = 'copy';
        }}
        data-testid="form-editor-field"
        data-field={entry.key}
        data-placed={isPlaced}
        data-problem={failing ? 'true' : undefined}
      >
        {entry.index === null ? (
          <span className="min-w-0 grow truncate">{entry.label}</span>
        ) : (
          <button
            type="button"
            className="min-w-0 grow truncate text-start font-medium"
            aria-pressed={isChosen}
            onClick={() => choose(entry.index as number)}
          >
            {entry.label}
          </button>
        )}
        {isPlaced ? null : (
          <Button
            variant="secondary"
            size="sm"
            aria-label={t('setup.forms.placeField', { name: entry.label })}
            onClick={() => place(entry, target)}
            testId="form-editor-place-field"
          >
            {t('setup.forms.place')}
          </Button>
        )}
      </li>
    );
  };

  return (
    <DesignedForm.Provider value={item}>
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-[14rem_minmax(0,1fr)_22rem]">
        <div className="flex flex-col gap-4">
          <section className="flex flex-col gap-2" data-testid="form-editor-fields">
            <Button variant="secondary" size="sm" onClick={addField} testId="form-editor-add">
              <Icon name="plus" />
              {t('setup.forms.addField')}
            </Button>
            {unplaced.length === 0 ? null : (
              <>
                <h3 className="flex items-center gap-2 font-semibold text-sm">
                  {t('setup.forms.notPlaced')}
                  <Badge tone="warning">{unplaced.length}</Badge>
                </h3>
                <p className="text-muted-fg text-xs">{t('setup.forms.notPlacedHint')}</p>
                <ul className="flex flex-col gap-1" data-testid="form-editor-not-placed">
                  {unplaced.map((entry) => row(entry, false))}
                </ul>
              </>
            )}
            <h3 className="font-semibold text-sm">{t('setup.forms.onForm')}</h3>
            <ul className="flex flex-col gap-1">{placed.map((entry) => row(entry, true))}</ul>
          </section>
          <section className="flex flex-col gap-1">
            <h3 className="font-semibold text-sm">{t('setup.documents.palette')}</h3>
            <Palette
              target={target}
              onAdd={(type) => {
                editing.add(type);
                setChosen(null);
              }}
            />
          </section>
        </div>
        <div className="flex min-w-0 flex-col gap-4">
          <ProblemsAt path={['layout']} exact />
          <Canvas
            item={item}
            selected={selected}
            target={target}
            onSelect={select}
            onTarget={(list) => {
              editing.choose(list);
              setChosen(null);
            }}
            onMove={editing.move}
            onRemove={editing.remove}
            drop={{
              type: DRAGGED,
              accepts: (list) => mayStand(FORM_PROFILE, 'answer', list),
              onDrop: (key, list) => {
                const entry = unplaced.find((other) => other.key === key);
                if (entry !== undefined) place(entry, list);
              },
            }}
          />
          {preview}
        </div>
        <div className="flex flex-col gap-4">
          {field === undefined && block === undefined ? (
            <PageSetup item={item}>
              <Labeled label={t('setup.documents.theme')}>
                <Input
                  value={textOf(getAt(item, ['layout', 'theme']))}
                  onChange={(event) => {
                    const next = event.target.value;
                    edit((now) => ({
                      ...now,
                      layout: { ...(now.layout as JsonObject), theme: next === '' ? null : next },
                    }));
                  }}
                />
              </Labeled>
              <ProblemsAt path={['layout', 'theme']} />
            </PageSetup>
          ) : (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                editing.select(null);
                setChosen(null);
              }}
            >
              {t('setup.documents.pageSetup')}
            </Button>
          )}
          {selected !== null && block !== undefined && (field === undefined || block.type === 'answer') ? (
            <BlockInspector block={block} path={selected} />
          ) : null}
          {field === undefined || chosen === null ? null : (
            <FieldInspector
              field={field}
              index={chosen}
              count={fields.length}
              selected={['fields', chosen]}
              names={namesOf(item)}
              collection={textOf(item.collection)}
              paths={paths}
              isEncrypted={isEncrypted}
              guarded={textOf(item.readPermission) !== ''}
              sizes={[]}
              check={NO_MARKS}
              onRename={(name) => change((now) => renameField(now, chosen, name))}
              onRemove={() => {
                change((now) => removeField(now, chosen));
                editing.select(null);
                setChosen(null);
              }}
              onMove={(delta) => {
                change((now) => moveAt(now, ['fields', chosen], delta) as JsonObject);
                setChosen(chosen + delta);
              }}
              onChecked={() => undefined}
              onSelect={() => undefined}
              onField={(next) => edit((now) => withField(now, chosen, next))}
            />
          )}
        </div>
      </div>
    </DesignedForm.Provider>
  );
}
