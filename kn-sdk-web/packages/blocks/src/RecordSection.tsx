import type { RenderModelRecordSection } from '@kn/protocol';
import { Button, cn, Icon, Section, TabList, TabsPanel, useT } from '@kn/ui';
import { type ReactNode, useContext, useLayoutEffect, useState } from 'react';
import { SectionTabs, sectionGrid } from './record-page.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RecordSectionProps {
  readonly title?: string | undefined;
  /** 1 to 4; a phone shows one. */
  readonly columns?: number | undefined;
  /** The state until the user changes it. */
  readonly collapsed?: boolean | undefined;
  /** As a tab: a count beside its title, zero included (kn-dev spec ops/ui-ledger R13, R23). */
  readonly count?: number | null | undefined;
  readonly children?: ReactNode;
  /** The tab's name in `kn.record-detail`'s `tabs` slot: the view node's id. */
  readonly name?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * A titled part of a record page (spec p2/34 R5): a grid of `columns` for its children, under a
 * heading that collapses it. In `kn.record-detail`'s `tabs` slot it is a tab. In a view,
 * `RecordSectionNode` draws it: there the core decides whether it shows and keeps its collapse.
 */
export function RecordSection({
  title,
  columns = 2,
  collapsed = false,
  count,
  children,
  name,
  testId = 'record-section',
}: RecordSectionProps): ReactNode {
  const t = useT();
  const register = useContext(SectionTabs);
  const tabName = register === null ? undefined : name;
  const [closed, setClosed] = useState(collapsed);

  useLayoutEffect(() => {
    if (register !== null && tabName !== undefined) {
      return register({
        name: tabName,
        label: title ?? tabName,
        ...(typeof count === 'number' ? { count } : {}),
      });
    }
  }, [register, tabName, title, count]);

  const content = (
    <SectionTabs.Provider value={null}>
      <div className={sectionGrid(columns)}>{children}</div>
    </SectionTabs.Provider>
  );
  if (tabName !== undefined) {
    return <TabsPanel value={tabName}>{content}</TabsPanel>;
  }

  return (
    <div>
      <Section
        testId={testId}
        {...(title === undefined ? {} : { title })}
        {...(title === undefined
          ? {}
          : {
              actions: (
                <Button
                  variant="ghost"
                  size="icon"
                  aria-expanded={!closed}
                  aria-label={t(closed ? 'blocks.section.expand' : 'blocks.section.collapse', { section: title })}
                  onClick={() => setClosed(!closed)}
                >
                  <Icon name={closed ? 'chevron-right' : 'chevron-down'} />
                </Button>
              ),
            })}
      >
        <div hidden={closed} className={cn(closed && 'hidden')}>
          {content}
        </div>
      </Section>
    </div>
  );
}

/**
 * `kn.record-section` in a view (spec p2/34 R4, R9; p2/46 R27): the core decides whether it shows,
 * its columns, whether it is collapsed (the user's `ui.layout.collapsed`) and, in the detail's
 * `tabs` slot, the tab it is. The heading's button sends `toggle`.
 */
export function RecordSectionNode({ model, slots, dispatch }: ViewComponentProps<RenderModelRecordSection>): ReactNode {
  if (model === undefined) {
    return null;
  }
  const content = (
    <SectionTabs.Provider value={null}>
      <div className={sectionGrid(model.columns)}>{slots.children}</div>
    </SectionTabs.Provider>
  );
  if (model.tab !== undefined) {
    return <TabsPanel value={model.tab}>{content}</TabsPanel>;
  }
  const closed = model.collapsed === true;
  if (model.groupTabs !== undefined) {
    // A group of the detail's `tabs` slot: a collapsible section whose child sections are its tabs.
    const title = model.title ?? '';
    return (
      <section hidden={!model.shows} className="min-w-0 rounded-lg border border-border bg-surface">
        <h2>
          <button
            type="button"
            aria-expanded={!closed}
            onClick={() => dispatch('toggle')}
            className="flex w-full items-center justify-between gap-2 px-4 py-3 text-left font-semibold hover:bg-muted"
          >
            {title}
            <Icon name={closed ? 'chevron-right' : 'chevron-down'} />
          </button>
        </h2>
        {closed ? null : (
          <div className="min-w-0 px-4 pb-4">
            <TabList
              wrap
              label={title}
              value={model.groupTab ?? ''}
              onValueChange={(name) => dispatch('groupTab', { name })}
              tabs={model.groupTabs.map((tab) => ({ value: tab.name, label: tab.label }))}
            >
              {slots.children}
            </TabList>
          </div>
        )}
      </section>
    );
  }
  return (
    <div hidden={!model.shows}>
      <Section
        testId="record-section"
        {...(model.title === null ? {} : { title: model.title })}
        {...(model.title === null || model.toggleLabel === undefined
          ? {}
          : {
              actions: (
                <Button
                  variant="ghost"
                  size="icon"
                  aria-expanded={!closed}
                  aria-label={model.toggleLabel}
                  onClick={() => dispatch('toggle')}
                >
                  <Icon name={closed ? 'chevron-right' : 'chevron-down'} />
                </Button>
              ),
            })}
      >
        <div hidden={closed} className={cn(closed && 'hidden')}>
          {content}
        </div>
      </Section>
    </div>
  );
}
