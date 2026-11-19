// `core.auth-methods.mfa-rule` (kn-dev spec p5/05 C14): a sign-in method's `mfa` rule
// (`auth-method-mfa.v1`) as a choice instead of JSON text. "Never", "Always" or "Only for these
// profiles", with the tenant's profiles by name (`GET /api/profiles`); on an `oidc` method only,
// the identity provider's second-factor `amr` values to accept. It edits the form's control value
// (a `JSON` field's is its text) and keeps every other member of the rule as it was; the record
// form's save sends it, and the server's refusals show at their pointers as any field error.
import { type FieldEditorProps, useRecordForm } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllByKey } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Checkbox, ErrorMessage, Label, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { MFA_REQUIRED, PROFILES } from '../api.ts';

/** `required`'s values, in the order the choice shows them. */
export const REQUIRED = MFA_REQUIRED;
/** The rule that names profiles, and its member that lists them. */
const BY_PROFILE = MFA_REQUIRED[2];
type Requirement = (typeof REQUIRED)[number];

/**
 * `acceptAmr`'s values: RFC 8176 values that name a second factor or more, exactly kn-protocol's
 * `auth-method-mfa.v1` enum (`mfaRule.test.tsx` reads the schema to keep them equal).
 */
export const ACCEPT_AMR = [
  'face',
  'fpt',
  'hwk',
  'iris',
  'mca',
  'mfa',
  'otp',
  'retina',
  'sc',
  'sms',
  'swk',
  'tel',
  'vbm',
] as const;

/** The kind whose methods may accept an identity provider's second factor (kn-core's `ACCEPT_AMR_KINDS`). */
const ACCEPTS_AMR = 'oidc';
/** The rule's field on `auth-methods`, the default of the block's `field` prop. */
const MFA_FIELD = 'mfa';

type Rule = Readonly<Record<string, unknown>>;

const object = (value: unknown): value is Rule => typeof value === 'object' && value !== null && !Array.isArray(value);
const strings = (value: unknown): readonly string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];

