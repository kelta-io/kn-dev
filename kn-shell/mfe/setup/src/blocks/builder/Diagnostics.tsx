// Diagnostics (spec p2/35 R9, R10): the server's list. Choosing one selects its node. A failed
// check says "not checked": it never reads as valid.
import { Badge, Button, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { pointerTarget } from './model.ts';

const CHECK_KEYS = {
  checking: 'core.builder.check.checking',
  checked: 'core.builder.check.checked',
  failed: 'core.builder.check.failed',
} as const;

const SEVERITY_KEYS = { error: 'core.builder.error', warning: 'core.builder.warning' } as const;

export function Diagnostics(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const diagnostics = useBuilder((state) => state.diagnostics);
  const check = useBuilder((state) => state.check);
  return (
    <section data-testid="builder-diagnostics" aria-label={t('core.builder.diagnostics')} className="grid gap-1">
      <h2 className="text-sm font-medium">{t('core.builder.diagnostics')}</h2>
      <p role="status" className="text-xs text-muted-foreground">
        {t(CHECK_KEYS[check])}
      </p>
      {diagnostics.map((item) => (
        <Button
          key={`${item.code}${item.pointer}`}
          variant="secondary"
          size="sm"
          onClick={() => store.select(pointerTarget(store.definition, item.pointer).node)}
        >
          <Badge tone={item.severity === 'error' ? 'danger' : 'warning'}>{t(SEVERITY_KEYS[item.severity])}</Badge>
          {item.message}
          <span className="text-xs text-muted-foreground">{item.code}</span>
        </Button>
      ))}
    </section>
  );
}
