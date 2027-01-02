/** The report's blocks as a list, on the layout and the PDF screen (kn-dev specs p11/04 R22, R35, p11/05 R28). */
import { Icon, type MenuItem } from '@kn/ui';
import { type ReactNode, useMemo, useRef } from 'react';
import {
  type BuilderNode,
  type ComponentNode,
  type OutlineExtras,
  type OutlineTestIds,
  Outline as Shared,
} from '../design/index.ts';
import { useBuilder, useBuilderT, useStore } from './context.tsx';
import { useDatasetName } from './DatasetMenu.tsx';
import { startsPage } from './paper.ts';
import { ReportStage, type StageWords } from './stage.ts';

export const shortName = (type: string): string => type.replace('kn.', '');

/** The stage over this builder's store; its words follow the page's language. */
export function useStage(): ReportStage {
  const t = useBuilderT();
  const store = useStore();
  const nameOf = useDatasetName();
  const latest = useRef({ t, nameOf });
  latest.current = { t, nameOf };
  return useMemo(() => {
    const say = (key: string, params?: Readonly<Record<string, string | number>>): string =>
      latest.current.t(key, params);
    const words: StageWords = {
      text: (key, params) => say(`blocks.reportBuilder.stage.${key}`, params),
      name: (type) => say(`blocks.reportBuilder.block.${shortName(type)}`),
      newText: () => say('blocks.reportBuilder.newText'),
      newTab: (n) => say('blocks.reportBuilder.newTab', { n }),
      cannot: (type) =>
        say('blocks.reportBuilder.cannotDraw', { name: say(`blocks.reportBuilder.block.${shortName(type)}`) }),
      title: (dataset) => (dataset === undefined ? '' : latest.current.nameOf(dataset)),
    };
    return new ReportStage(store, words);
  }, [store]);
}

const TEST_IDS: OutlineTestIds = {
  list: 'kn-report-builder-outline',
  row: () => 'kn-report-builder-outline-item',
  menu: 'kn-report-builder-outline-menu',
};

/** That a block begins a page of the PDF. */
function Break({ node }: { readonly node: BuilderNode }): ReactNode {
  const t = useBuilderT();
  const { report } = useBuilder();
  return startsPage(report, node.id) ? (
    <span data-testid="kn-report-builder-break" className="ms-auto inline-flex text-muted-fg">
      <Icon name="file-plus-corner" />
      <span className="sr-only">{t('blocks.reportBuilder.pdf.breaks')}</span>
    </span>
  ) : null;
}

const paletteBlock = (): HTMLElement | null => document.querySelector('[data-testid="kn-report-builder-block"]');

export function Outline({ stage }: { readonly stage: ReportStage }): ReactNode {
  const t = useBuilderT();
  const store = useStore();
  const extras = useMemo<OutlineExtras>(
    () => ({
      Mark: Break,
      actions: (node, place): readonly MenuItem[] => {
        const breaks = startsPage(store.report, node.id);
        const { type } = node as ComponentNode;
        const name = stage.nameOf(node) ?? stage.component(type)?.displayName ?? type;
        return [
          {
            key: 'break',
            label: t(breaks ? 'blocks.reportBuilder.pdf.noBreak' : 'blocks.reportBuilder.pdf.break'),
            icon: 'file-plus-corner',
            testId: 'kn-report-builder-outline-break',
            // The first block stands on a new page anyway.
            disabled: !breaks && place.parent === null && place.index === 0,
            onSelect: () =>
              store.startPage(
                node.id,
                !breaks,
                t(breaks ? 'blocks.reportBuilder.pdf.noBreakSaid' : 'blocks.reportBuilder.pdf.breakSaid', { name }),
              ),
          },
        ];
      },
    }),
    [stage, store, t],
  );
  return (
    <Shared
      host={stage}
      label={t('blocks.reportBuilder.outline.title')}
      empty={t('blocks.reportBuilder.outline.empty')}
      testIds={TEST_IDS}
      extras={extras}
      afterLast={paletteBlock}
    />
  );
}
