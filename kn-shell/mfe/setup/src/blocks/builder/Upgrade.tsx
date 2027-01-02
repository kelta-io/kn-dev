// Upgrade (spec p2/35 R18, p2/29 Q3): a node of an old major stays until the author asks. The
// compiled upgraders' preview shows the new definition and what the server finds in it; applying it is an
// ordinary edit, saved by the same `PATCH`. Nothing upgrades on its own.
import { PACKAGED_UPGRADERS, previewViewUpgrade, type ViewUpgrader } from '@kn/blocks/view-runtime';
import { Button, Dialog, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import type { ComponentNode } from './model.ts';

/** The upgraders of this build. A retired major adds one here with its replacement. */
export const UPGRADERS: { current: readonly ViewUpgrader[] } = { current: PACKAGED_UPGRADERS };

export function UpgradeButton({ node }: { readonly node: ComponentNode }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const major = Number(node.componentVersion.split('.')[0]);
  if (!UPGRADERS.current.some(({ from }) => from.key === node.type && from.major === major)) {
    return null;
  }
  return (
    <Button
      variant="secondary"
      size="sm"
      onClick={(event) => {
        event.stopPropagation();
        void store.reviewUpgrade(previewViewUpgrade(store.definition, UPGRADERS.current));
      }}
    >
      {t('core.builder.upgrade')}
    </Button>
  );
}

export function UpgradeDialog(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const upgrade = useBuilder((state) => state.upgrade);
  return (
    <Dialog
      open={upgrade !== null}
      onOpenChange={(open) => {
        if (!open) {
          void store.reviewUpgrade(null);
        }
      }}
      title={t('core.builder.upgradeTitle')}
    >
      {upgrade === null ? null : (
        <div className="grid gap-2">
          <ul className="text-sm">
            {upgrade.diagnostics?.map((item) => (
              <li key={`${item.code}:${item.pointer}`}>{`${item.code} ${item.pointer}`}</li>
            ))}
          </ul>
          <pre data-testid="builder-upgrade-definition" className="max-h-96 overflow-auto text-xs">
            {JSON.stringify(upgrade.definition, null, 2)}
          </pre>
          <Button
            onClick={() => {
              store.edit(() => upgrade.definition, t('core.builder.upgraded', { name: upgrade.upgraded.join(', ') }));
              void store.reviewUpgrade(null);
            }}
          >
            {t('core.builder.upgradeApply')}
          </Button>
        </div>
      )}
    </Dialog>
  );
}
