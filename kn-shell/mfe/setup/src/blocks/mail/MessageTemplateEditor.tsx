// `kn.message-template-editor` (kn-dev spec p8/45 R37-R39): one `message-templates` item, edited in
// place.
//
// - Design: the subject, the mail's blocks on the shared canvas (R26) or its HTML, the selected
//   block's form, and the mail as it would be sent beside them (`MailPreview.tsx`).
// - Variables; Settings (name, category, transactional, the other channels); Send a test, which
//   sends the saved version with the sample values; History.
// - Going on in HTML starts from the HTML the blocks make. There is no way back but an empty mail.
// - Save, undo, the kept draft and the answer to a `409`: the edit session (R1).
import { EditSessionParts, UndoRedo } from '@kn/blocks/design';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  AlertDialog,
  Badge,
  Button,
  ErrorMessage,
  Input,
  NativeSelect,
  Page,
  PageHeader,
  Skeleton,
  TabList,
  TabsPanel,
  Textarea,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { MESSAGE_TEMPLATES } from '../../api.ts';
import { ConfigHistory } from '../config/ConfigHistory.tsx';
import { ItemProvenance } from '../config/provenance.tsx';
import { Canvas, Palette } from '../documents/Canvas.tsx';
import { EditorContext, type EditorContextValue, ProblemsAt } from '../documents/editors.tsx';
import { BlockInspector } from '../documents/Inspector.tsx';
import { Labeled } from '../documents/labels.tsx';
import { isObject, type JsonObject } from '../documents/model.ts';
import type { Problem } from '../documents/Preview.tsx';
import { EMAIL_PROFILE } from '../documents/profiles.ts';
import { useBlockEditing } from '../documents/useBlockEditing.ts';
import { type LoadedTemplate, loadTemplate, useTemplateDraft } from '../documents/useTemplateDraft.ts';
import { detailOf } from '../flows/model.ts';
import { TestSend } from '../notify/EmailTestSend.tsx';
import { routeOf, text } from '../pages/props.ts';
import { MAIL_FORMS, MailVariables } from './forms.tsx';
import { drawMail, MailPreview, mailProblems, useMailPreview } from './MailPreview.tsx';
import { asBlocks, asHtml, isDesigned, previewed, printable } from './mail.ts';
import { Settings } from './Settings.tsx';
import { Variables } from './Variables.tsx';

const NO_VALUES: ReadonlyMap<string, string> = new Map();
const textOf = (value: unknown): string => (typeof value === 'string' ? value : '');

