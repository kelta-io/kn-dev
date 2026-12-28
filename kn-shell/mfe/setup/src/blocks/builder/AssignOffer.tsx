// Who sees a record page or form (kn-dev spec p2/35 R16, p8/38 R9-R11, R15): the bar's button says
// it for a published view and opens the offer, which also opens after a publish while nobody sees
// the view. The offer assigns the view to everyone or to chosen profiles.
import { Button, toast, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { type Audience, assignmentFor, viewOf } from './recordPage.ts';
import { shownTo, type Usage } from './store.ts';

/** The copy of each record view kind's offer. */
const ASSIGN_COPY = {
  'detail.page': {
    offer: 'core.builder.assignOffer',
    done: 'core.builder.assigned',
    failed: 'core.builder.assignFailed',
  },
  'form.page': {
    offer: 'core.builder.assignFormOffer',
    done: 'core.builder.assignedForm',
    failed: 'core.builder.assignFormFailed',
  },
} as const;

/** "Shown to everyone", "Shown to Sales, Support" or "Not used yet" (R11). */
export function UsageButton(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const usage = useBuilder((state) => state.usage);
  const view = useBuilder((state) => state.row?.name ?? '');
  const open = useBuilder((state) => state.assigning !== 'none');
  if (usage === null) {
    return null;
  }
  const audiences = usage === 'failed' ? [] : shownTo(usage, view);
  const profiles = audiences.filter((item): item is string => item !== null);
  const everyone = profiles.length < audiences.length;
  const text =
    usage === 'failed'
      ? t('core.builder.usageUnknown')
      : audiences.length === 0
        ? t('core.builder.usageNone')
        : t(
            everyone
              ? profiles.length === 0
                ? 'core.builder.usageEveryone'
                : 'core.builder.usageEveryoneAnd'
              : 'core.builder.usageProfiles',
            { profiles: profiles.join(', ') },
          );
  return (
    <Button
      variant="secondary"
      size="sm"
      data-testid="builder-usage"
      aria-expanded={open}
      onClick={() => store.toggleOffer()}
    >
      {text}
    </Button>
  );
}

/** What choosing `profile` does: the view it replaces, or that it shows this one already (R9). */
function Effect({
  usage,
  view,
  profile,
}: {
  readonly usage: Usage;
  readonly view: string;
  readonly profile: Audience;
}): ReactNode {
  const t = useT();
  const row = assignmentFor(usage.rows, profile);
  const shown = row?.active === true ? row.target?.ref : undefined;
  if (shown === undefined) {
    return null;
  }
  return (
    <span className="text-muted-fg">
      {viewOf(row) === view
        ? t('core.builder.assignCurrent')
        : t('core.builder.assignReplaces', { view: usage.views[shown] ?? shown })}
    </span>
  );
}

function Audiences({ usage, view }: { readonly usage: Usage; readonly view: string }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const audience = useBuilder((state) => state.audience);
  const busy = useBuilder((state) => state.assigning === 'assigning');
  const everyone = audience.includes(null);
  return (
    <fieldset className="m-0 grid min-w-0 gap-1 border-0 p-0" disabled={busy}>
      <legend className="mb-1 font-medium">{t('core.builder.assignFor')}</legend>
      <label className="flex items-center gap-2">
        <input
          type="radio"
          name="builder-assign-for"
          checked={everyone}
          onChange={() => store.setAudience([null])}
          data-testid="builder-assign-everyone"
        />
        {t('core.assignments.everyone')}
        <Effect usage={usage} view={view} profile={null} />
      </label>
      {usage.profiles.length === 0 ? null : (
        <>
          <label className="flex items-center gap-2">
            <input
              type="radio"
              name="builder-assign-for"
              checked={!everyone}
              onChange={() => store.setAudience([])}
              data-testid="builder-assign-profiles"
            />
            {t('core.builder.assignProfiles')}
          </label>
          {everyone ? null : (
            <div className="ml-6 grid max-h-48 gap-1 overflow-y-auto">
              {usage.profiles.map((profile) => (
                <label key={profile} className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    checked={audience.includes(profile)}
                    onChange={(event) =>
                      store.setAudience(
                        event.target.checked ? [...audience, profile] : audience.filter((item) => item !== profile),
                      )
                    }
                  />
                  {profile}
                  <Effect usage={usage} view={view} profile={profile} />
                </label>
              ))}
            </div>
          )}
        </>
      )}
    </fieldset>
  );
}

/**
 * The offer (R9): Assign makes the view the collection's page or form for whom the author chose. A
 * refusal says the view is published but not assigned, lists each refused choice with the server's
 * detail, and Assign retries only those (R10).
 */
export function AssignOffer(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const assigning = useBuilder((state) => state.assigning);
  const usage = useBuilder((state) => state.usage);
  const failures = useBuilder((state) => state.assignFailures);
  const audience = useBuilder((state) => state.audience);
  const view = useBuilder((state) => state.row?.name ?? '');
  const kind = useBuilder((state) => state.recordKind);
  const collection = useBuilder((state) => state.schema?.displayName ?? state.recordCollection);
  if (kind === null || collection === null || usage === null || assigning === 'none') {
    return null;
  }
  const copy = ASSIGN_COPY[kind.slot];
  const values = { collection };
  const current = usage === 'failed' ? [] : shownTo(usage, view);
  const assign = async () => {
    const done = await store.assign();
    toast(t(done ? copy.done : copy.failed, values), done ? 'success' : 'danger');
  };
  return (
    <div
      className="grid basis-full gap-2 rounded-md border border-border p-3 text-sm"
      data-testid="builder-assign"
      aria-busy={assigning === 'assigning'}
    >
      <span className={assigning === 'failed' ? 'text-danger' : undefined}>
        {assigning !== 'failed'
          ? t(copy.offer, values)
          : current.length === 0
            ? t(copy.failed, values)
            : t('core.builder.assignPartly')}
      </span>
      {failures.length === 0 ? null : (
        <ul className="list-disc pl-5 text-danger" data-testid="builder-assign-failures">
          {failures.map((item) => (
            <li key={item.profile ?? ''}>
              {t('core.builder.assignRefused', {
                profile: item.profile ?? t('core.assignments.everyone'),
                detail: item.detail ?? t('core.assignments.refused'),
              })}
            </li>
          ))}
        </ul>
      )}
      {usage === 'failed' ? null : <Audiences usage={usage} view={view} />}
      <div className="flex gap-2">
        <Button
          size="sm"
          disabled={assigning === 'assigning' || audience.every((item) => current.includes(item))}
          onClick={() => void assign()}
        >
          {t('core.builder.assign')}
        </Button>
        <Button variant="secondary" size="sm" disabled={assigning === 'assigning'} onClick={() => store.toggleOffer()}>
          {t('ui.dialog.cancel')}
        </Button>
      </div>
    </div>
  );
}
