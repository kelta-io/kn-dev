// The view builder's notice beside an isolated block's props (kn-dev spec p4/14 C17): an isolated
// module's frame can send what it receives to the module's server, so whatever a view binds into
// its props can reach that server. A compiled or same-origin block shows no notice.
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBuilder } from './context.tsx';
import type { ComponentNode } from './model.ts';

export function IsolatedBindingNotice({ node }: { readonly node: ComponentNode }): ReactNode {
  const t = useT();
  const isolated = useBuilder((state) => state.isolatedKeys.includes(node.type));
  if (!isolated) {
    return null;
  }
  return (
    <p
      role="note"
      data-testid={`builder-isolated-binding-${node.id}`}
      className="rounded border border-border bg-muted p-2 text-xs text-muted-foreground"
    >
      {t('setup.viewBuilder.isolatedBinding')}
    </p>
  );
}
