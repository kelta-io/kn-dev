// The Settings tab (kn-dev spec p6/17 R7–R9, R28, R33): who signs, who starts and reads, when the
// form is available and how long a signed one is kept.
import { useApi } from '@kn/sdk/react';
import { Input, Textarea, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { InlinesEditor, NumberInput, PlaceSource, ProblemsAt, useEditor } from '../documents/editors.tsx';
import { type PathOption, PathSelect } from '../documents/fields.tsx';
import { CheckField, Labeled } from '../documents/labels.tsx';
import { isObject, type JsonObject } from '../documents/model.ts';
import { TextMember } from './controls.tsx';
import { textOf } from './model.ts';

const MEMBERS = [
  'label',
  'description',
  'active',
  'signer',
  'permission',
  'readPermission',
  'availableFrom',
  'availableUntil',
  'keepDays',
  'fileName',
  'locale',
  'timeZone',
  'source',
];

/** The signer's path, and who can change where it leads (R9). */
export function SignerSelect({
  value,
  options,
  fields,
  onChange,
}: {
  readonly value: string;
  readonly options: readonly PathOption[];
  /** The fields on the path, as `signerFields` names them. */
  readonly fields: readonly string[];
  readonly onChange: (path: string) => void;
}): ReactNode {
  const t = useT();
  return (
    <>
      <PathSelect
        label={t('setup.forms.signer')}
        value={value}
        options={options}
        onChange={onChange}
        testId="form-editor-signer"
      />
      {fields.length === 0 ? null : (
        <p className="rounded border border-warning p-2 text-sm" data-testid="form-editor-signer-fields">
          {t('setup.forms.signerFields', { fields: fields.join(', ') })}
        </p>
      )}
    </>
  );
}

const ZONE = 'users.timezone.default';

/** The zone the signing date is printed in while the template sets none; its name when the admin may read it. */
function SigningZone(): ReactNode {
  const t = useT();
  const api = useApi();
  const zone = useQuery({
    queryKey: ['form-editor', 'time-zone'],
    queryFn: async ({ signal }) => {
      const answer = await api.get<{
        readonly data: readonly { readonly attributes: { readonly key: string; readonly value: unknown } }[];
      }>('/api/admin/settings', { signal, query: { 'filter[key][in]': ZONE } });
      const value = answer.data.data.find((setting) => setting.attributes.key === ZONE)?.attributes.value;
      return typeof value === 'string' && value !== '' ? value : null;
    },
    retry: false,
  });
  if (zone.isPending) return null;
  return (
    <p className="text-muted-fg text-xs" data-testid="form-editor-signing-zone">
      {typeof zone.data === 'string'
        ? t('setup.forms.signingZone', { zone: zone.data })
        : t('setup.forms.signingZoneUnknown')}
    </p>
  );
}

export function Settings({
  item,
  signers,
  signerFields,
}: {
  readonly item: JsonObject;
  readonly signers: readonly PathOption[];
  readonly signerFields: readonly string[];
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const collection = textOf(item.collection);
  return (
    <div className="flex max-w-xl flex-col gap-3" data-testid="form-editor-settings">
      <Labeled label={t('setup.documents.label')}>
        <Input value={textOf(item.label)} maxLength={100} onChange={(event) => update(['label'], event.target.value)} />
      </Labeled>
      <Labeled label={t('setup.documents.description')}>
        <Textarea
          value={textOf(item.description)}
          maxLength={500}
          onChange={(event) => update(['description'], event.target.value === '' ? null : event.target.value)}
        />
      </Labeled>
      <CheckField
        label={t('setup.forms.active')}
        checked={item.active === true}
        onCheckedChange={(checked) => update(['active'], checked === true)}
      />
      <p className="text-muted-fg text-xs">{t('setup.forms.activeHint')}</p>
      <SignerSelect
        value={textOf(item.signer)}
        options={signers}
        fields={signerFields}
        onChange={(next) => update(['signer'], next)}
      />
      <TextMember
        label={t('setup.forms.permission')}
        path={['permission']}
        value={item.permission}
        empty={null}
        maxLength={100}
        upper
      />
      <TextMember
        label={t('setup.forms.readPermission')}
        path={['readPermission']}
        value={item.readPermission}
        empty={null}
        maxLength={100}
        upper
      />
      <div className="flex flex-wrap gap-2">
        <TextMember
          label={t('setup.forms.availableFrom')}
          path={['availableFrom']}
          value={item.availableFrom}
          empty={null}
          type="date"
        />
        <TextMember
          label={t('setup.forms.availableUntil')}
          path={['availableUntil']}
          value={item.availableUntil}
          empty={null}
          type="date"
        />
      </div>
      <NumberInput
        label={t('setup.forms.keepDays')}
        value={item.keepDays}
        min={0}
        max={36500}
        step={1}
        onChange={(next) => update(['keepDays'], next ?? 0)}
      />
      <InlinesEditor
        label={t('setup.documents.fileName')}
        path={['fileName']}
        value={item.fileName}
        collection={collection}
      />
      <PlaceSource member="locale" item={item} update={update} collection={collection} />
      <PlaceSource member="timeZone" item={item} update={update} collection={collection} />
      {!isObject(item.timeZone) || item.timeZone.source === 'tenant' ? <SigningZone /> : null}
      {MEMBERS.map((member) => (
        <ProblemsAt key={member} path={[member]} />
      ))}
    </div>
  );
}
