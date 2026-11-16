// `kn.module-contents` (kn-dev spec p4/09 C12): one `section` of what a module version declares, read
// from its manifest and its package document (spec C14), of the version an install runs (`install`)
// or of one version (`version`, with `scope: platform` for a registry version). A view places one
// block per section, as `kn.component-spec` does, so a tenant arranges the overview as data.
// `access` is the install's own: its grants, and the egress hosts and credential reads of its last
// consent. A route's public URL is on the app origin, `/{slug}/modules/{moduleId}{path}` (spec p4/06
// C3); it is shown as text, never as a link.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllPages, isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { Badge, ErrorMessage, Section, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import {
  COLLECTIONS,
  COMPONENTS,
  MODULE_ROUTES_FILE,
  MODULE_VERSIONS_PATH,
  TENANT_MODULE_APPLIES_PATH,
  TENANT_MODULES_PATH,
} from '../../../api.ts';
import { text } from '../props.ts';
import { useInstall } from './ModuleHeader.tsx';
import {
  detailOf,
  type Install,
  isObject,
  type Json,
  objects,
  packageRows,
  readInstall,
  readResource,
  readVersion,
  routePublicPath,
  shown,
  str,
  strings,
} from './model.ts';
import { type DeclaredVersion, useDeclaredVersion } from './version.ts';

export const SECTIONS = [
  'access',
  'actions',
  'jobs',
  'subscriptions',
  'events',
  'routes',
  'ports',
  'extensions',
  'ui',
  'files',
] as const;
export type SectionName = (typeof SECTIONS)[number];

export const sectionOf = (value: unknown): SectionName | null => SECTIONS.find((section) => section === value) ?? null;

/** One line of a section: its key (the test id's last part), its badges and its details. */
export interface Entry {
  readonly key: string;
  readonly label?: string | undefined;
  readonly badges?: readonly string[] | undefined;
  readonly details?: readonly string[] | undefined;
  /** A module route's public URL (`module-route-url-{key}`). */
  readonly url?: string | undefined;
}

const joined = (name: string, values: unknown): string | null => {
  const items = Array.isArray(values) ? values.map(shown) : [];
  return items.length === 0 ? null : `${name}: ${items.join(', ')}`;
};
const present = (lines: readonly (string | null)[]): string[] => lines.filter((line): line is string => line !== null);

/** The last segment of a qualified key: `acc-x.ping` is the action `ping` of module `acc-x`. */
const unqualified = (moduleId: string, key: string): string =>
  key.startsWith(`${moduleId}.`) ? key.slice(moduleId.length + 1) : key;

/** What a version declares for `section`, from its manifest and package alone. */
export function declaredEntries(
  section: Exclude<SectionName, 'access' | 'ports'>,
  declared: DeclaredVersion,
  place: { readonly slug: string; readonly origin: string },
): Entry[] {
  const manifest = declared.version.manifest ?? {};
  const moduleId = declared.version.moduleId;
  const files = declared.files;
  const named = (type: string): ReadonlyMap<string, Json> =>
    new Map(packageRows(files, type).map((row) => [unqualified(moduleId, str(row.key) ?? str(row.name) ?? ''), row]));
  switch (section) {
    case 'actions': {
      const tools = named('flow-tools');
      return objects(manifest.actions).map((action) => {
        const key = str(action.key) ?? '';
        return {
          key,
          label: str(tools.get(key)?.displayName) ?? undefined,
          badges: present([str(action.runtime) ?? 'http', isObject(action.async) ? 'async' : null]),
          details: present([
            typeof action.timeoutMs === 'number' ? `timeoutMs: ${String(action.timeoutMs)}` : null,
            str(action.permission),
          ]),
        };
      });
    }
    case 'jobs': {
      const schedules = packageRows(files, 'scheduled-jobs');
      return objects(manifest.jobs).map((job) => {
        const key = str(job.key) ?? '';
        const own = schedules.filter((row) => unqualified(moduleId, str(row.jobType) ?? '') === key);
        return {
          key,
          badges: [str(job.runtime) ?? 'http'],
          details: own.map((row) =>
            `${str(row.key) ?? str(row.name) ?? ''} ${str(row.schedule) ?? str(row.cron) ?? ''}`.trim(),
          ),
        };
      });
    }
    case 'subscriptions':
      return objects(manifest.subscriptions).map((subscription) => ({
        key: str(subscription.key) ?? '',
        details: present([
          joined('eventTypes', subscription.eventTypes),
          joined(COLLECTIONS, subscription.collections),
        ]),
      }));
    case 'events':
      return packageRows(files, 'event-types').map((row) => ({
        key: str(row.eventType) ?? str(row.key) ?? str(row.name) ?? '',
        label: str(row.displayName) ?? undefined,
        badges: row.triggerable === true ? ['triggerable'] : [],
      }));
    case 'routes': {
      const file = files.get(MODULE_ROUTES_FILE);
      return objects(isObject(file) ? file.routes : []).map((route) => {
        const path = str(route.path) ?? '/';
        return {
          key: str(route.key) ?? '',
          badges: present([str(route.kind) ?? 'http', route.auth === 'public' ? 'public' : str(route.permission)]),
          details: present([`${strings(route.methods).join(', ')} ${path}`]),
          url: `${place.origin}${routePublicPath(place.slug, moduleId, path)}`,
        };
      });
    }
    case 'extensions':
      return [
        ...objects(manifest.hooks).map((hook) => ({
          key: str(hook.key) ?? '',
          badges: ['hook'],
          details: present([joined(COLLECTIONS, hook.collections), joined('events', hook.events)]),
        })),
        ...objects(manifest.validators).map((validator) => ({
          key: str(validator.key) ?? '',
          badges: ['validator'],
          details: present([joined(COLLECTIONS, validator.collections), joined('operations', validator.operations)]),
        })),
      ];
    case 'ui': {
      const digest = declared.version.uiSha256;
      if (digest === null) {
        return [];
      }
      return [
        {
          key: 'bundle',
          badges: [declared.version.source === 'platform' ? 'same-origin' : 'isolated'],
          details: [digest],
        },
        ...packageRows(files, COMPONENTS).map((row) => ({
          key: str(row.key) ?? '',
          label: str(row.displayName) ?? undefined,
          details: present([joined('placements', row.placements)]),
        })),
      ];
    }
    case 'files':
      return declared.version.files.map((file) => ({
        key: str(file.path) ?? '',
        badges: present([str(file.kind)]),
        details: present([typeof file.bytes === 'number' ? `${String(file.bytes)} B` : null, str(file.sha256)]),
      }));
  }
}

