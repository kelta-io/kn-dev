import { Button, cn, Icon, Section, TabsPanel, useT } from '@kn/ui';
import { type ReactNode, useContext, useLayoutEffect, useState } from 'react';
import { useBlocks } from './context.tsx';
import { useUserPrefs } from './prefs.ts';
import { RecordContext, RecordFormContext, SectionTabs, sectionGrid } from './record-page.tsx';
import { type SectionChild, type SectionContext, sectionContent } from './section-content.ts';

export interface RecordSectionProps {
  readonly title?: string | undefined;
  /** 1 to 4; a phone shows one. */
  readonly columns?: number | undefined;
  /** The state until the user changes it. */
  readonly collapsed?: boolean | undefined;
  readonly children?: ReactNode;
  /** The tab's name in `kn.record-detail`'s `tabs` slot: the view node's id. */
  readonly name?: string | undefined;
  /**
   * `<view>/<node>`: the user's collapse state is kept under it in `ui.layout.collapsed`
   * (kn-dev spec ops/ui-portability R20). Without it, nothing is kept.
   */
  readonly prefKey?: string | undefined;
  /**
   * The children as data, from the view runtime (R18): the section shows only when one of them
   * shows. Without it (a section in code) the children are taken to show.
   */
  readonly contents?: readonly SectionChild[] | undefined;
  readonly testId?: string | undefined;
}

/** What decides whether a section's children show: the record blocks around it. */
export function useSectionContext(): SectionContext {
  const { permissions } = useBlocks();
  const record = useContext(RecordContext);
  const form = useContext(RecordFormContext);
  return {
    permissions,
    detail:
      record === null
        ? null
        : {
            collection: record.schema.name,
            defined: record.schema.fields.map((field) => field.name),
            served: record.fields.map((field) => field.name),
          },
    form:
      form === null
        ? null
        : {
            collection: form.schema.name,
            defined: form.schema.fields.map((field) => field.name),
            served: form.visible.map((field) => field.name),
            editable: form.editable.map((field) => field.name),
            creating: form.record === null,
          },
  };
}

/**
 * A titled part of a record page (spec p2/34 R5): a grid of `columns` for its children, under a
 * heading that collapses it. It shows nothing when no child shows, so a section of fields the
 * caller may not read leaves no empty heading; that is decided from data (`sectionContent`), never
 * from what rendered. In `kn.record-detail`'s `tabs` slot it is a tab.
 */
export function RecordSection({
  title,
  columns = 2,
  collapsed = false,
  children,
  name,
  prefKey,
  contents,
  testId = 'record-section',
}: RecordSectionProps): ReactNode {
  const t = useT();
  const register = useContext(SectionTabs);
  const tabName = register === null ? undefined : name;
  const context = useSectionContext();
  const shown = contents === undefined || sectionContent({ children: contents }, context);
  const prefs = useUserPrefs();
  const [closed, setClosed] = useState(
    () => (prefKey === undefined ? undefined : prefs.collapsed(prefKey)) ?? collapsed,
  );

  useLayoutEffect(() => {
    if (register !== null && tabName !== undefined) {
      return register({ name: tabName, label: title ?? tabName });
    }
  }, [register, tabName, title]);

  const content = (
    <SectionTabs.Provider value={null}>
      <div className={sectionGrid(columns)}>{children}</div>
    </SectionTabs.Provider>
  );
  if (tabName !== undefined) {
    return <TabsPanel value={tabName}>{content}</TabsPanel>;
  }

  function toggle(): void {
    if (prefKey !== undefined) {
      prefs.setCollapsed(prefKey, !closed);
    }
    setClosed(!closed);
  }

  return (
    <div hidden={!shown}>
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
                  onClick={toggle}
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
