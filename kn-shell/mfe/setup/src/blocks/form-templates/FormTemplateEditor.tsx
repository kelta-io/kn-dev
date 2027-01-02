// `kn.form-template-editor` (kn-dev spec p6/17 R37–R39): one `form-templates` item, edited in place.
//
// - Fields: the PDF's page as core draws it with a box per field, the field list with the PDF's
//   fields that are not on the form yet first, the chosen box's form, and the preview.
// - A form designed as a layout (p6/18 R24) has the block canvas in place of the page image
//   (`LayoutDesign.tsx`) and no PDF to upload (R26).
// - Rules, Records, Settings and History.
// - A new edition: another PDF moves the draft's boxes and marks the changed ones; a copy starts
//   the next year's form under its own key.
// - Save, undo, the kept draft and the answer to a `409`: the edit session (p8/45), as the document
//   template editor.
import { EditSessionParts, UndoRedo } from '@kn/blocks/design';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Badge, Button, ErrorMessage, Icon, Page, PageHeader, Skeleton, TabList, TabsPanel, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { FORM_TEMPLATES } from '../../api.ts';
import { ConfigHistory } from '../config/ConfigHistory.tsx';
import { base64Of } from '../documents/base64.ts';
import { EditorContext, type EditorContextValue, ProblemsAt } from '../documents/editors.tsx';
import { useCollectionPaths } from '../documents/fields.tsx';
import { getAt, isObject, type JsonObject, moveAt, type Path, pointerOf, removeAt } from '../documents/model.ts';
import { type Problem, problemsOfError } from '../documents/Preview.tsx';
import { DOCUMENT_PROFILE, FORM_PROFILE } from '../documents/profiles.ts';
import { useBlockEditing } from '../documents/useBlockEditing.ts';
import { type LoadedTemplate, loadTemplate, useTemplateDraft } from '../documents/useTemplateDraft.ts';
import { detailOf } from '../flows/model.ts';
import { routeOf, text } from '../pages/props.ts';
import { CopyDialog } from './CopyDialog.tsx';
import { FieldInspector, SignatureInspector } from './FieldInspector.tsx';
import { FieldList } from './FieldList.tsx';
import { FormPreview, LayoutPreview } from './FormPreview.tsx';
import { inspect, useInspection } from './inspection.ts';
import { LAYOUT_FORMS, LayoutDesign } from './LayoutDesign.tsx';
import { isDesigned } from './layout.ts';
import {
  addAll,
  addField,
  blankField,
  boxesOf,
  choiceOffers,
  type FormBox,
  fieldOf,
  freePlace,
  isPlace,
  listOf,
  makeChoice,
  namesOf,
  newEdition,
  onPage,
  type Place,
  pdfBoxes,
  placeOfBox,
  renameField,
  textOf,
  type Unmapped,
  unmapped,
} from './model.ts';
import { PageCanvas } from './PageCanvas.tsx';
import { PdfInput } from './PdfInput.tsx';
import { reachesEncrypted, signerFields, signerPaths } from './paths.ts';
import { Rules, useWriteProblems, Writes } from './Rules.tsx';
import { Settings } from './Settings.tsx';

const LETTER = { width: 612, height: 792 };
const NOTHING: ReadonlySet<never> = new Set();

/**
 * What an upload left for the admin to look at: of that PDF, until the next save. Undoing the upload
 * takes them away, and redoing it brings them back.
 */
interface EditionNotes {
  readonly source: string;
  readonly savedAt: number | null;
  readonly check: ReadonlySet<Place>;
  readonly gone: readonly JsonObject[];
  readonly added: ReadonlySet<string>;
}
const NO_NOTES: EditionNotes = { source: '', savedAt: null, check: NOTHING, gone: [], added: NOTHING };

/** How often the admin asked to draw the layout again (p6/18 R20). */
const redrawOf = (item: JsonObject): number => Number(getAt(item, ['layout', 'redraw']) ?? 0);

