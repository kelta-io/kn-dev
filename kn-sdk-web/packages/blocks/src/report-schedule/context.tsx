/** What the schedule screens share: their words, the server and a few small parts (kn-dev spec p11/06). */
import { useApi } from '@kn/sdk/react';
import {
  Badge,
  Button,
  createTranslate,
  EmptyState,
  ErrorMessage,
  type Translate,
  useLocale,
  useMessages,
  useT,
} from '@kn/ui';
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import { codesOf, type SchedulePort, schedulePort } from './port.ts';
import { reportScheduleMessages } from './ReportSchedule.messages.ts';
import type { Attributes } from './types.ts';

export const REPORT = 'core.app.report';
export const LIBRARY = 'core.app.reports';
export const FORM = 'core.app.report-schedule';
export const RUNS = 'core.app.report-schedule-runs';
export const EDIT = 'core.app.report-schedule-edit';
export const ADMIN = 'core.app.report-schedules';

/** The screens' own words load with them; a workspace's wording of a key comes first. */
export function useScheduleT(): Translate {
  const translate = useT();
  const messages = useMessages();
  const locale = useLocale();
  return useMemo(() => {
    const own = createTranslate(reportScheduleMessages, locale);
    return (key, vars) => (Object.hasOwn(messages, key) ? translate(key, vars) : own(key, vars));
  }, [translate, messages, locale]);
}

export function useZone(): string {
  const { editing } = useBlocks();
  return editing?.timeZone ?? Intl.DateTimeFormat().resolvedOptions().timeZone;
}

/** `given` stands in for the server in a test or a story. */
export function usePort(given: SchedulePort | undefined): SchedulePort {
  const api = useApi();
  const zone = useZone();
  return useMemo(() => given ?? schedulePort(api, zone), [given, api, zone]);
}

/** A moment as this person reads it. */
export function useMoment(zone?: string): (at: string) => string {
  const locale = useLocale();
  const own = useZone();
  const timeZone = zone ?? own;
  return useMemo(() => {
    const format = new Intl.DateTimeFormat(locale, {
      weekday: 'short',
      day: 'numeric',
      month: 'short',
      year: 'numeric',
      hour: 'numeric',
      minute: '2-digit',
      timeZone,
      timeZoneName: 'short',
    });
    return (at) => format.format(new Date(at));
  }, [locale, timeZone]);
}

/** `value` once it has stood still for a moment. */
export function useSettled<T>(value: T, ms = 300): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}

/**
 * Where the focus goes when a question is answered with no: back to the button that asked. Radix
 * only knows a trigger of its own, so an opened dialog would leave it nowhere.
 */
export function useAsked(open: boolean): RefObject<HTMLElement | null> {
  const from = useRef<HTMLElement | null>(null);
  const was = useRef(false);
  useEffect(() => {
    if (was.current && !open) {
      // After the dialog gave the focus up.
      const timer = setTimeout(() => {
        if (document.activeElement === null || document.activeElement === document.body) from.current?.focus();
      });
      was.current = open;
      return () => clearTimeout(timer);
    }
    was.current = open;
    return undefined;
  }, [open]);
  return from;
}

const ERRORS: readonly (readonly [code: string, key: string])[] = [
  ['REPORT_RECIPIENT_CANNOT_OPEN', 'blocks.reportSchedule.error.cannotOpen'],
  ['REPORT_COPY_UNCONFIRMED', 'blocks.reportSchedule.changed'],
  ['REPORT_SCHEDULE_STOPPED', 'blocks.reportSchedule.error.stopped'],
  ['REPORT_TEST_LIMIT', 'blocks.reportSchedule.error.tests'],
  ['REPORT_SCHEDULE_TOO_SOON', 'blocks.reportSchedule.error.tooSoon'],
  ['QUOTA_EXCEEDED', 'blocks.reportSchedule.error.quota'],
  ['reportCopyDomain', 'blocks.reportSchedule.error.domain'],
  ['reportScheduleTooOften', 'blocks.reportSchedule.error.tooOften'],
  ['reportScheduleCondition', 'blocks.reportSchedule.error.condition'],
  ['reportScheduleRecipient', 'blocks.reportSchedule.error.recipient'],
  ['timeZoneUnknown', 'blocks.reportSchedule.error.zone'],
  ['reference', 'blocks.reportSchedule.error.calendar'],
  ['REPORT_PARAMETER_REQUIRED', 'blocks.reportSchedule.error.value'],
  ['FORBIDDEN', 'blocks.reportSchedule.error.forbidden'],
];

