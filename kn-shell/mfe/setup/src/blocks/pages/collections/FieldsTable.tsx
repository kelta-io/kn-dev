// The fields of one collection as rows, with the move handle of kn-dev spec p8/36 R19: a drag, or
// Space, the arrow keys and Space again; Escape cancels. The table keeps the lifted order; the
// caller writes a drop.
import { type Drop, useDrag } from '@kn/blocks';
import type { JsonApiResource } from '@kn/sdk';
import { Badge, Button, cn, Icon, LiveRegion, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useState } from 'react';
import { type FieldTypes, toDraft, typeLabel } from '../../../core/fields.ts';
import { moved } from './reorder.ts';

interface Lifted {
  readonly id: string;
  readonly from: number;
  readonly at: number;
}

export interface FieldsTableProps {
  readonly fields: readonly JsonApiResource[];
  readonly types: FieldTypes | undefined;
  /** The field open in the editor. */
  readonly chosen: string | null;
  /** Whether the caller may change the order; false shows no handle. */
  readonly mayMove: boolean;
  /** A write is running. */
  readonly busy: boolean;
  readonly onChoose: (field: JsonApiResource) => void;
  readonly onDelete: (field: JsonApiResource) => void;
  readonly onMove: (next: readonly JsonApiResource[]) => void;
}

const isSystem = (field: JsonApiResource): boolean => field.attributes.systemMaintained === true;

export function FieldsTable({
  fields,
  types,
  chosen,
  mayMove,
  busy,
  onChoose,
  onDelete,
  onMove,
}: FieldsTableProps): ReactNode {
  const t = useT();
  const [lifted, setLifted] = useState<Lifted | null>(null);
  const [announcement, setAnnouncement] = useState('');
  const movable = fields.filter((field) => !isSystem(field));
  const count = movable.length;
  const shown = lifted === null ? fields : moved(fields, lifted.from, lifted.at);
  const nameOf = (id: string): string => toDraft(fields.find((field) => field.id === id) as JsonApiResource).name;
  const say = (key: string, id: string, at: number): void =>
    setAnnouncement(t(key, { name: nameOf(id), position: at + 1, count }));

  const drop = (id: string, from: number, to: number): void => {
    setLifted(null);
    say('core.field.moveDropped', id, to);
    if (from !== to) onMove(moved(fields, from, to));
  };
  const cancel = (): void => {
    setLifted(null);
    setAnnouncement(t('core.field.moveCancelled'));
  };
  const drag = useDrag(({ key, target }: Drop) => {
    const over = target?.closest<HTMLElement>('tr[data-field-id]')?.dataset.fieldId;
    const from = movable.findIndex((field) => field.id === key);
    const to = movable.findIndex((field) => field.id === over);
    if (!busy && from >= 0 && to >= 0) drop(key, from, to);
  });
  const onKeyDown = (event: KeyboardEvent, id: string): void => {
    if (event.key === ' ') {
      event.preventDefault();
      if (lifted !== null) {
        drop(id, lifted.from, lifted.at);
      } else if (!busy) {
        const from = movable.findIndex((field) => field.id === id);
        setLifted({ id, from, at: from });
        say('core.field.moveLifted', id, from);
      }
    } else if (lifted !== null && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      event.preventDefault();
      const at = Math.min(count - 1, Math.max(0, lifted.at + (event.key === 'ArrowUp' ? -1 : 1)));
      setLifted({ ...lifted, at });
      say('core.field.moveAt', id, at);
    } else if (lifted !== null && event.key === 'Escape') {
      event.preventDefault();
      cancel();
    }
  };

  return (
    <>
      <LiveRegion message={announcement} />
      {mayMove ? (
        <p id="move-field-hint" className="sr-only">
          {t('core.field.moveHint')}
        </p>
      ) : null}
      <div className="@container overflow-x-auto">
        <table data-testid="fields-table" className="w-full text-start text-sm">
          <thead className="text-muted-fg">
            <tr>
              {/* The name stays the first cell: the handle sits in it. Beside the panel the narrowest
                list drops Required, then Type: the panel shows both. */}
              <th className="py-2 pe-4 text-start font-medium">{t('core.field.name')}</th>
              <th className="py-2 pe-4 text-start font-medium">{t('core.field.displayName')}</th>
              <th className="@md:table-cell hidden py-2 pe-4 text-start font-medium">{t('core.field.type')}</th>
              <th className="@2xl:table-cell hidden py-2 pe-4 text-start font-medium">{t('core.field.required')}</th>
              <th className="py-2 font-medium">
                <span className="sr-only">{t('core.field.actions')}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {shown.map((field, index) => {
              const draft = toDraft(field);
              const system = isSystem(field);
              const current = field.id === chosen;
              return (
                <tr
                  key={field.id}
                  data-testid={`field-row-${index}`}
                  data-field-id={system ? undefined : field.id}
                  className={cn(
                    'border-border border-t',
                    current ? 'bg-primary/8' : null,
                    lifted?.id === field.id ? 'bg-accent' : null,
                  )}
                >
                  <td className="py-2 pe-4 font-mono">
                    <span className="flex items-center gap-1">
                      {mayMove ? (
                        system ? (
                          <span aria-hidden className="w-7 shrink-0" />
                        ) : (
                          <button
                            type="button"
                            {...drag(field.id)}
                            data-testid={`move-field-${index}`}
                            aria-label={t('core.field.moveNamed', { name: draft.name })}
                            aria-describedby="move-field-hint"
                            aria-pressed={lifted?.id === field.id}
                            className="inline-flex size-7 shrink-0 cursor-grab items-center justify-center rounded-md text-muted-fg hover:bg-muted"
                            onKeyDown={(event) => onKeyDown(event, field.id)}
                            onBlur={() => {
                              if (lifted !== null) cancel();
                            }}
                          >
                            <Icon name="grip-vertical" />
                          </button>
                        )
                      ) : null}
                      {draft.name}
                    </span>
                  </td>
                  <td className="py-2 pe-4">
                    <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
                      {draft.displayName}
                      {system ? <Badge>{t('core.field.system')}</Badge> : null}
                    </span>
                  </td>
                  <td className="@md:table-cell hidden py-2 pe-4">{typeLabel(types, draft.type)}</td>
                  <td className="@2xl:table-cell hidden py-2 pe-4">
                    {t(draft.required ? 'core.field.yes' : 'core.field.no')}
                  </td>
                  <td className="py-2">
                    {system ? null : (
                      <span className="flex justify-end gap-1">
                        <Button
                          variant="ghost"
                          size="icon"
                          testId={`edit-field-button-${index}`}
                          aria-label={t('core.field.editNamed', { name: draft.name })}
                          {...(current ? { 'aria-current': 'true' as const } : {})}
                          onClick={() => onChoose(field)}
                        >
                          <Icon name="pencil" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          testId={`delete-field-button-${index}`}
                          aria-label={t('core.field.deleteNamed', { name: draft.name })}
                          onClick={() => onDelete(field)}
                        >
                          <Icon name="trash-2" />
                        </Button>
                      </span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </>
  );
}
