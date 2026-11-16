// The route form's draft, and how a row and a refusal map to it (spec p2/33 R33).

export const TARGET_KINDS = ['view', 'component', 'redirect', 'external'] as const;

export interface RouteDraft {
  readonly path: string;
  readonly title: string;
  readonly area: string;
  readonly chrome: string;
  readonly kind: (typeof TARGET_KINDS)[number];
  /** The component, view or route the target names. */
  readonly ref: string;
  /** A component's or view's params stay as they are: this form does not edit them. */
  readonly params: unknown;
  readonly url: string;
  readonly newTab: boolean;
  /** Comma-separated names. */
  readonly permissions: string;
  readonly enabled: boolean;
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** The draft of a row's attributes; `{}` gives a new row's. */
export function routeDraft(attributes: Readonly<Record<string, unknown>>): RouteDraft {
  const target = (attributes.target ?? {}) as Readonly<Record<string, unknown>>;
  const kind = TARGET_KINDS.find((item) => item === target.kind) ?? 'view';
  const permissions = Array.isArray(attributes.permissions) ? attributes.permissions : [];
  return {
    path: text(attributes.path),
    title: text(attributes.title),
    area: text(attributes.area) || 'app',
    chrome: text(attributes.chrome) || 'app',
    kind,
    ref: text(target.ref),
    params: target.params,
    url: text(target.url),
    newTab: target.newTab !== false,
    permissions: permissions.map(text).join(', '),
    enabled: attributes.enabled !== false,
  };
}

function targetOf(draft: RouteDraft): Readonly<Record<string, unknown>> {
  if (draft.kind === 'external') {
    return { kind: draft.kind, url: draft.url, newTab: draft.newTab };
  }
  const params = draft.kind === 'redirect' || draft.params === undefined ? {} : { params: draft.params };
  return { kind: draft.kind, ref: draft.ref, ...params };
}

/** The attributes a save writes; `name` is a new row's alone. */
export function routeAttributes(draft: RouteDraft): Readonly<Record<string, unknown>> {
  return {
    path: draft.path,
    title: draft.title === '' ? null : draft.title,
    area: draft.area,
    chrome: draft.chrome,
    target: targetOf(draft),
    permissions: draft.permissions
      .split(',')
      .map((name) => name.trim())
      .filter((name) => name !== ''),
    enabled: draft.enabled,
  };
}

/** A new row's name: `tenant.` (R18), the path's words, and a suffix that keeps it unique. */
export function routeName(path: string, suffix: string = crypto.randomUUID().slice(0, 8)): string {
  const words = path
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((word) => word !== '')
    .join('-')
    .slice(0, 60);
  return `tenant.route-${words === '' ? 'page' : words}-${suffix}`;
}

interface ErrorObject {
  readonly detail?: string;
  readonly title?: string;
  readonly source?: { readonly pointer?: string };
}

const ATTRIBUTE = /^\/data\/attributes\/([^/]+)/;

/** A refusal's messages by attribute; empty when none points at one. */
export function fieldErrors(error: unknown): Readonly<Record<string, string>> {
  const errors = (error as { readonly errors?: readonly ErrorObject[] } | null)?.errors ?? [];
  const fields: Record<string, string> = {};
  for (const item of errors) {
    const attribute = ATTRIBUTE.exec(item.source?.pointer ?? '')?.[1];
    if (attribute !== undefined && fields[attribute] === undefined) {
      fields[attribute] = item.detail ?? item.title ?? attribute;
    }
  }
  return fields;
}