/** What went wrong, in the words of these screens. */
export function saidOf(error: unknown, t: Translate, minutes = 15): string {
  const codes = codesOf(error);
  const key = ERRORS.find(([code]) => codes.includes(code))?.[1] ?? 'blocks.reportSchedule.error.any';
  return t(key, { minutes });
}

/** On, paused, or stopped by an administrator. */
export function State({ of }: { readonly of: Pick<Attributes, 'active' | 'pausedReason'> }): ReactNode {
  const t = useScheduleT();
  const stopped = of.pausedReason === 'stoppedByAdmin';
  const state = of.active ? 'on' : stopped ? 'stopped' : 'paused';
  return (
    <Badge
      testId="kn-report-schedule-state"
      tone={of.active ? 'success' : stopped ? 'danger' : 'warning'}
      label={t(`blocks.reportSchedule.state.${state}`)}
    />
  );
}

/** A page whose schedule or report is not there. */
export function Gone({ report = false }: { readonly report?: boolean }): ReactNode {
  const t = useScheduleT();
  return (
    <EmptyState
      testId="kn-report-schedule-gone"
      title={t(report ? 'blocks.reportSchedule.goneReport' : 'blocks.reportSchedule.gone')}
      action={
        <Button asChild variant="secondary">
          <RouteLink route={LIBRARY}>{t('blocks.reportSchedule.toReports')}</RouteLink>
        </Button>
      }
    />
  );
}

export function Failed({ onRetry }: { readonly onRetry: () => void }): ReactNode {
  const t = useScheduleT();
  return (
    <ErrorMessage
      title={t('blocks.reportSchedule.failed')}
      retryLabel={t('blocks.reportSchedule.retry')}
      onRetry={onRetry}
    />
  );
}

/** One of the form's four parts. */
export function Part({
  id,
  title,
  children,
}: {
  readonly id: string;
  readonly title: string;
  readonly children: ReactNode;
}): ReactNode {
  return (
    <section
      data-testid={`kn-report-schedule-${id}`}
      aria-labelledby={`kn-report-schedule-${id}-title`}
      className="flex flex-col gap-4 rounded-lg border border-border bg-surface p-4"
    >
      <h2 id={`kn-report-schedule-${id}-title`} className="m-0 font-semibold text-base">
        {title}
      </h2>
      {children}
    </section>
  );
}

/** A choice of a few, one of them on. */
export function Choices<T extends string>({
  name,
  label,
  quiet = false,
  value,
  options,
  onChange,
}: {
  readonly name: string;
  readonly label: string;
  /** The heading above already says it. */
  readonly quiet?: boolean;
  readonly value: T;
  readonly options: readonly {
    readonly value: T;
    readonly label: string;
    readonly help?: string;
    readonly disabled?: boolean;
  }[];
  readonly onChange: (value: T) => void;
}): ReactNode {
  return (
    <fieldset className="m-0 flex min-w-0 flex-col gap-2 border-0 p-0">
      <legend className={quiet ? 'sr-only' : 'mb-1 p-0 font-medium text-sm'}>{label}</legend>
      {options.map((option) => (
        <label
          key={option.value}
          className="flex items-start gap-2 text-sm has-[:disabled]:cursor-not-allowed has-[:disabled]:text-muted-fg"
        >
          <input
            type="radio"
            name={name}
            data-testid={`${name}-${option.value}`}
            className="mt-0.5 size-4 shrink-0 accent-primary"
            checked={option.value === value}
            disabled={option.disabled === true}
            aria-describedby={option.help === undefined ? undefined : `${name}-${option.value}-help`}
            onChange={() => onChange(option.value)}
          />
          <span className="flex min-w-0 flex-col">
            {option.label}
            {option.help === undefined ? null : (
              <span id={`${name}-${option.value}-help`} className="text-muted-fg text-xs">
                {option.help}
              </span>
            )}
          </span>
        </label>
      ))}
    </fieldset>
  );
}
