// The palette (spec p2/35 R3): every catalog entry with the placement `view`, by category and
// display name. A click adds to the selection, or the root; a drag drops at a place on the canvas.
// On a record page or form (R16) the collection's fields come first, each a `kn.record-field` (a
// `kn.record-control` on a form, which offers only fields it can hold); a field the
// page holds already is marked and not offered again.
import { Badge, Button, Input, useT } from '@kn/ui';
import { type ReactNode, useMemo, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { addComponent, addField, COMPONENT_DRAG, clickPlace, endDrag, slotAccepts, startDrag } from './edits.ts';
import { formable, placedFields } from './recordPage.ts';
import type { Descriptor } from './store.ts';

const placeable = (entry: Descriptor): boolean => entry.placements.includes('view');

export function Palette(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const catalog = useBuilder((state) => state.catalog);
  const selected = useBuilder((state) => state.selected);
  const definition = useBuilder((state) => state.history.present);
  const [query, setQuery] = useState('');
  // kn-dev spec p2/44 R3: a selection whose first open slot takes only some keys offers only those.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the place follows the selection and the definition.
  const accepted = useMemo(() => slotAccepts(store, clickPlace(store)), [store, selected, definition]);
  const groups = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const found = catalog
      .filter(placeable)
      .filter((entry) => accepted === null || accepted.includes(entry.key))
      .filter((entry) => entry.displayName.toLowerCase().includes(needle))
      .sort((a, b) => a.displayName.localeCompare(b.displayName));
    const byCategory = new Map<string, Descriptor[]>();
    for (const entry of found) {
      byCategory.set(entry.category, [...(byCategory.get(entry.category) ?? []), entry]);
    }
    return [...byCategory].sort(([a], [b]) => a.localeCompare(b));
  }, [catalog, query, accepted]);
  return (
    <section data-testid="builder-palette" aria-label={t('core.builder.palette')} className="grid content-start gap-2">
      <Input
        type="search"
        aria-label={t('core.builder.paletteSearch')}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      <FieldGroup query={query} />
      {groups.map(([category, entries]) => (
        <div key={category} className="grid gap-1">
          <h2 className="text-xs font-medium text-muted-foreground">{category}</h2>
          {entries.map((entry) => (
            <Button
              key={entry.key}
              variant="secondary"
              size="sm"
              draggable
              onDragStart={(event) => {
                event.dataTransfer.setData(COMPONENT_DRAG, entry.key);
                startDrag({ key: entry.key });
              }}
              onDragEnd={endDrag}
              onClick={() => addComponent(store, entry, t)}
            >
              {entry.displayName}
              {entry.bundle === 'setup' ? <Badge>{t('core.builder.setupBlock')}</Badge> : null}
            </Button>
          ))}
        </div>
      ))}
    </section>
  );
}

/** The record page's fields, by the schema's order (R16). */
function FieldGroup({ query }: { readonly query: string }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const schema = useBuilder((state) => state.schema);
  const kind = useBuilder((state) => state.recordKind);
  const definition = useBuilder((state) => state.history.present);
  const placed = useMemo(
    () => (kind === null ? new Set<string>() : placedFields(definition, kind)),
    [definition, kind],
  );
  if (schema === null || kind === null) {
    return null;
  }
  const needle = query.trim().toLowerCase();
  const fields = schema.fields
    .filter((field) => kind.slot === 'detail.page' || formable(field))
    .map((field) => ({ name: field.name, label: field.displayName ?? field.name }))
    .filter((field) => field.label.toLowerCase().includes(needle) || field.name.toLowerCase().includes(needle));
  if (fields.length === 0) {
    return null;
  }
  return (
    <div className="grid gap-1" data-testid="builder-fields">
      <h2 className="text-xs font-medium text-muted-foreground">
        {t('core.builder.collectionFields', { collection: schema.displayName ?? schema.name })}
      </h2>
      {fields.map((field) => {
        const isPlaced = placed.has(field.name);
        return (
          <Button
            key={field.name}
            variant="secondary"
            size="sm"
            disabled={isPlaced}
            onClick={() => addField(store, field.name, field.label, t)}
          >
            {field.label}
            {isPlaced ? <Badge>{t('core.builder.fieldPlaced')}</Badge> : null}
          </Button>
        );
      })}
    </div>
  );
}
