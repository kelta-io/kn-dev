// The fields beside the page (kn-dev spec p6/17 R37, R39): the PDF's fields that are not on the
// form yet first, with the checkboxes that look like one choice, then the form's own fields, the
// signature and the date.
import { Badge, Button, Icon, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useEditor } from '../documents/editors.tsx';
import { isObject, type Json, type JsonObject, type Path, within } from '../documents/model.ts';
import {
  type CheckboxGroup,
  isPlace,
  listOf,
  needsLabel,
  objectsOf,
  onPageOnly,
  type Place,
  pageOfGroup,
  pdfLabel,
  textOf,
  type Unmapped,
} from './model.ts';

/** The places of one field: its own, or its options'. */
export const placesOf = (field: JsonObject): readonly Json[] =>
  field.type === 'choice' ? objectsOf(field.options).map((option) => option.place ?? null) : [field.place ?? null];

export function FieldList({
  item,
  page,
  allPages,
  onAllPages,
  unmapped,
  offers,
  added,
  gone,
  check,
  selected,
  onSelect,
  onMap,
  onMapAll,
  onChoice,
  onSeparate,
  onRestore,
}: {
  readonly item: JsonObject;
  /** The page shown, whose unmapped fields are listed unless `allPages`. */
  readonly page: number;
  readonly allPages: boolean;
  readonly onAllPages: (all: boolean) => void;
  readonly unmapped: readonly Unmapped[];
  readonly offers: readonly CheckboxGroup[];
  /** The PDF names a new edition added. */
  readonly added: ReadonlySet<string>;
  readonly gone: readonly JsonObject[];
  readonly check: ReadonlySet<Place>;
  readonly selected: Path | null;
  readonly onSelect: (path: Path) => void;
  readonly onMap: (entry: Unmapped) => void;
  /** Adds the listed fields. */
  readonly onMapAll: (entries: readonly Unmapped[]) => void;
  readonly onChoice: (group: CheckboxGroup) => void;
  readonly onSeparate: (group: CheckboxGroup) => void;
  readonly onRestore: (index: number) => void;
}): ReactNode {
  const t = useT();
  const { problems } = useEditor();
  const signature = isObject(item.signature) ? item.signature : {};
  const offered = new Set(offers.flatMap((group) => group.members.map((pdf) => pdf.name)));
  const everything = unmapped.filter((entry) => !offered.has(entry.pdf.name));
  const rest = allPages ? everything : onPageOnly(everything, page);
  const questions = allPages ? offers : offers.filter((group) => pageOfGroup(group) === page);
  const total = everything.length + offers.length;
  const shown = rest.length + questions.length;
  const elsewhere = [...everything.map((entry) => entry.box.page), ...offers.map(pageOfGroup)].some(
    (other) => other !== page,
  );
  const marked = (places: readonly (Json | undefined)[]) => places.some((place) => isPlace(place) && check.has(place));

  const row = (path: Path, first: Path, label: string, detail: string, badges: ReactNode) => {
    const chosen = selected !== null && path.every((part, index) => selected[index] === part);
    const failing = problems.some((problem) => within(problem.pointer, path));
    return (
      <li key={path.join('/')}>
        <button
          type="button"
          className={`flex w-full flex-wrap items-center gap-1 rounded border p-1 text-start text-xs ${
            chosen ? 'border-primary' : failing ? 'border-danger' : 'border-border'
          }`}
          aria-pressed={chosen}
          data-testid="form-editor-field"
          data-problem={failing ? 'true' : undefined}
          onClick={() => onSelect(first)}
        >
          <span className="min-w-0 grow">
            <span className="block truncate font-medium">{label}</span>
            <span className="block truncate text-muted-fg">{detail}</span>
          </span>
          {badges}
        </button>
      </li>
    );
  };
  const toCheck = <Badge tone="warning">{t('setup.forms.toCheck')}</Badge>;

  return (
    <div className="flex flex-col gap-4" data-testid="form-editor-fields">
      {gone.length === 0 ? null : (
        <section className="flex flex-col gap-1" data-testid="form-editor-gone">
          <h3 className="font-semibold text-sm">{t('setup.forms.gone')}</h3>
          <p className="text-muted-fg text-xs">{t('setup.forms.goneHint')}</p>
          <ul className="flex flex-col gap-1">
            {gone.map((field, index) => (
              <li key={textOf(field.name)} className="flex items-center gap-1 text-xs">
                <span className="min-w-0 grow truncate">{textOf(field.label)}</span>
                <Button variant="ghost" size="sm" onClick={() => onRestore(index)}>
                  {t('setup.forms.keep')}
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {total === 0 ? null : (
        <section className="flex flex-col gap-1" data-testid="form-editor-unmapped">
          <div className="flex items-center justify-between gap-1">
            <h3 className="font-semibold text-sm">
              {t(allPages || !elsewhere ? 'setup.forms.unmapped' : 'setup.forms.unmappedOnPage', {
                count: shown,
                page,
              })}
            </h3>
            {rest.some((entry) => entry.pdf.kind !== 'signature') ? (
              <Button variant="ghost" size="sm" onClick={() => onMapAll(rest)} testId="form-editor-map-all">
                {t(allPages || !elsewhere ? 'setup.forms.mapAll' : 'setup.forms.mapPage')}
              </Button>
            ) : null}
          </div>
          {elsewhere ? (
            <div>
              <Button
                variant="secondary"
                size="sm"
                aria-pressed={allPages}
                onClick={() => onAllPages(!allPages)}
                testId="form-editor-all-pages"
              >
                {t('setup.forms.allPages', { count: total })}
              </Button>
            </div>
          ) : null}
          {shown === 0 ? <p className="text-muted-fg text-xs">{t('setup.forms.pageDone')}</p> : null}
          <ul className="flex flex-col gap-1">
            {questions.map((group) => (
              <li
                key={group.key}
                className="flex flex-col gap-1 rounded border border-info p-1 text-xs"
                data-testid="form-editor-choice-offer"
              >
                <span>{t('setup.forms.choiceOffer', { count: group.members.length })}</span>
                <span className="text-muted-fg">{group.members.map(pdfLabel).join(', ')}</span>
                <span className="flex flex-wrap gap-1">
                  <Button variant="secondary" size="sm" onClick={() => onChoice(group)}>
                    {t('setup.forms.makeChoice')}
                  </Button>
                  <Button variant="ghost" size="sm" onClick={() => onSeparate(group)}>
                    {t('setup.forms.keepSeparate')}
                  </Button>
                </span>
              </li>
            ))}
            {rest.map((entry) => (
              <li key={entry.key}>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-auto w-full justify-start text-start"
                  onClick={() => onMap(entry)}
                  aria-label={t('setup.forms.map', { name: pdfLabel(entry.pdf) })}
                  testId="form-editor-unmapped-field"
                >
                  <Icon name="plus" />
                  <span className="min-w-0 grow truncate">{pdfLabel(entry.pdf)}</span>
                  {entry.pdf.kind === 'signature' ? <Badge>{t('setup.forms.signature')}</Badge> : null}
                  {allPages && elsewhere ? <Badge>{t('setup.forms.page', { number: entry.box.page })}</Badge> : null}
                  {added.has(entry.pdf.name) ? <Badge tone="info">{t('setup.forms.added')}</Badge> : null}
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className="flex flex-col gap-1">
        <h3 className="font-semibold text-sm">{t('setup.forms.onForm')}</h3>
        <ul className="flex flex-col gap-1">
          {listOf(item.fields).map((field, index) =>
            isObject(field)
              ? row(
                  ['fields', index],
                  field.type === 'choice' ? ['fields', index, 'options', 0, 'place'] : ['fields', index, 'place'],
                  textOf(field.label) || textOf(field.name),
                  textOf(field.prefill) || t('setup.forms.signerFills'),
                  <>
                    {needsLabel(field) ? <Badge tone="warning">{t('setup.forms.needsLabel')}</Badge> : null}
                    {marked(placesOf(field)) ? toCheck : null}
                  </>,
                )
              : null,
          )}
          {row(
            ['signature', 'place'],
            ['signature', 'place'],
            t('setup.forms.signature'),
            t('setup.forms.signatureHint'),
            marked([signature.place]) ? toCheck : null,
          )}
          {isPlace(signature.datePlace)
            ? row(
                ['signature', 'datePlace'],
                ['signature', 'datePlace'],
                t('setup.forms.date'),
                t('setup.forms.dateHint'),
                marked([signature.datePlace]) ? toCheck : null,
              )
            : null}
        </ul>
      </section>
    </div>
  );
}
