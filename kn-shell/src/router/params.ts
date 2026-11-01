// Reading a route row's resolved `params` (spec p1/11 → Router → Targets): route data is checked
// where it is used, and a page whose params do not fit says so instead of rendering blank.
import type { FieldControlOptions, FilterOption, FilterSpec, RouteNames } from '@kn/blocks';

/** A page component's props: the route row's `params`, bindings resolved. */
export type PageProps = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

export function text(value: unknown): string | null {
  return typeof value === 'string' && value !== '' ? value : null;
}

/** A scalar as the filter value the list sends (`true` → `'true'`). */
function scalar(value: unknown): string | undefined {
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean'
    ? String(value)
    : undefined;
}

export function textList(value: unknown): string[] | undefined {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : undefined;
}

/**
 * A record block's sibling routes. `list` and `detail` are required; without `new` or `edit` the
 * block shows no New or Edit control.
 */
export function routeNames(value: unknown): RouteNames | null {
  if (!isObject(value)) {
    return null;
  }
  const list = text(value.list);
  const detail = text(value.detail);
  if (list === null || detail === null) {
    return null;
  }
  return { list, detail, new: text(value.new) ?? undefined, edit: text(value.edit) ?? undefined };
}

function filterOption(value: unknown): FilterOption | null {
  if (!isObject(value) || text(value.value) === null || typeof value.label !== 'string') {
    return null;
  }
  const filterValue = scalar(value.filterValue);
  return { value: String(value.value), label: value.label, ...(filterValue === undefined ? {} : { filterValue }) };
}

export function filterSpecs(value: unknown): FilterSpec[] | undefined {
  if (!Array.isArray(value)) {
    return undefined;
  }
  return value.flatMap((item): FilterSpec[] => {
    if (!isObject(item)) {
      return [];
    }
    const field = text(item.field);
    const op = text(item.op);
    const control = item.control;
    if (field === null || op === null || (control !== 'text' && control !== 'select' && control !== 'toggle')) {
      return [];
    }
    const options = Array.isArray(item.options)
      ? item.options.map(filterOption).filter((option): option is FilterOption => option !== null)
      : undefined;
    const whenOff = scalar(item.whenOff);
    return [
      {
        field,
        control,
        op,
        label: typeof item.label === 'string' ? item.label : field,
        ...(options === undefined ? {} : { options }),
        ...(whenOff === undefined ? {} : { whenOff }),
      },
    ];
  });
}

export function rowActions(value: unknown): Array<'edit' | 'delete'> | undefined {
  return Array.isArray(value)
    ? value.filter((item): item is 'edit' | 'delete' => item === 'edit' || item === 'delete')
    : undefined;
}

/** `fieldControls`: per field, a reference control's `filter` (string values; bindings resolved). */
export function fieldControls(value: unknown): FieldControlOptions | undefined {
  if (!isObject(value)) {
    return undefined;
  }
  const controls: Record<string, { filter?: Readonly<Record<string, string>> }> = {};
  for (const [field, options] of Object.entries(value)) {
    if (!isObject(options)) {
      continue;
    }
    if (isObject(options.filter)) {
      const filter: Record<string, string> = {};
      for (const [key, item] of Object.entries(options.filter)) {
        const v = scalar(item);
        if (v !== undefined) {
          filter[key] = v;
        }
      }
      controls[field] = { filter };
    } else {
      controls[field] = {};
    }
  }
  return controls;
}

export interface StatSpec {
  readonly label: string;
  readonly collection: string;
  /** Field → value, sent as `filter[<field>][eq]`. */
  readonly filter: Readonly<Record<string, string>>;
}

/** The setup hub's `params.stats`: `[{label, collection, filter?}]`. */
export function statSpecs(value: unknown): StatSpec[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.flatMap((item): StatSpec[] => {
    if (!isObject(item) || typeof item.label !== 'string' || text(item.collection) === null) {
      return [];
    }
    const filter: Record<string, string> = {};
    if (isObject(item.filter)) {
      for (const [key, v] of Object.entries(item.filter)) {
        const s = scalar(v);
        if (s !== undefined) {
          filter[key] = s;
        }
      }
    }
    return [{ label: item.label, collection: String(item.collection), filter }];
  });
}