/** The rule of a control value (its JSON text); `null` when the text is not an object. */
export function ruleOf(value: unknown): Rule | null {
  if (typeof value !== 'string' || value.trim() === '') return null;
  try {
    const parsed: unknown = JSON.parse(value);
    return object(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

/** The rule as the form's control value, sets sorted as the server stores them. */
export function textOf(rule: Rule): string {
  return JSON.stringify(rule, null, 2);
}

/** `rule` with `required` set: `profiles` kept only with `profiles`, so the schema's `if` holds. */
export function withRequired(rule: Rule, required: Requirement): Rule {
  const { profiles, ...rest } = rule;
  return required === BY_PROFILE ? { ...rest, required, profiles: strings(profiles) } : { ...rest, required };
}

/** `rule` with the set at `member` toggled for `item`; an empty `acceptAmr` is left out. */
export function toggled(rule: Rule, member: typeof BY_PROFILE | 'acceptAmr', item: string, on: boolean): Rule {
  const current = strings(rule[member]);
  const next = (on ? [...new Set([...current, item])] : current.filter((value) => value !== item)).sort();
  if (member === 'acceptAmr' && next.length === 0) {
    const { acceptAmr: _, ...rest } = rule;
    return rest;
  }
  return { ...rule, [member]: next };
}

/** The field editor: a `FieldEditor` the config editor and the view block put in place of the JSON control. */
export function MfaRuleEditor({
  id,
  value,
  onChange,
  onBlur,
  error,
  disabled,
  recordValues,
}: FieldEditorProps): ReactNode {
  const t = useT();
  const api = useApi();
  const rule = ruleOf(value) ?? { required: 'never' };
  const required: Requirement = REQUIRED.find((candidate) => candidate === rule.required) ?? 'never';
  const profiles = useQuery({
    queryKey: ['mfa-rule-profiles'],
    enabled: required === BY_PROFILE,
    queryFn: async ({ signal }) =>
      (await fetchAllByKey(api, `/api/${PROFILES}`, 'name', [], { signal })).flatMap((row) => {
        const name = (row.attributes as Readonly<Record<string, unknown>>).name;
        return typeof name === 'string' ? [name] : [];
      }),
  });
  const set = (next: Rule) => {
    onChange(textOf(next));
    onBlur();
  };
  const chosen = new Set(strings(rule.profiles));
  const accepted = new Set(strings(rule.acceptAmr));
  // A profile the rule names that the list lacks stays shown, so it can be removed (the server
  // refuses it as AUTH_METHOD_PROFILE_UNKNOWN).
  const profileNames = [...new Set([...(profiles.data ?? []), ...chosen])].sort();
  const errorId = error === undefined ? undefined : `${id}-error`;
  return (
    <fieldset
      id={id}
      data-testid="mfa-rule"
      className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0"
      aria-describedby={errorId}
      aria-invalid={error === undefined ? undefined : true}
      disabled={disabled}
    >
      <legend className="mb-1 font-medium text-sm">{t('core.mfaRule.label')}</legend>
      <div role="radiogroup" aria-label={t('core.mfaRule.label')} className="flex flex-col gap-1">
        {REQUIRED.map((option) => (
          <label key={option} className="flex items-center gap-2 text-sm">
            <input
              type="radio"
              name={`${id}-required`}
              value={option}
              checked={required === option}
              onChange={() => set(withRequired(rule, option))}
              data-testid={`mfa-rule-${option}`}
            />
            {t(`core.mfaRule.${option}`)}
          </label>
        ))}
      </div>
      {required === BY_PROFILE ? (
        <fieldset className="m-0 flex flex-col gap-1 border-0 p-0" data-testid="mfa-rule-profile-list">
          <legend className="mb-1 text-muted-fg text-xs">{t('core.mfaRule.profilesLabel')}</legend>
          {profiles.isPending ? (
            <p aria-busy="true" className="text-sm">
              {t('core.mfaRule.profilesLoading')}
            </p>
          ) : null}
          {profiles.isError ? (
            <ErrorMessage
              title={t('core.mfaRule.profilesFailed')}
              onRetry={() => void profiles.refetch()}
              testId="mfa-rule-profiles-error"
            />
          ) : null}
          {profileNames.map((name, index) => (
            <div key={name} className="flex items-center gap-2">
              <Checkbox
                id={`${id}-profile-${index}`}
                checked={chosen.has(name)}
                onCheckedChange={(on) => set(toggled(rule, BY_PROFILE, name, on === true))}
                testId={`mfa-rule-profile-${index}`}
              />
              <Label htmlFor={`${id}-profile-${index}`}>{name}</Label>
            </div>
          ))}
        </fieldset>
      ) : null}
      {recordValues.kind === ACCEPTS_AMR ? (
        <fieldset className="m-0 flex flex-col gap-1 border-0 p-0" data-testid="mfa-rule-accept-amr">
          <legend className="mb-1 text-muted-fg text-xs">{t('core.mfaRule.acceptAmr')}</legend>
          {ACCEPT_AMR.map((amr) => (
            <div key={amr} className="flex items-center gap-2">
              <Checkbox
                id={`${id}-amr-${amr}`}
                checked={accepted.has(amr)}
                onCheckedChange={(on) => set(toggled(rule, 'acceptAmr', amr, on === true))}
                testId={`mfa-rule-amr-${amr}`}
              />
              <Label htmlFor={`${id}-amr-${amr}`}>{t(`core.mfaRule.amr.${amr}`)}</Label>
            </div>
          ))}
        </fieldset>
      ) : null}
      {error === undefined ? null : (
        <p id={errorId} role="alert" className="text-danger text-xs">
          {error}
        </p>
      )}
    </fieldset>
  );
}

/**
 * The view block: inside a `kn.record-form`, the `field` prop's control (default `mfa`) with the
 * rule editor in place of its JSON control. Outside a form, or on a field the caller may not
 * change, it says so or shows nothing, as `kn.record-control` does.
 */
export function MfaRuleBlock({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const form = useRecordForm();
  const name = typeof props.field === 'string' && props.field !== '' ? props.field : MFA_FIELD;
  const field = form?.editable.find((candidate) => candidate.name === name);
  if (form === null || field === undefined) {
    return form?.schema.fields.some((candidate) => candidate.name === name) === true ? null : (
      <ErrorMessage testId="mfa-rule-unknown" title={t('blocks.record.unknownField')} />
    );
  }
  return <div data-testid="mfa-rule-block">{form.control(field, MfaRuleEditor)}</div>;
}
