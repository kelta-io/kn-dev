// `kn.setup-tabs` (spec p2/33 R32): a screen of tabs in a setup view. A view's slot renders as one
// list, so each tab has its own slot: `tab1` is the first tab's panel, and so on.
// 1.1.0 (kn-dev spec p8/43 R22): the open tab is `?tab=<value>`, as a record page's is, so a reload
// and Back return to it. No value, or one the view lacks, opens the first tab.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { TabList, TabsPanel } from '@kn/ui';
import type { ReactNode } from 'react';
import { useSearchParams } from 'react-router';

interface Tab {
  readonly label: string;
  readonly value: string;
}

const TAB = 'tab';

export function SetupTabs({ props, slots }: ViewComponentProps): ReactNode {
  const tabs = (props.tabs ?? []) as readonly Tab[];
  const [search, setSearch] = useSearchParams();
  const named = search.get(TAB);
  const value = (tabs.find((tab) => tab.value === named) ?? tabs[0])?.value ?? '';
  return (
    <TabList
      label={String(props.label ?? '')}
      tabs={tabs}
      value={value}
      onValueChange={(next) =>
        setSearch(
          (current) => {
            current.set(TAB, next);
            return current;
          },
          { replace: true },
        )
      }
    >
      {tabs.map((tab, index) => (
        <TabsPanel key={tab.value} value={tab.value}>
          {slots[`tab${index + 1}`]}
        </TabsPanel>
      ))}
    </TabList>
  );
}
