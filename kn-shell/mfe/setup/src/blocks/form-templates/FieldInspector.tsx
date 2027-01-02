// The chosen box's form (kn-dev spec p6/17 R3–R5, R37): a field's label, type, prefill, mode and
// limits, a choice's options, or the signature's and the date's place. Every control writes the
// stored member it shows.
import { Button, Icon, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { NumberInput, ProblemsAt, useEditor } from '../documents/editors.tsx';
import { FormatEditor, PAPER_KINDS, PathFormat } from '../documents/Format.tsx';
import { type PathOption, PathSelect } from '../documents/fields.tsx';
import { CheckField, Labeled } from '../documents/labels.tsx';
import type { JsonObject, Path } from '../documents/model.ts';
import { PlaceFields, RemoveButton, TextMember } from './controls.tsx';
import {
  FIELD_NAME,
  FIELD_TYPES,
  type FieldType,
  isPlace,
  movePlace,
  objectsOf,
  type PageSize,
  type Place,
  textOf,
  withType,
} from './model.ts';

/** The field's name: taken on blur, so half-typed names never reach the rules that name it. */
function NameField({
  name,
  taken,
  onRename,
}: {
  readonly name: string;
  readonly taken: ReadonlySet<string>;
  readonly onRename: (name: string) => void;
}): ReactNode {
  const t = useT();
  const [typed, setTyped] = useState<string | null>(null);
  const error = useId();
  const value = typed ?? name;
  const problem = value === name ? null : !FIELD_NAME.test(value) ? 'grammar' : taken.has(value) ? 'taken' : null;
  return (
    <div className="flex flex-col gap-1">
      <Labeled label={t('setup.forms.name')}>
        <Input
          value={value}
          maxLength={63}
          aria-invalid={problem !== null}
          aria-describedby={problem === null ? undefined : error}
          onChange={(event) => setTyped(event.target.value)}
          onBlur={() => {
            if (problem === null && value !== name) onRename(value);
            if (problem === null) setTyped(null);
          }}
          testId="form-editor-name"
        />
      </Labeled>
      {problem === null ? null : (
        <p id={error} role="alert" className="text-danger text-xs">
          {t(`setup.forms.name.${problem}`)}
        </p>
      )}
    </div>
  );
}

export function FieldInspector({
  field,
  index,
  count,
  selected,
  names,
  collection,
  paths,
  isEncrypted,
  guarded,
  sizes,
  check,
  onRename,
  onRemove,
  onMove,
  onChecked,
  onSelect,
  onField,
}: {
  readonly field: JsonObject;
  readonly index: number;
  readonly count: number;
  readonly selected: Path;
  readonly names: ReadonlySet<string>;
  /** The collection whose records fill the form. */
  readonly collection: string;
  readonly paths: readonly PathOption[];
  readonly isEncrypted: (path: string) => boolean;
  /** Whether the template has a `readPermission` (R5). */
  readonly guarded: boolean;
  readonly sizes: readonly PageSize[];
  readonly check: ReadonlySet<Place>;
  readonly onRename: (name: string) => void;
  readonly onRemove: () => void;
  readonly onMove: (delta: number) => void;
  readonly onChecked: (places: readonly Place[]) => void;
  readonly onSelect: (path: Path) => void;
  /** In a layout: a changed type or options, which the field's boxes there follow. */
  readonly onField?: (next: JsonObject) => void;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const at: Path = ['fields', index];
  const inLayout = onField !== undefined;
  const put = onField ?? ((next: JsonObject) => update(at, next));
  const type = FIELD_TYPES.find((entry) => entry === field.type) ?? 'text';
  const prefill = textOf(field.prefill);
  const encrypted = prefill !== '' && isEncrypted(prefill);
  const isProtected = field.sensitive === true || encrypted;
  const options = objectsOf(field.options);
  const sizeAt = (place: Place) => sizes.find((size) => size.number === place.page);
  const places = (type === 'choice' ? options.map((option) => option.place) : [field.place]).filter(isPlace);
  const marked = places.filter((place) => check.has(place));
  const numeric = type === 'number' || type === 'money';

  return (
    <div className="flex flex-col gap-3" data-testid="form-editor-inspector" data-field={textOf(field.name)}>
      <div className="flex items-center justify-between gap-1">
        <h3 className="font-semibold text-sm">{t('setup.forms.field')}</h3>
        <span className="flex">
          <Button
            variant="ghost"
            size="icon"
            aria-label={t('setup.documents.moveUp')}
            disabled={index === 0}
            onClick={() => onMove(-1)}
          >
            <Icon name="arrow-up" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label={t('setup.documents.moveDown')}
            disabled={index === count - 1}
            onClick={() => onMove(1)}
          >
            <Icon name="arrow-down" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label={t('setup.documents.remove')}
            onClick={onRemove}
            testId="form-editor-remove"
          >
            <Icon name="trash" />
          </Button>
        </span>
      </div>
      {marked.length === 0 ? null : (
        <div className="flex flex-wrap items-center gap-2 rounded border border-warning p-2 text-xs">
          <span className="grow">{t('setup.forms.checkBox')}</span>
          <Button variant="secondary" size="sm" onClick={() => onChecked(marked)} testId="form-editor-checked">
            {t('setup.forms.checked')}
          </Button>
        </div>
      )}
      <ProblemsAt path={at} />
      <Labeled label={t('setup.documents.label')}>
        <Input
          value={textOf(field.label)}
          maxLength={200}
          onChange={(event) => update([...at, 'label'], event.target.value)}
          testId="form-editor-label"
        />
      </Labeled>
      <NameField key={textOf(field.name)} name={textOf(field.name)} taken={names} onRename={onRename} />
      {typeof field.pdfField === 'string' ? (
        <p className="break-all text-muted-fg text-xs">{t('setup.forms.pdfField', { name: field.pdfField })}</p>
      ) : null}
      <Labeled label={t('setup.forms.help')}>
        <Textarea
          value={textOf(field.help)}
          maxLength={1000}
          onChange={(event) => update([...at, 'help'], event.target.value === '' ? undefined : event.target.value)}
        />
      </Labeled>
      <Labeled label={t('setup.forms.type')}>
        <NativeSelect
          value={type}
          onChange={(event) => {
            const [place] = places;
            const next = withType(
              field,
              event.target.value as FieldType,
              place === undefined ? undefined : sizeAt(place),
              !inLayout,
            );
            put(next);
            onSelect(next.type === 'choice' ? [...at, 'options', 0, 'place'] : [...at, 'place']);
          }}
          testId="form-editor-type"
        >
          {FIELD_TYPES.map((option) => (
            <option key={option} value={option}>
              {t(`setup.forms.type.${option}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      <PathSelect
        label={t('setup.forms.prefill')}
        value={prefill}
        options={paths}
        empty={t('setup.forms.signerFills')}
        onChange={(next) => {
          // A locked field needs a prefill (R3).
          const { prefill: _prefill, mode, labels, ...rest } = field;
          const kept = labels === undefined ? rest : { ...rest, labels };
          update(at, next === '' ? rest : { ...kept, ...(mode === undefined ? {} : { mode }), prefill: next });
        }}
        testId="form-editor-prefill"
      />
      <Labeled label={t('setup.forms.mode')}>
        <NativeSelect
          value={field.mode === 'locked' ? 'locked' : 'editable'}
          disabled={prefill === ''}
          onChange={(event) => update([...at, 'mode'], event.target.value)}
        >
          <option value="editable">{t('setup.forms.mode.editable')}</option>
          <option value="locked">{t('setup.forms.mode.locked')}</option>
        </NativeSelect>
      </Labeled>
      <CheckField
        label={t('setup.forms.required')}
        checked={field.required === true}
        onCheckedChange={(checked) => update([...at, 'required'], checked === true ? true : undefined)}
      />
      <CheckField
        label={t('setup.forms.sensitive')}
        checked={field.sensitive === true}
        onCheckedChange={(checked) => update([...at, 'sensitive'], checked === true ? true : undefined)}
      />
      {isProtected || field.hintLength !== undefined ? (
        <>
          <p className="text-muted-fg text-xs">{t('setup.forms.protected')}</p>
          {field.sensitive === true && !encrypted && !guarded ? (
            <p className="text-warning text-xs" data-testid="form-editor-unguarded">
              {t('setup.forms.unguarded')}
            </p>
          ) : null}
          <NumberInput
            label={t('setup.forms.hintLength')}
            value={field.hintLength}
            min={0}
            max={4}
            step={1}
            onChange={(next) => update([...at, 'hintLength'], next)}
          />
        </>
      ) : null}
      {type === 'text' ? (
        <>
          <div className="grid grid-cols-2 gap-2">
            <NumberInput
              label={t('setup.forms.maxLength')}
              value={field.maxLength}
              min={1}
              max={10000}
              step={1}
              onChange={(next) => update([...at, 'maxLength'], next)}
            />
            <NumberInput
              label={t('setup.forms.lines')}
              value={field.lines}
              min={1}
              max={100}
              step={1}
              onChange={(next) => update([...at, 'lines'], next)}
            />
          </div>
          <TextMember
            label={t('setup.forms.pattern')}
            path={[...at, 'pattern']}
            value={field.pattern}
            maxLength={1000}
          />
        </>
      ) : null}
      {numeric || type === 'date' ? (
        <div className="grid grid-cols-2 gap-2">
          {(['min', 'max'] as const).map((limit) => (
            <TextMember
              key={limit}
              label={t(`setup.forms.${limit}`)}
              path={[...at, limit]}
              value={field[limit]}
              type={type === 'date' ? 'date' : 'text'}
              maxLength={30}
            />
          ))}
        </div>
      ) : null}
      {numeric ? (
        <NumberInput
          label={t('setup.forms.decimals')}
          value={field.decimals}
          min={0}
          max={10}
          step={1}
          onChange={(next) => update([...at, 'decimals'], next)}
        />
      ) : null}
      {type === 'number' || type === 'money' || type === 'date' ? (
        <FormatEditor path={[...at, 'format']} format={field.format} kinds={PAPER_KINDS[type]} />
      ) : null}
      {/* The words of a yes-or-no value it is filled from (kn-dev spec p8/45 R18). */}
      {type === 'text' && prefill !== '' ? (
        <PathFormat node={field} path={at} collection={collection} source={prefill} wordsOnly />
      ) : null}
      {type === 'checkbox' || type === 'choice' ? null : (
        <Labeled label={t('setup.documents.align')}>
          <NativeSelect
            value={textOf(field.align) || 'start'}
            onChange={(event) => update([...at, 'align'], event.target.value)}
          >
            {(['start', 'center', 'end'] as const).map((align) => (
              <option key={align} value={align}>
                {t(`setup.documents.align.${align}`)}
              </option>
            ))}
          </NativeSelect>
        </Labeled>
      )}
      {type === 'choice' ? (
        <div className="flex flex-col gap-2" data-testid="form-editor-options">
          <h4 className="font-medium text-sm">{t('setup.forms.options')}</h4>
          {options.map((option, position) => {
            const path: Path = [...at, 'options', position];
            const { place } = option;
            const chosen = selected[2] === 'options' && selected[3] === position;
            return (
              <fieldset
                key={position}
                className={`flex flex-col gap-2 rounded border p-2 ${chosen ? 'border-primary' : 'border-border'}`}
              >
                <legend className="px-1 text-xs">
                  <button
                    type="button"
                    className="underline"
                    aria-pressed={chosen}
                    onClick={() => onSelect([...path, 'place'])}
                  >
                    {t('setup.forms.option', { number: position + 1 })}
                  </button>
                </legend>
                <div className="flex items-end gap-1">
                  <div className="min-w-0 grow">
                    <Labeled label={t('setup.documents.label')}>
                      <Input
                        value={textOf(option.label)}
                        maxLength={200}
                        onChange={(event) => update([...path, 'label'], event.target.value)}
                      />
                    </Labeled>
                  </div>
                  <div className="w-20">
                    <Labeled label={t('setup.documents.value')}>
                      <Input
                        value={textOf(option.value)}
                        maxLength={100}
                        onChange={(event) => {
                          const value = event.target.value;
                          put({
                            ...field,
                            options: options.map((other, at) => (at === position ? { ...other, value } : other)),
                          });
                        }}
                      />
                    </Labeled>
                  </div>
                  {options.length > 2 ? (
                    <RemoveButton
                      label={t('setup.documents.remove')}
                      onClick={() => {
                        put({ ...field, options: options.filter((_, other) => other !== position) });
                        onSelect([...at, 'options', 0, 'place']);
                      }}
                    />
                  ) : null}
                </div>
                {chosen && isPlace(place) ? (
                  <PlaceFields place={place} sizes={sizes} onChange={(next) => update([...path, 'place'], next)} />
                ) : null}
              </fieldset>
            );
          })}
          <Button
            variant="ghost"
            size="sm"
            disabled={options.length >= 50}
            onClick={() => {
              const last = options.at(-1)?.place;
              const place = isPlace(last) ? last : { page: 1, x: 0, y: 0, width: 10, height: 10 };
              const values = new Set(options.map((option) => option.value));
              let number = options.length + 1;
              while (values.has(String(number))) number += 1;
              const text = String(number);
              const moved = movePlace(place, 0, place.height + 4, sizeAt(place));
              const added = { value: text, label: text, ...(inLayout ? {} : { place: moved }) };
              put({ ...field, options: [...options, added] });
              onSelect([...at, 'options', options.length, 'place']);
            }}
          >
            <Icon name="plus" />
            {t('setup.forms.addOption')}
          </Button>
        </div>
      ) : isPlace(field.place) ? (
        <PlaceFields place={field.place} sizes={sizes} onChange={(next) => update([...at, 'place'], next)} />
      ) : null}
    </div>
  );
}

/** The signature's or the date's box, and the statement shown before it (R19). */
export function SignatureInspector({
  signature,
  member,
  sizes,
  check,
  onChecked,
  onRemove,
}: {
  readonly signature: JsonObject;
  readonly member: 'place' | 'datePlace';
  readonly sizes: readonly PageSize[];
  readonly check: ReadonlySet<Place>;
  readonly onChecked: (places: readonly Place[]) => void;
  readonly onRemove: () => void;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const place = signature[member];
  return (
    <div className="flex flex-col gap-3" data-testid="form-editor-inspector">
      <div className="flex items-center justify-between gap-1">
        <h3 className="font-semibold text-sm">
          {t(member === 'place' ? 'setup.forms.signature' : 'setup.forms.date')}
        </h3>
        {member === 'datePlace' ? <RemoveButton label={t('setup.documents.remove')} onClick={onRemove} /> : null}
      </div>
      {isPlace(place) && check.has(place) ? (
        <div className="flex flex-wrap items-center gap-2 rounded border border-warning p-2 text-xs">
          <span className="grow">{t('setup.forms.checkBox')}</span>
          <Button variant="secondary" size="sm" onClick={() => onChecked([place])} testId="form-editor-checked">
            {t('setup.forms.checked')}
          </Button>
        </div>
      ) : null}
      <ProblemsAt path={['signature']} />
      {member === 'place' ? (
        <Labeled label={t('setup.forms.statement')}>
          <Textarea
            value={textOf(signature.statement)}
            maxLength={2000}
            onChange={(event) => update(['signature', 'statement'], event.target.value)}
            testId="form-editor-statement"
          />
        </Labeled>
      ) : null}
      {isPlace(place) ? (
        <PlaceFields place={place} sizes={sizes} onChange={(next) => update(['signature', member], next)} />
      ) : null}
    </div>
  );
}
