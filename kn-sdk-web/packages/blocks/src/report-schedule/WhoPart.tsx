/** Who gets it, and whose figures (kn-dev spec p11/06 R3, R19, R22, R25, R26). People by name, never by id. */
import { Badge, Button, Checkbox, Combobox, Field, Icon, Input, NativeSelect, toast, useLocale } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { Choices, Part, useScheduleT } from './context.tsx';
import { type Form, keyOf } from './form.ts';
import type { Grantee, Preview, SchedulePort } from './port.ts';
import type { Named, Options } from './types.ts';

/** Who was found, as the form keeps them. */
function namedOf({ kind, id, name }: Grantee): Named {
  return kind === 'orgNode' ? { kind: 'node', id, name, includeBelow: false } : { kind, id, name };
}

const ADDRESS = /^[^\s@]+@([^\s@]+)$/;

export function isAllowed(address: string, domains: readonly string[]): boolean {
  const domain = ADDRESS.exec(address.trim())?.[1]?.toLowerCase();
  return domain !== undefined && domains.some((one) => one.toLowerCase() === domain);
}

export function WhoPart({
  form,
  change,
  me,
  report,
  keeps,
  options,
  preview,
  port,
  missing,
  onShared,
}: {
  readonly form: Form;
  readonly change: (part: Partial<Form>) => void;
  /** The person who sends it. */
  readonly me: string | null;
  readonly report: string;
  readonly keeps: boolean;
  readonly options: Options['delivery'];
  readonly preview: Preview | undefined;
  readonly port: SchedulePort;
  readonly missing: boolean;
  /** They can open it now: ask the server again. */
  readonly onShared: () => void;
}): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const { recipients } = form;
  const copy = form.data === 'copy';
  const found = useRef(new Map<string, Named>());
  const list = useRef<HTMLUListElement>(null);
  const [address, setAddress] = useState('');
  const [wrong, setWrong] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [notShared, setNotShared] = useState(false);
  const has = (one: Named): boolean => recipients.some((each) => keyOf(each) === keyOf(one));
  const add = (one: Named): void => {
    if (!has(one)) change({ recipients: [...recipients, one] });
  };
  const nameOf = (one: Named): string => {
    if (one.kind === 'user' && one.id === me) return t('blocks.reportSchedule.who.you');
    if (one.kind === 'address') return one.address;
    if (one.kind === 'chat') return one.target;
    return one.name ?? t('blocks.reportSchedule.who.former');
  };
  const names = (all: readonly { readonly name: string }[]): string =>
    new Intl.ListFormat(locale, { type: 'conjunction' }).format(all.map(({ name }) => name));
  const shut = (preview?.cannotOpen ?? []).filter(({ id }) =>
    recipients.some((one) => one.kind === 'user' && one.id === id),
  );
  const addAddress = (): void => {
    const text = address.trim();
    if (!isAllowed(text, options.domains)) {
      setWrong(true);
      return;
    }
    add({ kind: 'address', address: text, name: null });
    setAddress('');
  };
  const share = async (): Promise<void> => {
    setSharing(true);
    setNotShared(false);
    try {
      for (const { id } of shut) await port.share(report, id);
      toast(t('blocks.reportSchedule.who.shared'), 'success');
      onShared();
    } catch {
      setNotShared(true);
    } finally {
      setSharing(false);
    }
  };
  const domains = options.domains.join(', ');
  return (
    <Part id="who" title={t('blocks.reportSchedule.who')}>
      <ul
        ref={list}
        tabIndex={-1}
        data-testid="kn-report-schedule-recipients"
        aria-label={t('blocks.reportSchedule.who')}
        className="m-0 flex list-none flex-col divide-y divide-border p-0 outline-none"
      >
        {recipients.map((one) => (
          <li
            key={keyOf(one)}
            data-testid="kn-report-schedule-recipient"
            className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2 text-sm"
          >
            <span className="min-w-0 flex-1 basis-40">
              <span className="block break-words font-medium">{nameOf(one)}</span>
              <span className="text-muted-fg text-xs">{t(`blocks.reportSchedule.who.kind.${one.kind}`)}</span>
              {one.kind === 'user' && one.stopped === true ? (
                <span className="block text-muted-fg text-xs">{t('blocks.reportSchedule.who.stoppedHelp')}</span>
              ) : null}
            </span>
            {(one.kind === 'user' || one.kind === 'address') && one.stopped === true ? (
              <Badge tone="warning" label={t('blocks.reportSchedule.who.stopped')} />
            ) : null}
            {one.kind === 'node' ? (
              // biome-ignore lint/a11y/noLabelWithoutControl: the Checkbox inside is its control.
              <label className="flex items-center gap-2 text-xs">
                <Checkbox
                  testId="kn-report-schedule-below"
                  aria-label={t('blocks.reportSchedule.who.belowOf', { name: nameOf(one) })}
                  checked={one.includeBelow === true}
                  onCheckedChange={(on) =>
                    change({
                      recipients: recipients.map((each) =>
                        each === one ? { ...one, includeBelow: on === true } : each,
                      ),
                    })
                  }
                />
                {t('blocks.reportSchedule.who.below')}
              </label>
            ) : null}
            <Button
              size="icon"
              variant="ghost"
              testId="kn-report-schedule-remove"
              aria-label={t('blocks.reportSchedule.who.remove', { name: nameOf(one) })}
              onClick={() => {
                change({ recipients: recipients.filter((each) => each !== one) });
                // The button goes with its row.
                list.current?.focus();
              }}
            >
              <Icon name="x" />
            </Button>
          </li>
        ))}
      </ul>
      {missing ? (
        <p data-testid="kn-report-schedule-nobody" className="m-0 text-danger text-xs">
          {t('blocks.reportSchedule.who.nobody')}
        </p>
      ) : null}
      {options.others ? (
        <Field
          id="kn-report-schedule-add"
          label={t('blocks.reportSchedule.who.add')}
          description={t('blocks.reportSchedule.who.addHelp')}
        >
          {(aria) => (
            <Combobox
              {...aria}
              testId="kn-report-schedule-add"
              value={null}
              search={async (text, signal) => {
                if (text.trim().length < 2) return [];
                const people = await port.people(text.trim(), signal);
                const shown = people.map((one) => ({ named: namedOf(one), email: one.email }));
                for (const { named } of shown) found.current.set(keyOf(named), named);
                return shown
                  .filter(({ named }) => !has(named))
                  .map(({ named, email }) => ({
                    value: keyOf(named),
                    label: `${named.name} · ${email ?? t(`blocks.reportSchedule.who.kind.${named.kind}`)}`,
                  }));
              }}
              onChange={(value) => {
                const one = value === null ? undefined : found.current.get(value);
                if (one !== undefined) add(one);
              }}
            />
          )}
        </Field>
      ) : (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportSchedule.who.onlyYou')}</p>
      )}
      {shut.length > 0 ? (
        <div
          data-testid="kn-report-schedule-cannot-open"
          className="flex flex-col gap-2 rounded-md border border-warning p-3 text-sm"
        >
          <p role="status" className="m-0">
            {t('blocks.reportSchedule.who.cannotOpen', { count: shut.length, names: names(shut) })}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" testId="kn-report-schedule-share" disabled={sharing} onClick={() => void share()}>
              {t('blocks.reportSchedule.who.share', { count: shut.length })}
            </Button>
            <Button
              size="sm"
              variant="secondary"
              testId="kn-report-schedule-leave-out"
              onClick={() => {
                const out = new Set(shut.map(({ id }) => id));
                change({ recipients: recipients.filter((one) => one.kind !== 'user' || !out.has(one.id)) });
                list.current?.focus();
              }}
            >
              {t('blocks.reportSchedule.who.leaveOut')}
            </Button>
          </div>
          {notShared ? (
            <p role="alert" className="m-0 text-danger">
              {t('blocks.reportSchedule.who.shareFailed')}
            </p>
          ) : null}
        </div>
      ) : null}
      {!copy && !keeps && recipients.some((one) => one.kind !== 'user' || one.id !== me) ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportSchedule.who.opens')}</p>
      ) : null}
      <Choices
        name="kn-report-schedule-data"
        label={t('blocks.reportSchedule.data')}
        value={form.data}
        options={[
          {
            value: 'own',
            label: t('blocks.reportSchedule.data.own'),
            help: t('blocks.reportSchedule.data.ownHelp'),
          },
          {
            value: 'copy',
            label: t('blocks.reportSchedule.data.copy'),
            help: t(options.copies ? 'blocks.reportSchedule.data.copyHelp' : 'blocks.reportSchedule.data.copyOff'),
            disabled: !options.copies && !copy,
          },
        ]}
        onChange={(data) =>
          change({
            data,
            // An outside address gets a copy or nothing (R25).
            ...(data === 'own' ? { recipients: recipients.filter(({ kind }) => kind !== 'address') } : {}),
          })
        }
      />
      {copy && options.domains.length > 0 ? (
        <form
          className="flex flex-wrap items-start gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            event.stopPropagation();
            addAddress();
          }}
        >
          <Field
            id="kn-report-schedule-address"
            className="min-w-0 flex-1 basis-56"
            label={t('blocks.reportSchedule.who.address')}
            description={t('blocks.reportSchedule.who.addressHelp', { domains })}
            error={wrong ? t('blocks.reportSchedule.who.addressWrong', { domains }) : null}
          >
            {(aria) => (
              <Input
                {...aria}
                type="text"
                inputMode="email"
                autoComplete="off"
                testId="kn-report-schedule-address"
                value={address}
                onChange={({ target }) => {
                  setAddress(target.value);
                  setWrong(false);
                }}
              />
            )}
          </Field>
          <Button type="submit" variant="secondary" className="mt-5" testId="kn-report-schedule-address-add">
            {t('blocks.reportSchedule.who.addressAdd')}
          </Button>
        </form>
      ) : null}
      {options.chat.length > 0 ? (
        <Field
          id="kn-report-schedule-chat"
          label={t('blocks.reportSchedule.who.chat')}
          description={t('blocks.reportSchedule.who.chatHelp')}
        >
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-schedule-chat"
              value=""
              onChange={({ target }) => add({ kind: 'chat', target: target.value, name: target.value })}
            >
              <option value="">{t('blocks.reportSchedule.who.chatNone')}</option>
              {options.chat
                .filter((target) => !has({ kind: 'chat', target, name: target }))
                .map((target) => (
                  <option key={target} value={target}>
                    {target}
                  </option>
                ))}
            </NativeSelect>
          )}
        </Field>
      ) : null}
      {preview === undefined ? null : (
        <p data-testid="kn-report-schedule-count" className="m-0 text-muted-fg text-sm">
          {t('blocks.reportSchedule.who.count', { count: preview.people })}
        </p>
      )}
    </Part>
  );
}