/** The path of a field's first box. */
const boxPath = (item: JsonObject, index: number): Path => {
  const field = listOf(item.fields)[index];
  return isObject(field) && field.type === 'choice'
    ? ['fields', index, 'options', 0, 'place']
    : ['fields', index, 'place'];
};

function Editor({
  id,
  initial,
  listRoute,
  editRoute,
}: {
  readonly id: string;
  readonly initial: LoadedTemplate;
  readonly listRoute: string | undefined;
  readonly editRoute: string | undefined;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const [selected, setSelected] = useState<Path | null>(null);
  const [focus, setFocus] = useState<{ readonly pointer: string } | null>(null);
  const [page, setPage] = useState(1);
  const [tab, setTab] = useState('fields');
  const [noted, setNotes] = useState<EditionNotes>(NO_NOTES);
  const [allPages, setAllPages] = useState(false);
  const [declined, setDeclined] = useState<ReadonlySet<string>>(NOTHING);
  const [previewProblems, setPreviewProblems] = useState<readonly Problem[]>([]);
  const [copying, setCopying] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [uploadError, setUploadError] = useState<string | undefined>(undefined);
  const explain = useWriteProblems();
  const { session, state, saved, draft, change, update, dirty, busy, refusal, saveProblems } = useTemplateDraft(
    FORM_TEMPLATES,
    id,
    initial,
    explain,
  );
  const notes = noted.source === textOf(draft.source) && noted.savedAt === state.savedAt ? noted : NO_NOTES;
  const collection = textOf(draft.collection);
  const paths = useCollectionPaths(collection);
  const pdf = useInspection(textOf(draft.source), page);
  const { inspection } = pdf;
  const sizes = inspection?.sizes ?? [];
  const size = sizes.find((entry) => entry.number === page) ?? { number: page, ...LETTER };

  const problems = useMemo(() => [...saveProblems, ...previewProblems], [saveProblems, previewProblems]);
  const designed = isDesigned(draft);
  const editing = useBlockEditing(draft, change, FORM_PROFILE);
  const context: EditorContextValue = useMemo(
    () => ({
      profile: designed ? FORM_PROFILE : DOCUMENT_PROFILE,
      forms: designed ? LAYOUT_FORMS : {},
      update,
      problems,
      values: new Map(),
    }),
    [designed, update, problems],
  );
  const boxes = useMemo(() => boxesOf(draft), [draft]);
  const left = useMemo(() => (inspection === undefined ? [] : unmapped(draft, inspection)), [draft, inspection]);
  const offers = useMemo(
    () => (inspection === undefined ? [] : choiceOffers(draft, inspection, declined)),
    [draft, inspection, declined],
  );
  const toCheck = boxes.filter((box) => notes.check.has(box.place)).length;

  /** Selects a box and shows its page. */
  const select = (path: Path | null, item: JsonObject = draft) => {
    setSelected(path);
    const place = path === null ? undefined : getAt(item, path);
    if (isPlace(place) && (inspection === undefined || place.page <= inspection.pageCount)) setPage(place.page);
  };
  /** Puts a changed draft in place with one field selected and its box focused, ready for the arrows. */
  const show = (next: { readonly item: JsonObject; readonly index: number }) => {
    change(next.item);
    const path = boxPath(next.item, next.index);
    select(path, next.item);
    setFocus({ pointer: pointerOf(path) });
  };
  const addAt = (place: Place) =>
    show(addField(draft, blankField(place, t('setup.forms.newField'), namesOf(draft)), inspection));
  const map = (entry: Unmapped) => {
    if (inspection === undefined) return;
    if (entry.pdf.kind === 'signature') {
      update(['signature', 'place'], placeOfBox(entry.box, inspection));
      setSelected(['signature', 'place']);
      setPage(entry.box.page);
    } else show(addField(draft, fieldOf(entry, inspection, namesOf(draft)), inspection));
  };
  const addDate = () => {
    const signature = isObject(draft.signature) ? draft.signature.place : undefined;
    const beside = isPlace(signature) ? signature : { page, x: 40, y: 40, width: 100, height: 16 };
    const at = sizes.find((entry) => entry.number === beside.page);
    const place = freePlace(
      { ...beside, x: beside.x + beside.width + 12, width: 100 },
      [...boxes.map((box) => box.place), ...(inspection === undefined ? [] : pdfBoxes(inspection))],
      at,
    );
    update(['signature', 'datePlace'], place);
    setSelected(['signature', 'datePlace']);
    setPage(place.page);
    setFocus({ pointer: '/signature/datePlace' });
  };
  const checked = (places: readonly Place[]) =>
    setNotes((current) => ({
      ...current,
      check: new Set([...current.check].filter((place) => !places.includes(place))),
    }));

  const upload = async (file: File) => {
    setUploading(true);
    setUploadError(undefined);
    try {
      const source = await base64Of(file);
      const after = await inspect(queries, api, source);
      const edition = newEdition(draft, inspection ?? null, after, source);
      const before = new Set(inspection?.fields.map((field) => field.name));
      const added = inspection === undefined ? [] : after.fields.filter((field) => !before.has(field.name));
      change(edition.item);
      setNotes({
        source,
        savedAt: state.savedAt,
        check: edition.check,
        gone: edition.gone,
        added: new Set(added.map((field) => field.name)),
      });
      setDeclined(NOTHING);
      setSelected(null);
      setPage(1);
    } catch (error) {
      setUploadError(problemsOfError(error)[0]?.message ?? detailOf(error));
    } finally {
      setUploading(false);
    }
  };

  const nameOf = (box: FormBox): string =>
    box.kind === 'signature' ? t('setup.forms.signature') : box.kind === 'date' ? t('setup.forms.date') : box.label;
  const index = selected?.[0] === 'fields' ? Number(selected[1]) : -1;
  const field = listOf(draft.fields)[index];
  const signature = isObject(draft.signature) ? draft.signature : {};
  const label = textOf(draft.label) || textOf(draft.key);
  const pageCount = inspection?.pageCount ?? 1;
  const isEncrypted = (path: string) => reachesEncrypted(path, paths.schema, paths.targets);

  return (
    <EditorContext.Provider value={context}>
      <Page testId="form-editor">
        <PageHeader
          title={label}
          description={collection}
          actions={
            <div className="flex items-center gap-2">
              {dirty ? <Badge testId="form-editor-dirty">{t('setup.documents.unsaved')}</Badge> : null}
              {listRoute === undefined ? null : (
                <Button variant="ghost" onClick={() => navigation.navigate(listRoute)}>
                  {t('setup.documents.back')}
                </Button>
              )}
              {editRoute === undefined ? null : (
                <Button
                  variant="secondary"
                  disabled={dirty || busy}
                  onClick={() => setCopying(true)}
                  testId="form-editor-copy"
                >
                  {t('setup.forms.copy')}
                </Button>
              )}
              <UndoRedo of={session} />
              <Button onClick={() => void session.save()} disabled={!dirty || busy} testId="form-editor-save">
                {t('setup.documents.save')}
              </Button>
            </div>
          }
        />
        {copying && editRoute !== undefined ? (
          <CopyDialog
            item={saved}
            onClose={() => setCopying(false)}
            onCopied={(id) => {
              setCopying(false);
              navigation.navigate(editRoute, { id });
            }}
          />
        ) : null}
        <EditSessionParts session={session} onSave={() => void session.save()} />
        {refusal === null ? null : <ErrorMessage detail={refusal} />}
        {problems.length === 0 ? null : (
          <p role="status" className="text-danger text-sm" data-testid="form-editor-problem-count">
            {t('setup.documents.problemCount', { count: problems.length })}
          </p>
        )}
        <ProblemsAt path={[]} exact />
        <ProblemsAt path={['source']} />
        <ProblemsAt path={['fields']} exact />
        {tab === 'writes' ? null : <ProblemsAt path={['writes']} />}
        {toCheck === 0 ? null : (
          <div
            role="status"
            className="flex flex-wrap items-center gap-2 rounded border border-warning p-2 text-sm"
            data-testid="form-editor-to-check"
          >
            <span className="grow">{t('setup.forms.boxesToCheck', { count: toCheck })}</span>
            <Button variant="secondary" size="sm" onClick={() => checked([...notes.check])}>
              {t('setup.forms.allChecked')}
            </Button>
          </div>
        )}
        <TabList
          value={tab}
          onValueChange={setTab}
          label={t('setup.forms.tabs')}
          tabs={[
            { value: 'fields', label: t('setup.forms.fields') },
            { value: 'rules', label: t('setup.forms.rules') },
            { value: 'writes', label: t('setup.forms.writes') },
            { value: 'settings', label: t('setup.documents.settings') },
            { value: 'history', label: t('setup.documents.history') },
          ]}
        >
          <TabsPanel value="fields">
            {designed ? (
              <LayoutDesign
                item={draft}
                editing={editing}
                change={change}
                edit={(next) => session.edit(next)}
                paths={paths.values}
                isEncrypted={isEncrypted}
                preview={
                  <LayoutPreview
                    item={draft}
                    collection={collection}
                    dirty={dirty}
                    onProblems={(found) => setPreviewProblems(explain(found, draft))}
                    onRedraw={() => update(['layout', 'redraw'], redrawOf(draft) + 1)}
                  />
                }
              />
            ) : (
              <div className="grid grid-cols-1 gap-4 lg:grid-cols-[16rem_minmax(0,1fr)_20rem]">
                <FieldList
                  item={draft}
                  page={page}
                  allPages={allPages}
                  onAllPages={setAllPages}
                  unmapped={left}
                  offers={offers}
                  added={notes.added}
                  gone={notes.gone}
                  check={notes.check}
                  selected={selected}
                  onSelect={select}
                  onMap={map}
                  onMapAll={(entries) => {
                    if (inspection !== undefined) change(addAll(draft, inspection, entries, offers));
                  }}
                  onChoice={(group) => {
                    if (inspection !== undefined) show(makeChoice(draft, group, inspection));
                  }}
                  onSeparate={(group) => setDeclined((current) => new Set([...current, group.key]))}
                  onRestore={(at) => {
                    const back = notes.gone[at];
                    if (back === undefined) return;
                    // The new PDF has no such field: the box is on its own now, and to be checked.
                    const { pdfField: _pdfField, ...rest } = back;
                    const next = addField(draft, rest);
                    change(next.item);
                    const kept = boxesOf({ fields: [rest] }).map((box) => box.place);
                    setNotes((current) => ({
                      ...current,
                      check: new Set([...current.check, ...kept]),
                      gone: current.gone.filter((_, other) => other !== at),
                    }));
                  }}
                />
                <div className="flex min-w-0 flex-col gap-4">
                  <div className="flex flex-wrap items-center gap-2" role="toolbar" aria-label={t('setup.forms.tools')}>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => addAt(onPage({ page, x: 40, y: 40, width: 120, height: 14 }, size))}
                      testId="form-editor-add"
                    >
                      <Icon name="plus" />
                      {t('setup.forms.addField')}
                    </Button>
                    {isPlace(signature.datePlace) ? null : (
                      <Button variant="ghost" size="sm" onClick={addDate} testId="form-editor-add-date">
                        <Icon name="plus" />
                        {t('setup.forms.addDate')}
                      </Button>
                    )}
                    <span className="grow" />
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={t('setup.forms.previousPage')}
                      disabled={page <= 1}
                      onClick={() => setPage(page - 1)}
                    >
                      <Icon name="chevron-left" />
                    </Button>
                    <span className="text-sm" data-testid="form-editor-page-number">
                      {t('setup.forms.pageOf', { page, count: pageCount })}
                    </span>
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={t('setup.forms.nextPage')}
                      disabled={page >= pageCount}
                      onClick={() => setPage(page + 1)}
                    >
                      <Icon name="chevron-right" />
                    </Button>
                  </div>
                  {pdf.error === null ? null : (
                    <ErrorMessage title={t('setup.forms.pdfError')} detail={detailOf(pdf.error)} onRetry={pdf.retry} />
                  )}
                  <PageCanvas
                    size={size}
                    image={pdf.image}
                    boxes={boxes}
                    unmapped={left}
                    selected={selected}
                    check={notes.check}
                    focus={focus}
                    nameOf={nameOf}
                    onSelect={select}
                    onPlace={(path, place) => update(path, place)}
                    onDraw={addAt}
                    onMap={map}
                  />
                  <PdfInput
                    label={t('setup.forms.newEdition')}
                    disabled={uploading}
                    error={uploadError}
                    once
                    onFile={(file) => void upload(file)}
                    testId="form-editor-new-edition"
                  />
                  <FormPreview
                    item={draft}
                    collection={collection}
                    onProblems={(found) => setPreviewProblems(explain(found, draft))}
                  />
                </div>
                <div>
                  {isObject(field) && selected !== null ? (
                    <FieldInspector
                      field={field}
                      index={index}
                      count={listOf(draft.fields).length}
                      selected={selected}
                      names={namesOf(draft)}
                      collection={collection}
                      paths={paths.values}
                      isEncrypted={isEncrypted}
                      guarded={textOf(draft.readPermission) !== ''}
                      sizes={sizes}
                      check={notes.check}
                      onRename={(name) => change((current) => renameField(current, index, name))}
                      onRemove={() => {
                        change((current) => removeAt(current, ['fields', index]) as JsonObject);
                        setSelected(null);
                      }}
                      onMove={(delta) => {
                        change((current) => moveAt(current, ['fields', index], delta) as JsonObject);
                        setSelected(['fields', index + delta, ...selected.slice(2)]);
                      }}
                      onChecked={checked}
                      onSelect={setSelected}
                    />
                  ) : selected?.[0] === 'signature' ? (
                    <SignatureInspector
                      signature={signature}
                      member={selected[1] === 'datePlace' ? 'datePlace' : 'place'}
                      sizes={sizes}
                      check={notes.check}
                      onChecked={checked}
                      onRemove={() => {
                        update(['signature', 'datePlace'], undefined);
                        setSelected(null);
                      }}
                    />
                  ) : (
                    <p className="text-muted-fg text-sm">{t('setup.forms.chooseBox')}</p>
                  )}
                </div>
              </div>
            )}
          </TabsPanel>
          <TabsPanel value="rules">
            <Rules item={draft} />
          </TabsPanel>
          <TabsPanel value="writes">
            <Writes item={draft} paths={paths.values} isEncrypted={isEncrypted} />
          </TabsPanel>
          <TabsPanel value="settings">
            <Settings
              item={draft}
              signers={paths.schema === undefined ? [] : signerPaths(paths.schema, paths.targets)}
              signerFields={signerFields(textOf(draft.signer), paths.schema, paths.targets)}
            />
          </TabsPanel>
          <TabsPanel value="history">
            <ConfigHistory
              configType={FORM_TEMPLATES}
              id={id}
              readOnly={false}
              onReverted={() => void session.reload()}
            />
          </TabsPanel>
        </TabList>
      </Page>
    </EditorContext.Provider>
  );
}

export function FormTemplateEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const id = text(props.template);
  const loaded = useQuery({
    queryKey: ['form-editor', 'template', id],
    enabled: id !== null,
    queryFn: ({ signal }) => loadTemplate(api, FORM_TEMPLATES, id as string, signal),
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  if (id === null) return <ErrorMessage title={t('setup.documents.loadError')} />;
  if (loaded.isPending) return <Skeleton />;
  if (loaded.isError || loaded.data === undefined) {
    return <ErrorMessage title={t('setup.documents.loadError')} onRetry={() => void loaded.refetch()} />;
  }
  return (
    <Editor
      key={id}
      id={id}
      initial={loaded.data}
      listRoute={routeOf(props.listRoute)}
      editRoute={routeOf(props.editRoute)}
    />
  );
}
