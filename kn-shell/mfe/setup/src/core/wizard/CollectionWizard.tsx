// The collection wizard (`core.collection-wizard`; spec p1/11 → Collection wizard, R18, C9):
// Basics → Fields → Authorization → Review, then one `POST /api/collection-definitions` and one
// object grant per profile given access (kn-dev spec p2/04 R15). The Authorization step is shown
// only to a caller who can create `profile-object-permissions`. Next is disabled only by the
// step's client checks; a server error sends the user back to Basics with each message at its
// input or field row, and never disables Next (finding 16).
import { RouteLink } from '@kn/blocks';
import { fetchAllPages, isApiError, type JsonApiResource, recordPath, sortParam } from '@kn/sdk';
import { recordKeys, useApi, useFieldTypes } from '@kn/sdk/react';
import { useMessages, useNavigation, usePermissions } from '@kn/shell-api';
import {
  Button,
  buttonVariants,
  Checkbox,
  ErrorMessage,
  Field,
  Input,
  Label,
  NativeSelect,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Stepper,
  Textarea,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { SETUP_MESSAGES } from '../../messages.ts';
import { FieldDialog } from '../FieldDialog.tsx';
import { EMPTY_FIELD, type FieldDraft, type FieldDraftErrors, typeLabel } from '../fields.ts';
import {
  ACTIONS,
  type Action,
  anyFlag,
  type Flags,
  NO_FLAGS,
  OBJECT_GRANTS,
  PROFILES,
  refOf,
  wizardGrantWrites,
} from '../profiles/grants.ts';
import {
  type Basics,
  checkBasics,
  type DefineErrors,
  defineBody,
  defineErrors,
  deriveName,
  displayFieldOf,
  displayFieldOptions,
  EMPTY_BASICS,
  NO_DEFINE_ERRORS,
} from './steps.ts';

const LIST_ROUTE = 'core.collections';
const DETAIL_ROUTE = 'core.collections.detail';
const TEMPLATES = ['custom'] as const;
const PROFILE_ROUTE = 'core.profiles.detail';

const ACTION_LABEL: Readonly<Record<Action, string>> = {
  canRead: 'core.profiles.read',
  canCreate: 'core.profiles.create',
  canEdit: 'core.profiles.edit',
  canDelete: 'core.profiles.delete',
};

type Step = 1 | 2 | 3 | 4;

/** A created collection whose grants did not all succeed: the profiles that failed. */
interface Created {
  readonly collection: string;
  readonly failed: readonly { readonly id: string; readonly name: string }[];
}

const profileName = (profile: JsonApiResource): string =>
  typeof profile.attributes.name === 'string' ? profile.attributes.name : profile.id;

interface DialogState {
  readonly key: number;
  readonly open: boolean;
  /** The row being edited, or null for a new field. */
  readonly index: number | null;
}

export function CollectionWizard(): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const types = useFieldTypes();
  const [step, setStep] = useState<Step>(1);
  const [basics, setBasics] = useState<Basics>(EMPTY_BASICS);
  const [touched, setTouched] = useState(false);
  const [template, setTemplate] = useState<string>('custom');
  const [fields, setFields] = useState<FieldDraft[]>([]);
  const [chosenDisplayField, setChosenDisplayField] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState>({ key: 0, open: false, index: null });
  const [errors, setErrors] = useState<DefineErrors>(NO_DEFINE_ERRORS);
  const [busy, setBusy] = useState(false);
  const permissions = usePermissions();
  const authorize = permissions.objectPermissions[OBJECT_GRANTS]?.canCreate !== false;
  const profiles = useQuery({
    queryKey: [...recordKeys.collection(client.slug, PROFILES), 'list', 'all-pages', 'by-name'],
    enabled: authorize,
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(client, recordPath(PROFILES), [sortParam('name')], { signal }),
  });
  const [grants, setGrants] = useState<ReadonlyMap<string, Flags>>(new Map());
  const [created, setCreated] = useState<Created | null>(null);
  const review: Step = authorize ? 4 : 3;
  const chosen = (profiles.data ?? []).filter((profile) => anyFlag(grants.get(profile.id) ?? NO_FLAGS));
  const setGrant = (profile: string, action: Action, on: boolean): void => {
    setGrants((current) => {
      const next = new Map(current);
      next.set(profile, { ...(current.get(profile) ?? NO_FLAGS), [action]: on });
      return next;
    });
  };

  const basicsProblems = checkBasics(basics);
  const basicsValid = Object.keys(basicsProblems).length === 0;
  const displayField = displayFieldOf(chosenDisplayField, fields, types.data);
  const textFields = displayFieldOptions(fields, types.data);

  const basicsError = (key: 'displayName' | 'name' | 'description' | 'active'): string | undefined => {
    const own = key === 'displayName' || key === 'name' ? basicsProblems[key] : undefined;
    return errors.basics[key] ?? (touched && own !== undefined ? t(own) : undefined);
  };
  const editBasics = (change: Partial<Basics>, key: keyof Basics): void => {
    setTouched(true);
    setBasics((current) => {
      const next = { ...current, ...change };
      return change.displayName !== undefined && !next.nameEdited
        ? { ...next, name: deriveName(change.displayName) }
        : next;
    });
    if (errors.basics[key] !== undefined) {
      const { [key]: _cleared, ...rest } = errors.basics;
      setErrors({ ...errors, basics: rest });
    }
  };

  const openDialog = (index: number | null): void =>
    setDialog((current) => ({ key: current.key + 1, open: true, index }));
  const saveField = (draft: FieldDraft): void => {
    const index = dialog.index;
    setFields((current) => (index === null ? [...current, draft] : current.map((f, i) => (i === index ? draft : f))));
    if (index !== null && errors.rows[index] !== undefined) {
      const { [index]: _cleared, ...rest } = errors.rows;
      setErrors({ ...errors, rows: rest });
    }
    setDialog((current) => ({ ...current, open: false }));
  };
  const removeField = (index: number): void => {
    setFields((current) => current.filter((_, i) => i !== index));
    // Row errors are positional: they no longer describe the rows after the removed one.
    setErrors((current) => ({ ...current, rows: {} }));
  };
  const uniqueName = (draft: FieldDraft): FieldDraftErrors =>
    fields.some((field, i) => i !== dialog.index && field.name === draft.name)
      ? { name: 'core.field.error.duplicate' }
      : {};

  const next = (): void => {
    setTouched(true);
    if (step === 1 && !basicsValid) {
      return;
    }
    setStep((current) => (current >= review ? review : ((current + 1) as Step)));
  };

  const create = async (): Promise<void> => {
    setBusy(true);
    try {
      const response = await client.post<{ data: JsonApiResource }>(
        '/api/collection-definitions',
        defineBody(basics, fields, displayField, types.data),
      );
      await queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, 'collections') });
      // Spec p2/40: the definition resource links its `collections` record.
      const collection = refOf(response.data.data, 'collection') || response.data.data.id;
      // R15: one grant per profile with a flag; a failed grant does not undo the collection.
      const failed: { id: string; name: string }[] = [];
      for (const { profile, body } of authorize ? wizardGrantWrites(collection, grants) : []) {
        try {
          await client.post(recordPath(OBJECT_GRANTS), body);
        } catch {
          const row = profiles.data?.find((p) => p.id === profile);
          failed.push({ id: profile, name: row === undefined ? profile : profileName(row) });
        }
      }
      if (failed.length === 0) {
        navigation.navigate(DETAIL_ROUTE, { id: collection });
      } else {
        setCreated({ collection, failed });
      }
    } catch (error) {
      setErrors(
        isApiError(error)
          ? defineErrors(error, t('core.wizard.failed'))
          : { ...NO_DEFINE_ERRORS, summary: [t('core.wizard.failed')] },
      );
      setStep(1);
    } finally {
      setBusy(false);
    }
  };

  const editing = dialog.index === null ? undefined : fields[dialog.index];

  return (
    <Page testId="collection-wizard-page">
      <PageHeader title={t('core.wizard.title')} />
      <Stepper
        testId="wizard-step-indicator"
        circleTestIdPrefix="wizard-step-circle-"
        current={step}
        steps={[
          { label: t('core.wizard.basics') },
          { label: t('core.wizard.fields') },
          ...(authorize ? [{ label: t('core.wizard.authorization') }] : []),
          { label: t('core.wizard.review') },
        ]}
      />

      {created === null ? null : (
        <Section title={t('core.wizard.authorization')}>
          <div role="alert" data-testid="wizard-grant-failures" className="flex flex-col gap-2 text-sm">
            <p>{t('core.wizard.authorization.failed')}</p>
            <ul className="list-disc pl-5">
              {created.failed.map((profile) => (
                <li key={profile.id}>
                  <RouteLink route={PROFILE_ROUTE} params={{ id: profile.id }}>
                    {profile.name}
                  </RouteLink>
                </li>
              ))}
            </ul>
            <div>
              <RouteLink
                route={DETAIL_ROUTE}
                params={{ id: created.collection }}
                className={buttonVariants({ variant: 'secondary' })}
              >
                {t('core.wizard.authorization.open')}
              </RouteLink>
            </div>
          </div>
        </Section>
      )}

      {step === 1 ? (
        <Section title={t('core.wizard.basics')}>
          {errors.summary.length === 0 ? null : (
            <ErrorMessage title={t('core.wizard.failed')} detail={errors.summary.join(' ')} />
          )}
          {Object.keys(errors.rows).length === 0 ? null : (
            <p role="alert" className="text-danger text-sm">
              {t('core.wizard.fieldErrors')}
            </p>
          )}
          <div className="flex max-w-xl flex-col gap-4">
            <Field
              id="wizard-display-name"
              label={t('core.wizard.displayName')}
              required
              error={basicsError('displayName')}
            >
              {(aria) => (
                <Input
                  {...aria}
                  testId="wizard-display-name-input"
                  autoComplete="off"
                  value={basics.displayName}
                  onChange={(event) => editBasics({ displayName: event.target.value }, 'displayName')}
                />
              )}
            </Field>
            <Field
              id="wizard-name"
              label={t('core.wizard.name')}
              description={t('core.wizard.nameHint')}
              required
              error={basicsError('name')}
            >
              {(aria) => (
                <Input
                  {...aria}
                  testId="wizard-name-input"
                  autoComplete="off"
                  value={basics.name}
                  onChange={(event) => editBasics({ name: event.target.value, nameEdited: true }, 'name')}
                />
              )}
            </Field>
            <Field id="wizard-description" label={t('core.wizard.description')} error={basicsError('description')}>
              {(aria) => (
                <Textarea
                  {...aria}
                  testId="wizard-description-input"
                  value={basics.description}
                  onChange={(event) => editBasics({ description: event.target.value }, 'description')}
                />
              )}
            </Field>
            <div className="flex items-center gap-2">
              <Checkbox
                id="wizard-active"
                testId="wizard-active-checkbox"
                checked={basics.active}
                onCheckedChange={(checked) => editBasics({ active: checked === true }, 'active')}
              />
              <Label htmlFor="wizard-active">{t('core.wizard.active')}</Label>
            </div>
          </div>
        </Section>
      ) : null}

      {step === 2 ? (
        <Section title={t('core.wizard.fields')}>
          <fieldset className="flex flex-wrap gap-2">
            <legend className="mb-2 font-medium text-sm">{t('core.wizard.template')}</legend>
            {TEMPLATES.map((key) => (
              <Button
                key={key}
                variant={template === key ? 'primary' : 'secondary'}
                aria-pressed={template === key}
                testId={`wizard-template-${key}`}
                onClick={() => setTemplate(key)}
              >
                {t(`core.wizard.template.${key}`)}
              </Button>
            ))}
          </fieldset>
          <div>
            <Button variant="secondary" testId="wizard-add-field-button" onClick={() => openDialog(null)}>
              {t('core.wizard.addField')}
            </Button>
          </div>
          {fields.length === 0 ? (
            <p data-testid="wizard-no-fields" className="text-muted-fg text-sm">
              {t('core.wizard.noFields')}
            </p>
          ) : (
            <table data-testid="wizard-fields-table" className="w-full text-left text-sm">
              <thead className="text-muted-fg">
                <tr>
                  <th className="py-2 pr-4 font-medium">{t('core.field.name')}</th>
                  <th className="py-2 pr-4 font-medium">{t('core.field.displayName')}</th>
                  <th className="py-2 pr-4 font-medium">{t('core.field.type')}</th>
                  <th className="py-2 pr-4 font-medium">{t('core.field.required')}</th>
                  <th className="py-2 font-medium">
                    <span className="sr-only">{t('core.field.actions')}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {fields.map((field, index) => (
                  <tr key={field.name} data-testid={`wizard-field-row-${index}`} className="border-border border-t">
                    <td className="py-2 pr-4 font-mono">{field.name}</td>
                    <td className="py-2 pr-4">
                      {field.displayName}
                      {errors.rows[index] === undefined ? null : (
                        <p role="alert" className="text-danger text-xs">
                          {errors.rows[index]}
                        </p>
                      )}
                    </td>
                    <td className="py-2 pr-4">{typeLabel(types.data, field.type)}</td>
                    <td className="py-2 pr-4">{t(field.required ? 'core.field.yes' : 'core.field.no')}</td>
                    <td className="flex justify-end gap-1 py-2">
                      <Button
                        variant="ghost"
                        size="sm"
                        testId={`wizard-edit-field-${index}`}
                        aria-label={t('core.field.editNamed', { name: field.name })}
                        onClick={() => openDialog(index)}
                      >
                        {t('core.field.edit')}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        testId={`wizard-remove-field-${index}`}
                        aria-label={t('core.field.removeNamed', { name: field.name })}
                        onClick={() => removeField(index)}
                      >
                        {t('core.field.remove')}
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </Section>
      ) : null}

      {authorize && step === 3 ? (
        <Section title={t('core.wizard.authorization')}>
          <div data-testid="wizard-authorization-step" className="flex flex-col gap-4">
            <p className="text-muted-fg text-sm">{t('core.wizard.authorization.description')}</p>
            {profiles.isPending ? (
              <div aria-busy="true">
                <Skeleton className="h-32 w-full" />
              </div>
            ) : profiles.isError ? (
              <ErrorMessage
                detail={t('core.profiles.loadFailed')}
                onRetry={() => void profiles.refetch()}
                retryLabel={t('ui.error.retry')}
              />
            ) : (
              <table className="w-full text-left text-sm">
                <thead className="text-muted-fg">
                  <tr>
                    <th className="py-2 pr-4 font-medium">{t('core.wizard.authorization.profile')}</th>
                    {ACTIONS.map((action) => (
                      <th key={action} className="py-2 pr-4 font-medium">
                        {t(ACTION_LABEL[action])}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {profiles.data.map((profile) => {
                    const flags = grants.get(profile.id) ?? NO_FLAGS;
                    const name = profileName(profile);
                    return (
                      <tr key={profile.id} className="border-border border-t">
                        <td className="py-2 pr-4">{name}</td>
                        {ACTIONS.map((action) => (
                          <td key={action} className="py-2 pr-4">
                            <Checkbox
                              aria-label={`${name}: ${t(ACTION_LABEL[action])}`}
                              checked={flags[action]}
                              onCheckedChange={(on) => setGrant(profile.id, action, on === true)}
                            />
                          </td>
                        ))}
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </div>
        </Section>
      ) : null}

      {step === review ? (
        <Section title={t('core.wizard.review')}>
          <dl className="grid max-w-xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
            <dt className="text-muted-fg">{t('core.wizard.displayName')}</dt>
            <dd data-testid="wizard-review-display-name">{basics.displayName}</dd>
            <dt className="text-muted-fg">{t('core.wizard.name')}</dt>
            <dd data-testid="wizard-review-name" className="font-mono">
              {basics.name}
            </dd>
            <dt className="text-muted-fg">{t('core.wizard.description')}</dt>
            <dd data-testid="wizard-review-description">{basics.description}</dd>
            <dt className="text-muted-fg">{t('core.wizard.status')}</dt>
            <dd data-testid="wizard-review-status">
              {t(basics.active ? 'core.wizard.activeYes' : 'core.wizard.activeNo')}
            </dd>
            {authorize ? (
              <>
                <dt className="text-muted-fg">{t('core.wizard.authorization.review')}</dt>
                <dd>
                  {chosen.length === 0 ? (
                    t('core.wizard.authorization.none')
                  ) : (
                    <ul data-testid="wizard-review-grants">
                      {chosen.map((profile) => {
                        const flags = grants.get(profile.id) ?? NO_FLAGS;
                        return (
                          <li key={profile.id}>
                            {t('core.wizard.authorization.reviewRow', {
                              profile: profileName(profile),
                              actions: ACTIONS.filter((action) => flags[action])
                                .map((action) => t(ACTION_LABEL[action]))
                                .join(', '),
                            })}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </dd>
              </>
            ) : null}
            <dt className="text-muted-fg">{t('core.wizard.fields')}</dt>
            <dd>
              {fields.length === 0 ? (
                t('core.wizard.noFields')
              ) : (
                <ul data-testid="wizard-review-fields">
                  {fields.map((field) => (
                    <li key={field.name}>
                      {t('core.wizard.reviewField', {
                        displayName: field.displayName,
                        type: typeLabel(types.data, field.type),
                      })}
                    </li>
                  ))}
                </ul>
              )}
            </dd>
          </dl>
          <Field
            id="wizard-display-field"
            label={t('core.wizard.displayField')}
            description={t('core.wizard.displayFieldHint')}
            className="max-w-xl"
          >
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="wizard-display-field-select"
                disabled={textFields.length === 0}
                value={displayField}
                onChange={(event) => setChosenDisplayField(event.target.value)}
              >
                {textFields.length === 0 ? <option value="">{t('core.wizard.displayFieldNone')}</option> : null}
                {textFields.map((field) => (
                  <option key={field.name} value={field.name}>
                    {field.displayName}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
        </Section>
      ) : null}

      <div className="flex flex-wrap justify-between gap-2">
        <Button variant="ghost" testId="wizard-cancel-button" onClick={() => navigation.navigate(LIST_ROUTE)}>
          {t('core.wizard.cancel')}
        </Button>
        <div className="flex gap-2">
          {step === 1 ? null : (
            <Button
              variant="secondary"
              testId="wizard-back-button"
              onClick={() => setStep((current) => (current === 1 ? 1 : ((current - 1) as Step)))}
            >
              {t('core.wizard.back')}
            </Button>
          )}
          {step === review ? (
            <Button
              testId="wizard-create-button"
              disabled={busy || created !== null}
              aria-busy={busy || undefined}
              onClick={() => void create()}
            >
              {t('core.wizard.create')}
            </Button>
          ) : (
            <Button testId="wizard-next-button" disabled={step === 1 && !basicsValid} onClick={next}>
              {t('core.wizard.next')}
            </Button>
          )}
        </div>
      </div>

      <FieldDialog
        key={dialog.key}
        open={dialog.open}
        onOpenChange={(open) => setDialog((current) => ({ ...current, open }))}
        mode={editing === undefined ? 'create' : 'edit'}
        locked={false}
        initial={editing ?? EMPTY_FIELD}
        types={types.data}
        fields={fields}
        check={uniqueName}
        onSubmit={saveField}
      />
    </Page>
  );
}