function Editor({
  id,
  initial,
  listRoute,
}: {
  readonly id: string;
  readonly initial: LoadedTemplate;
  readonly listRoute: string | undefined;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [tab, setTab] = useState('design');
  const [samples, setSamples] = useState<JsonObject>({});
  const [leaving, setLeaving] = useState(false);
  const [notHtml, setNotHtml] = useState<string | null>(null);
  const { session, saved, draft, change, update, dirty, busy, refusal, saveProblems } = useTemplateDraft(
    MESSAGE_TEMPLATES,
    id,
    initial,
  );
  const designed = isDesigned(draft);
  const editing = useBlockEditing(draft, change, EMAIL_PROFILE);
  const { selected, target, block } = editing;
  const preview = useMailPreview(draft, samples);
  const variables = isObject(draft.variables) ? draft.variables : undefined;

  // The preview makes the save's checks, so one fault is not said twice.
  const problems = useMemo<readonly Problem[]>(() => {
    const said = new Set(saveProblems.map(({ pointer, message }) => `${pointer} ${message}`));
    return [
      ...saveProblems,
      ...preview.problems.filter(
        ({ pointer, message }) => !pointer.startsWith('/values/') && !said.has(`${pointer} ${message}`),
      ),
    ];
  }, [saveProblems, preview.problems]);
  const context: EditorContextValue = useMemo(
    () => ({ profile: EMAIL_PROFILE, forms: MAIL_FORMS, update, problems, values: NO_VALUES }),
    [update, problems],
  );

  /** The mail goes on as the HTML its blocks make, as they stand now. */
  async function writeHtml(): Promise<void> {
    setNotHtml(null);
    const template = previewed(draft);
    try {
      const source =
        template === null ? { html: '<p></p>', text: '' } : (await drawMail(api, template, samples)).source;
      if (source === null) return;
      change((now) => asHtml(now, source));
      editing.select(null);
    } catch (error) {
      setNotHtml(mailProblems(error).length > 0 ? t('setup.mail.notHtmlYet') : detailOf(error));
    }
  }

  /** What a test sends: the saved version, with the samples its own variables take. */
  async function message(): Promise<Readonly<Record<string, unknown>>> {
    const { values } = await drawMail(api, previewed(saved) ?? {}, samples);
    return { templateKey: saved.key, locale: saved.locale, variables: values };
  }

  return (
    <EditorContext.Provider value={context}>
      <MailVariables.Provider value={draft.variables}>
        <Page testId="mail-editor">
          <PageHeader
            title={textOf(draft.name) || textOf(draft.key)}
            description={`${textOf(draft.key)} (${textOf(draft.locale)})`}
            actions={
              <div className="flex items-center gap-2">
                {dirty ? <Badge testId="mail-editor-dirty">{t('setup.documents.unsaved')}</Badge> : null}
                {listRoute === undefined ? null : (
                  <Button variant="ghost" onClick={() => navigation.navigate(listRoute)}>
                    {t('setup.documents.back')}
                  </Button>
                )}
                <UndoRedo of={session} />
                <Button onClick={() => void session.save()} disabled={!dirty || busy} testId="mail-editor-save">
                  {t('setup.documents.save')}
                </Button>
              </div>
            }
          />
          <ItemProvenance configType={MESSAGE_TEMPLATES} id={id} />
          <EditSessionParts session={session} onSave={() => void session.save()} />
          {refusal === null ? null : <ErrorMessage detail={refusal} />}
          {problems.length === 0 ? null : (
            <p role="status" className="text-danger text-sm" data-testid="mail-editor-problem-count">
              {t('setup.documents.problemCount', { count: problems.length })}
            </p>
          )}
          <ProblemsAt path={[]} exact />
          <TabList
            value={tab}
            onValueChange={setTab}
            label={t('setup.documents.tabs')}
            tabs={[
              { value: 'design', label: t('setup.documents.design') },
              { value: 'variables', label: t('setup.mail.variables') },
              { value: 'settings', label: t('setup.documents.settings') },
              { value: 'test', label: t('setup.mail.sendTest') },
              { value: 'history', label: t('setup.documents.history') },
            ]}
          >
            <TabsPanel value="design">
              <div className="flex flex-col gap-4">
                <div className="flex flex-wrap items-end gap-2">
                  <div className="min-w-64 grow">
                    <Labeled label={t('setup.mail.subject')}>
                      <Input
                        value={textOf(draft.subject)}
                        maxLength={500}
                        onChange={(event) => update(['subject'], event.target.value)}
                        testId="mail-editor-subject"
                      />
                    </Labeled>
                  </div>
                  <Labeled label={t('setup.mail.insert')}>
                    <NativeSelect
                      value=""
                      onChange={(event) => update(['subject'], `${textOf(draft.subject)}{{ ${event.target.value} }}`)}
                      testId="mail-editor-insert"
                    >
                      <option value="">{t('setup.documents.choose')}</option>
                      {printable(draft.variables).map((name) => (
                        <option key={name} value={name}>
                          {name}
                        </option>
                      ))}
                    </NativeSelect>
                  </Labeled>
                  {designed ? (
                    <Button variant="ghost" onClick={() => void writeHtml()} testId="mail-editor-write-html">
                      {t('setup.mail.writeHtml')}
                    </Button>
                  ) : (
                    <Button variant="ghost" onClick={() => setLeaving(true)} testId="mail-editor-use-blocks">
                      {t('setup.mail.useBlocks')}
                    </Button>
                  )}
                </div>
                <ProblemsAt path={['subject']} />
                {notHtml === null ? null : <ErrorMessage detail={notHtml} testId="mail-editor-not-html" />}
                {designed ? (
                  <ProblemsAt path={['body']} exact />
                ) : (
                  <>
                    <ProblemsAt path={['html']} />
                    <ProblemsAt path={['text']} />
                  </>
                )}
                <div
                  className={`grid grid-cols-1 gap-4 ${designed ? 'xl:grid-cols-[9rem_minmax(0,1fr)_20rem]' : 'xl:grid-cols-2'}`}
                >
                  {designed ? (
                    <>
                      <Palette target={target} onAdd={editing.add} />
                      <Canvas
                        item={draft}
                        selected={selected}
                        target={target}
                        onSelect={editing.select}
                        onTarget={editing.choose}
                        onMove={editing.move}
                        onRemove={editing.remove}
                      />
                      {selected !== null && block !== undefined ? (
                        <BlockInspector block={block} path={selected} />
                      ) : (
                        <p className="text-muted-fg text-sm">{t('setup.mail.pickBlock')}</p>
                      )}
                    </>
                  ) : (
                    <>
                      <Labeled label={t('setup.mail.part.html')}>
                        <Textarea
                          className="font-mono text-xs"
                          rows={20}
                          spellCheck={false}
                          value={textOf(draft.html)}
                          onChange={(event) => update(['html'], event.target.value)}
                          testId="mail-editor-html"
                        />
                      </Labeled>
                      <Labeled label={t('setup.mail.part.text')}>
                        <Textarea
                          className="font-mono text-xs"
                          rows={20}
                          spellCheck={false}
                          value={textOf(draft.text)}
                          onChange={(event) => update(['text'], event.target.value === '' ? null : event.target.value)}
                          testId="mail-editor-text"
                        />
                      </Labeled>
                    </>
                  )}
                </div>
                <MailPreview state={preview} variables={variables} values={samples} onValues={setSamples} />
              </div>
            </TabsPanel>
            <TabsPanel value="variables">
              <Variables item={draft} change={change} />
            </TabsPanel>
            <TabsPanel value="settings">
              <Settings item={draft} update={update} />
            </TabsPanel>
            <TabsPanel value="test">
              <div className="flex max-w-xl flex-col gap-3" data-testid="mail-editor-test">
                <p className="text-muted-fg text-sm">{t('setup.mail.testHint')}</p>
                {dirty ? (
                  <p role="status" className="text-sm text-warning" data-testid="mail-editor-test-unsaved">
                    {t('setup.mail.testUnsaved')}
                  </p>
                ) : null}
                <TestSend message={message} />
              </div>
            </TabsPanel>
            <TabsPanel value="history">
              <ConfigHistory
                configType={MESSAGE_TEMPLATES}
                id={id}
                readOnly={false}
                onReverted={() => void session.reload()}
              />
            </TabsPanel>
          </TabList>
          <AlertDialog
            open={leaving}
            onOpenChange={setLeaving}
            title={t('setup.mail.useBlocksTitle')}
            description={t('setup.mail.useBlocksWarning')}
            confirmLabel={t('setup.mail.useBlocks')}
            cancelLabel={t('setup.documents.cancel')}
            tone="danger"
            onConfirm={() => {
              change(asBlocks);
              setLeaving(false);
            }}
            testId="mail-editor-blocks-dialog"
            confirmTestId="mail-editor-blocks-confirm"
          />
        </Page>
      </MailVariables.Provider>
    </EditorContext.Provider>
  );
}

export function MessageTemplateEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const id = text(props.template);
  const loaded = useQuery({
    queryKey: ['mail-editor', 'template', id],
    enabled: id !== null,
    queryFn: ({ signal }) => loadTemplate(api, MESSAGE_TEMPLATES, id as string, signal),
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  if (id === null) return <ErrorMessage title={t('setup.documents.loadError')} />;
  if (loaded.isPending) return <Skeleton />;
  if (loaded.isError || loaded.data === undefined) {
    return <ErrorMessage title={t('setup.documents.loadError')} onRetry={() => void loaded.refetch()} />;
  }
  return <Editor key={id} id={id} initial={loaded.data} listRoute={routeOf(props.listRoute)} />;
}