/** The install's own access: its grants, and its last consent's egress hosts and credential reads. */
export function accessEntries(install: Install, apply: Json | null): Entry[] {
  const grants = install.grants;
  return [
    ...strings(grants.system).map((name) => ({ key: name, badges: ['system'] })),
    ...objects(grants.objects).map((grant) => ({
      key: str(grant.collection) ?? '',
      badges: ['object'],
      details: [strings(grant.actions).join(', ')],
    })),
    ...objects(grants.fields).map((grant) => ({
      key: `${shown(grant.collection)}.${shown(grant.field)}`,
      badges: ['field'],
      details: [shown(grant.visibility)],
    })),
    ...strings(apply?.egress).map((host) => ({ key: host, badges: ['egress'] })),
    ...objects(apply?.credentials).map((credential) => ({
      key: str(credential.key) ?? '',
      badges: ['credential'],
      details: [shown(credential.type)],
    })),
  ];
}

/** The most installs whose manifests the ports section reads to find providers and dependants. */
export const PORT_INSTALL_LIMIT = 50;

/**
 * The ports of a version among the tenant's installs (kn-dev spec p4/07 C3): each provided port
 * with its operations and the installs that require it, each required port with its provider.
 */
export function portEntries(
  manifest: Json,
  others: readonly { readonly moduleId: string; readonly manifest: Json }[],
): Entry[] {
  const requiring = (port: string): string[] =>
    others
      .filter((other) => objects(other.manifest.requires).some((need) => need.port === port))
      .map((o) => o.moduleId);
  const providing = (port: string): string[] =>
    others
      .filter((other) => objects(other.manifest.provides).some((offer) => offer.port === port))
      .map((o) => o.moduleId);
  return [
    ...objects(manifest.provides).map((offer) => {
      const port = str(offer.port) ?? '';
      return {
        key: port,
        badges: ['provides', `v${shown(offer.version)}`],
        details: present([
          joined(
            'operations',
            objects(offer.operations).map((operation) => operation.op),
          ),
          joined('requiredBy', requiring(port)),
        ]),
      };
    }),
    ...objects(manifest.requires).map((need) => {
      const port = str(need.port) ?? '';
      return {
        key: port,
        badges: present(['requires', `v${shown(need.version)}`, need.optional === true ? 'optional' : null]),
        details: present([joined('provider', providing(port).slice(0, 1))]),
      };
    }),
  ];
}

