// The palette (spec p2/35 R3): every catalog entry with the placement `view`, by category and
// display name. A click adds to the selection, or the root; a drag drops at a place on the canvas.
import { Badge, Button, Input, useT } from '@kn/ui';
import { type ReactNode, useMemo, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { addComponent, COMPONENT_DRAG } from './edits.ts';
import type { Descriptor } from './store.ts';

const placeable = (entry: Descriptor): boolean => entry.placements.includes('view');

export function Palette(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const catalog = useBuilder((state) => state.catalog);
  const [query, setQuery] = useState('');
  const groups = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const found = catalog
      .filter(placeable)
      .filter((entry) => entry.displayName.toLowerCase().includes(needle))
      .sort((a, b) => a.displayName.localeCompare(b.displayName));
    const byCategory = new Map<string, Descriptor[]>();
    for (const entry of found) {
      byCategory.set(entry.category, [...(byCategory.get(entry.category) ?? []), entry]);
    }
    return [...byCategory].sort(([a], [b]) => a.localeCompare(b));
  }, [catalog, query]);
  return (
    <section data-testid="builder-palette" aria-label={t('core.builder.palette')} className="grid content-start gap-2">
      <Input
        type="search"
        aria-label={t('core.builder.paletteSearch')}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      {groups.map(([category, entries]) => (
        <div key={category} className="grid gap-1">
          <h2 className="text-xs font-medium text-muted-foreground">{category}</h2>
          {entries.map((entry) => (
            <Button
              key={entry.key}
              variant="secondary"
              size="sm"
              draggable
              aria-label={entry.displayName}
              onDragStart={(event) => event.dataTransfer.setData(COMPONENT_DRAG, entry.key)}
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
