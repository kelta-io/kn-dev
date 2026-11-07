// Preview (spec p2/35 R15, Q1): the real runtime over the draft, as the signed-in author. Inert
// actions come from the runtime's own preview mode, so there is no second renderer. It never goes
// through `shell.view`, and nothing renders to any other user.
import { type AdmittedView, readView, type ViewPreview, ViewRuntime } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useRouteTable, useWorkspace } from '@kn/shell-api';
import { cn, NativeSelect, Skeleton, toast, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo, useRef, useState } from 'react';
import { useBuilder } from './context.tsx';

const WIDTHS = { phone: 'max-w-sm', tablet: 'max-w-3xl', desktop: 'max-w-none' } as const;
type Width = keyof typeof WIDTHS;

const WIDTH_KEYS = {
  phone: 'core.builder.width.phone',
  tablet: 'core.builder.width.tablet',
  desktop: 'core.builder.width.desktop',
} as const;

export function Preview(): ReactNode {
  const t = useT();
  const api = useApi();
  const table = useRouteTable();
  const workspace = useWorkspace();
  const [width, setWidth] = useState<Width>('desktop');
  const definition = useBuilder((state) => state.history.present);
  const row = useBuilder((state) => state.row);
  // The tenant's effective limits come with a render; the builder's own view has one.
  const own = (table.current?.target as { readonly ref?: string } | null)?.ref ?? '';
  const limits = useQuery({
    queryKey: ['builder-view-limits', own],
    queryFn: async ({ signal }) => {
      const read = await readView(api, own, { signal });
      if (read.kind !== 'view') {
        throw new Error('the builder cannot read its own view');
      }
      return read.view.limits;
    },
  });
  const preview = useMemo<ViewPreview>(() => ({ onInert: () => toast(t('blocks.view.previewInert'), 'neutral') }), [t]);
  // A new draft is a new runtime, as a new content hash is for a stored view.
  const revision = useRef({ definition, count: 0 });
  if (revision.current.definition !== definition) {
    revision.current = { definition, count: revision.current.count + 1 };
  }
  if (limits.data === undefined || row === null) {
    return <Skeleton />;
  }
  const view: AdmittedView = {
    name: row.name,
    area: row.area,
    contentHash: revision.current.count.toString(16).padStart(64, '0'),
    definition,
    limits: limits.data,
    subjectId: '',
    tenantId: '',
  };
  return (
    <section aria-label={t('core.builder.previewRegion')} className="grid gap-2">
      <p className="text-sm text-muted-foreground">{t('core.builder.previewNote')}</p>
      <NativeSelect
        aria-label={t('core.builder.deviceWidth')}
        value={width}
        onChange={(event) => setWidth(event.target.value as Width)}
      >
        {(Object.keys(WIDTHS) as Width[]).map((name) => (
          <option key={name} value={name}>
            {t(WIDTH_KEYS[name])}
          </option>
        ))}
      </NativeSelect>
      <div className={cn('w-full rounded border border-border p-2', WIDTHS[width])}>
        <ViewRuntime
          view={view}
          routeParams={{}}
          principalKey={`preview:${workspace.slug}`}
          setupRoute={row.area === 'setup'}
          preview={preview}
        />
      </div>
    </section>
  );
}
