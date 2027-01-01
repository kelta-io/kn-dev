// What the Reporting page shows and the rules its forms check (kn-dev spec p11/07 R24, R25). The page
// stores nothing of its own: a box is a `profile-system-permissions` row, every other control is this
// tenant's value of a setting.
import type { ApiClient } from '@kn/sdk';
import { readSettings, type Setting, type StoredValue } from '../config/settings.ts';

/** The five permissions of "Who can do what", in column order. */
export const REPORT_PERMISSIONS = [
  { name: 'CREATE_REPORTS', labelKey: 'core.reporting.access.create' },
  { name: 'SHARE_REPORTS', labelKey: 'core.reporting.access.share' },
  { name: 'PUBLISH_REPORTS', labelKey: 'core.reporting.access.publish' },
  { name: 'EXPORT_REPORTS', labelKey: 'core.reporting.access.export' },
  { name: 'SEND_REPORT_COPIES', labelKey: 'core.reporting.access.copies' },
] as const;

export const LEAVE_OUT_PERSONAL = 'reports.ai.leave-out-personal';
export const AI_SWITCHES = [
  { key: 'reports.ai.drafts', labelKey: 'core.reporting.ai.drafts', sentKey: 'core.reporting.ai.draftsSent' },
  { key: 'reports.ai.summaries', labelKey: 'core.reporting.ai.summaries', sentKey: 'core.reporting.ai.summariesSent' },
  { key: LEAVE_OUT_PERSONAL, labelKey: 'core.reporting.ai.personal', sentKey: 'core.reporting.ai.personalSent' },
] as const;

/** Each is `at-most-inherited`: a tenant may only lower what its tier or the platform gives it. */
export const LIMITS = [
  { key: 'reports.max-background-seconds', labelKey: 'core.reporting.limits.background' },
  { key: 'reports.files.max-records', labelKey: 'core.reporting.limits.rows' },
  { key: 'reports.files.max-pages', labelKey: 'core.reporting.limits.pages' },
  { key: 'reports.runs.retention-days', labelKey: 'core.reporting.limits.retention' },
] as const;

export const ALLOWED_DOMAINS = 'reports.copies.allowed-domains';

const KEYS = [...AI_SWITCHES.map((ai) => ai.key), ...LIMITS.map((limit) => limit.key), ALLOWED_DOMAINS];

interface ChainEntry {
  readonly scope: string;
  readonly set?: boolean;
  readonly value?: unknown;
}

/** What a tenant gets without a value of its own: its tier's, else the platform's, else the default. */
export function inheritedOf(chain: readonly ChainEntry[]): unknown {
  return chain.find(
    ({ scope, set }) => scope === 'default' || (set === true && (scope === 'tier' || scope === 'platform')),
  )?.value;
}

export interface ReportSettings {
  readonly settings: ReadonlyMap<string, Setting>;
  /** This tenant's own values, by key. */
  readonly overrides: ReadonlyMap<string, StoredValue>;
  /** What each limit would be without this tenant's own value: the most it may be set to. */
  readonly inherited: ReadonlyMap<string, number>;
}

export async function readReportSettings(api: ApiClient, signal: AbortSignal): Promise<ReportSettings> {
  const read = await readSettings(api, signal, KEYS);
  const settings = new Map(read.settings.map((setting) => [setting.attributes.key, setting]));
  const inherited = new Map<string, number>();
  await Promise.all(
    LIMITS.map(async ({ key }) => {
      let value = settings.get(key)?.attributes.value;
      if (read.overrides.has(key)) {
        // The list has no chain, and the value in effect is the tenant's own.
        const one = await api.get<{
          readonly data: { readonly attributes: { readonly chain?: readonly ChainEntry[] } };
        }>(`/api/admin/settings/${encodeURIComponent(key)}`, { signal });
        value = inheritedOf(one.data.data.attributes.chain ?? []);
      }
      if (typeof value === 'number') {
        inherited.set(key, value);
      }
    }),
  );
  return { settings, overrides: read.overrides, inherited };
}

const numberOr = (value: unknown, fallback: number): number => (typeof value === 'number' ? value : fallback);

/** The range a limit may be set in: its schema's, and never above the inherited value. */
export function rangeOf(
  setting: Setting,
  inherited: number | undefined,
): { readonly min: number; readonly max: number } {
  const schema = setting.attributes.definition?.schema;
  const most = numberOr(schema?.maximum, Number.MAX_SAFE_INTEGER);
  return { min: numberOr(schema?.minimum, 0), max: Math.min(most, inherited ?? most) };
}

/** The typed limit, or null when it is not a whole number in `range`. */
export function limitOf(text: string, range: { readonly min: number; readonly max: number }): number | null {
  const value = /^\d+$/.test(text.trim()) ? Number(text.trim()) : Number.NaN;
  return value >= range.min && value <= range.max ? value : null;
}

export const domainList = (value: unknown): readonly string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];

/** The typed domains, one on a line, in small letters and without repeats. */
export function domainsOf(text: string): readonly string[] {
  const lines = text.split(/[\s,;]+/).map((line) => line.toLowerCase());
  return [...new Set(lines)].filter((line) => line !== '');
}

/** The entries the setting's schema refuses as a domain. */
export function notDomains(domains: readonly string[], setting: Setting): readonly string[] {
  const items = setting.attributes.definition?.schema?.items as
    | { readonly pattern?: string; readonly maxLength?: number }
    | undefined;
  const pattern = new RegExp(items?.pattern ?? '', 'u');
  const longest = items?.maxLength ?? Number.MAX_SAFE_INTEGER;
  return domains.filter((domain) => domain.length > longest || !pattern.test(domain));
}

export const mostDomains = (setting: Setting): number =>
  numberOr(setting.attributes.definition?.schema?.maxItems, Number.MAX_SAFE_INTEGER);
