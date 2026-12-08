// A `ui-routes` row's `target` (kn-protocol `ui-route-target.v1`; spec p2/33 R11, R13) as the route
// target editor edits it: the form's control value is the JSON field's text, and each change keeps
// what the editor does not show (a component's or view's `params`).

export const TARGET_KINDS = ['view', 'component', 'redirect', 'external'] as const;
export type TargetKind = (typeof TARGET_KINDS)[number];

type Target = Readonly<Record<string, unknown>>;

const object = (value: unknown): value is Target =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** The target of a control value (its JSON text); `{}` when the text is blank or not an object. */
export function targetOf(value: unknown): Target {
  if (typeof value !== 'string' || value.trim() === '') return {};
  try {
    const parsed: unknown = JSON.parse(value);
    return object(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

/** The target as the form's control value. */
export function textOf(target: Target): string {
  return JSON.stringify(target, null, 2);
}

/** The target's kind; a blank target starts as a view. */
export function kindOf(target: Target): TargetKind {
  return TARGET_KINDS.find((kind) => kind === target.kind) ?? 'view';
}

/** A new kind starts empty: `ref` or `url` belong to one kind, and `params` to a component or view. */
export function withKind(target: Target, kind: TargetKind): Target {
  if (kind === kindOf(target) && target.kind === kind) return target;
  return kind === 'external' ? { kind, url: '', newTab: true } : { kind, ref: '' };
}

/** The target with `ref` chosen; a component's or view's `params` stay as they were. */
export function withRef(target: Target, ref: string): Target {
  const kind = kindOf(target);
  if (kind === 'external') return target;
  const params = kind !== 'redirect' && object(target.params) ? { params: target.params } : {};
  return { kind, ref, ...params };
}

/** An external target with `url` or `newTab` changed. */
export function withExternal(target: Target, change: { readonly url?: string; readonly newTab?: boolean }): Target {
  const url = change.url ?? (typeof target.url === 'string' ? target.url : '');
  const newTab = change.newTab ?? target.newTab !== false;
  return { kind: 'external', url, newTab };
}