function Entries({
  section,
  entries,
}: {
  readonly section: SectionName;
  readonly entries: readonly Entry[];
}): ReactNode {
  const t = useT();
  if (entries.length === 0) {
    return (
      <p data-testid={`module-contents-${section}-empty`} className="text-muted-fg text-sm">
        {t('setup.modules.contents.empty')}
      </p>
    );
  }
  return (
    <ul className="flex flex-col gap-2 text-sm">
      {entries.map((entry) => (
        <li
          key={`${entry.key} ${(entry.badges ?? []).join(' ')}`}
          data-testid={`module-contents-${section}-${entry.key}`}
        >
          <span className="flex flex-wrap items-center gap-2">
            <span className="font-mono">{entry.key}</span>
            {entry.label === undefined ? null : <span>{entry.label}</span>}
            {(entry.badges ?? []).map((badge) => (
              <Badge key={badge}>{badge}</Badge>
            ))}
          </span>
          {(entry.details ?? []).map((detail) => (
            <span key={detail} className="block break-all text-muted-fg">
              {detail}
            </span>
          ))}
          {entry.url === undefined ? null : (
            <span data-testid={`module-route-url-${entry.key}`} className="block break-all font-mono">
              {entry.url}
            </span>
          )}
        </li>
      ))}
    </ul>
  );
}

const TITLES: Readonly<Record<SectionName, string>> = {
  access: 'setup.modules.contents.access',
  actions: 'setup.modules.contents.actions',
  jobs: 'setup.modules.contents.jobs',
  subscriptions: 'setup.modules.contents.subscriptions',
  events: 'setup.modules.contents.events',
  routes: 'setup.modules.contents.routes',
  ports: 'setup.modules.contents.ports',
  extensions: 'setup.modules.contents.extensions',
  ui: 'setup.modules.contents.ui',
  files: 'setup.modules.contents.files',
};

export function ModuleContents({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const section = sectionOf(props.section);
  const installId = text(props.install) ?? '';
  const scope = props.scope === 'platform' ? 'platform' : 'tenant';
  const install = useInstall(installId);
  const versionId = text(props.version) ?? install.data?.versionId ?? null;
  const declared = useDeclaredVersion(section === 'access' ? null : versionId, scope);
  const applyId = install.data?.lastApplyId ?? null;
  const apply = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'module-last-apply', applyId],
    enabled: section === 'access' && applyId !== null,
    queryFn: async ({ signal }) => {
      const answer = await client.get<{ data?: unknown }>(`${TENANT_MODULE_APPLIES_PATH}/${applyId}`, { signal });
      return readResource(answer.data.data)?.attributes ?? null;
    },
  });
  // Ports are decided among the tenant's installs: the manifests of the others, bounded.
  const others = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'module-port-installs', installId],
    enabled: section === 'ports' && scope === 'tenant' && installId !== '',
    queryFn: async ({ signal }) => {
      const installs = (await fetchAllPages<unknown>(client, TENANT_MODULES_PATH, undefined, { signal }))
        .map(readInstall)
        .filter((row) => row !== null)
        .filter((row) => row.id !== installId && row.versionId !== null)
        .slice(0, PORT_INSTALL_LIMIT);
      const read = await Promise.all(
        installs.map(async (row) => {
          const answer = await client.get<{ data?: unknown }>(`${MODULE_VERSIONS_PATH}/${row.versionId}`, {
            signal,
            query: { 'fields[module-versions]': 'moduleId,manifest' },
          });
          return { moduleId: row.moduleId, manifest: readVersion(answer.data.data)?.manifest ?? {} };
        }),
      );
      return read;
    },
  });

  if (section === null || (installId === '' && versionId === null)) {
    return null;
  }
  const title = t(TITLES[section]);
  const reads = section === 'access' ? [install] : [install, declared, ...(section === 'ports' ? [others] : [])];
  const failed = reads.find((read) => read.isError);
  let body: ReactNode;
  if (failed !== undefined) {
    body = (
      <ErrorMessage
        detail={detailOf(failed.error, '')}
        requestId={isApiError(failed.error) ? failed.error.requestId : null}
        onRetry={() => void failed.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (section === 'access') {
    body =
      install.data === undefined || (applyId !== null && apply.isPending) ? (
        <Skeleton className="h-16" />
      ) : (
        <Entries section={section} entries={accessEntries(install.data, apply.data ?? null)} />
      );
  } else if (declared.data === undefined || (section === 'ports' && others.isLoading)) {
    body = <Skeleton className="h-16" />;
  } else if (section === 'ports') {
    body = <Entries section={section} entries={portEntries(declared.data.version.manifest ?? {}, others.data ?? [])} />;
  } else {
    body = (
      <Entries
        section={section}
        entries={declaredEntries(section, declared.data, { slug: client.slug, origin: window.location.origin })}
      />
    );
  }
  return (
    <Section title={title} testId={`module-contents-${section}`}>
      {body}
    </Section>
  );
}
