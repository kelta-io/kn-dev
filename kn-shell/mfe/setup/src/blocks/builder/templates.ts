// View templates (kn-dev spec p8/33): the rows New view and a collection's Record page step offer.
// A template is data; the workspace's core fills it (`CoreRuntime.fillViewTemplate`), so nothing
// here knows a template by name.
import type { CoreRuntimeContext } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  type CollectionSchema,
  fetchAllPages,
  type JsonApiResource,
  type ViewDefinition,
} from '@kn/sdk';
import type { ContextType } from 'react';
import { VIEW_TEMPLATES } from '../../api.ts';

/** The core's fill, as this bundle reaches it: through the view runtime, never `@kn/ui-core`. */
export type ViewTemplateFill = ReturnType<NonNullable<ContextType<typeof CoreRuntimeContext>>['fillViewTemplate']>;
export type TemplateOmission = ViewTemplateFill['omitted'][number];

export type TemplateKind = 'view' | 'detail.page';

export interface Template {
  readonly name: string;
  /** A text, or a `setup` message key. */
  readonly label: string;
  readonly description: string | null;
  readonly definition: unknown;
}

/** Fills a template against a collection definition: the workspace core's, never this bundle's. */
export type Filler = (template: Template, kind: TemplateKind, schema: CollectionSchema) => ViewTemplateFill;

/** The active templates of `kind`, by `sortOrder` then `name`. */
export async function templatesOf(
  api: ApiClient,
  kind: TemplateKind,
  signal?: AbortSignal,
): Promise<readonly Template[]> {
  const rows = await fetchAllPages<JsonApiResource>(
    api,
    `/api/${VIEW_TEMPLATES}`,
    [
      ['filter[kind][eq]', kind],
      ['filter[active][eq]', 'true'],
      ['sort', 'sortOrder,name'],
      ['page[size]', '200'],
    ],
    signal === undefined ? {} : { signal },
  );
  return rows.map((row) => {
    const a = (row.attributes ?? {}) as Readonly<Record<string, unknown>>;
    return {
      name: String(a.name),
      label: String(a.label),
      description: typeof a.description === 'string' ? a.description : null,
      definition: a.definition,
    };
  });
}

/** The definition of a fill, or null when the template is unavailable. */
export const filledDefinition = (fill: ViewTemplateFill): ViewDefinition | null =>
  fill.definition === undefined ? null : (fill.definition as unknown as ViewDefinition);
