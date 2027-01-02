// A mail template's settings (kn-dev spec p8/45 R37): its name, category, whether it is
// transactional, and its parts for the other channels (kn-dev spec p10/13 R9). Which channels and
// categories there are is the workspace's data.
import { fetchAllPages, type JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { NOTIFICATION_CATEGORIES, NOTIFICATION_CHANNELS } from '../../api.ts';
import { ProblemsAt } from '../documents/editors.tsx';
import { CheckField, Labeled } from '../documents/labels.tsx';
import { isObject, type Json, type JsonObject, type Path } from '../documents/model.ts';

const EMAIL = 'email';
const textOf = (value: unknown): string => (typeof value === 'string' ? value : '');

/** `channels` with one part changed; a part with no text goes, and a channel with no part. */
export function withPart(channels: Json | undefined, channel: string, part: string, text: string): JsonObject | null {
  const { [channel]: own, ...others } = isObject(channels) ? channels : {};
  const { [part]: _old, ...parts } = isObject(own) ? own : {};
  const now = text === '' ? parts : { ...parts, [part]: text };
  const next = Object.keys(now).length === 0 ? others : { ...others, [channel]: now };
  return Object.keys(next).length === 0 ? null : (next as JsonObject);
}

function useRows(type: string) {
  const api = useApi();
  return useQuery({
    queryKey: ['mail-editor', type],
    queryFn: ({ signal }) => fetchAllPages<JsonApiResource>(api, `/api/${type}`, { sort: 'key' }, { signal }),
  });
}

export function Settings({
  item,
  update,
}: {
  readonly item: JsonObject;
  readonly update: (path: Path, value: Json | undefined) => void;
}): ReactNode {
  const t = useT();
  const categories = useRows(NOTIFICATION_CATEGORIES);
  const channels = useRows(NOTIFICATION_CHANNELS);
  const category = textOf(item.category);
  const offered = (categories.data ?? []).map(({ attributes = {} }) => ({
    key: textOf(attributes.key),
    label: textOf(attributes.displayName) || textOf(attributes.key),
  }));
  return (
    <div className="flex max-w-xl flex-col gap-3" data-testid="mail-editor-settings">
      <Labeled label={t('setup.documents.name')}>
        <Input
          value={textOf(item.name)}
          maxLength={200}
          onChange={(event) => update(['name'], event.target.value)}
          testId="mail-editor-name"
        />
      </Labeled>
      <Labeled label={t('setup.documents.description')}>
        <Textarea
          value={textOf(item.description)}
          maxLength={2000}
          onChange={(event) => update(['description'], event.target.value === '' ? null : event.target.value)}
        />
      </Labeled>
      <CheckField
        label={t('setup.mail.transactional')}
        checked={item.transactional !== false}
        onCheckedChange={(checked) => update(['transactional'], checked === true)}
        testId="mail-editor-transactional"
      />
      <Labeled label={t('setup.mail.category')}>
        <NativeSelect
          value={category}
          onChange={(event) => update(['category'], event.target.value === '' ? null : event.target.value)}
          testId="mail-editor-category"
        >
          <option value="">{t('setup.documents.formatDefault')}</option>
          {category !== '' && !offered.some(({ key }) => key === category) ? (
            <option value={category}>{category}</option>
          ) : null}
          {offered.map(({ key, label }) => (
            <option key={key} value={key}>
              {label}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      {(channels.data ?? []).map(({ id, attributes = {} }) => {
        const key = textOf(attributes.key);
        const parts = Array.isArray(attributes.parts) ? (attributes.parts as readonly unknown[]) : [];
        const own = isObject(item.channels) ? item.channels[key] : undefined;
        if (key === EMAIL) return null;
        return (
          <fieldset key={id} className="flex flex-col gap-2 rounded border border-border p-2">
            <legend className="px-1 text-sm">{textOf(attributes.displayName) || key}</legend>
            {parts.map((part) => {
              const name = textOf(part);
              return (
                <Labeled key={name} label={name}>
                  <Textarea
                    rows={2}
                    value={isObject(own) ? textOf(own[name]) : ''}
                    onChange={(event) => update(['channels'], withPart(item.channels, key, name, event.target.value))}
                    testId={`mail-editor-channel-${key}-${name}`}
                  />
                </Labeled>
              );
            })}
            <ProblemsAt path={['channels', key]} />
          </fieldset>
        );
      })}
      {['name', 'description', 'transactional', 'category'].map((member) => (
        <ProblemsAt key={member} path={[member]} />
      ))}
      <ProblemsAt path={['channels']} exact />
    </div>
  );
}
