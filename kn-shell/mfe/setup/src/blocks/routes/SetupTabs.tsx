// `kn.setup-tabs` (spec p2/33 R32): a screen of tabs in a setup view. A view's slot renders as one
// list, so each tab has its own slot: `tab1` is the first tab's panel, and so on.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { TabList, TabsPanel } from '@kn/ui';
import { type ReactNode, useState } from 'react';

interface Tab {
  readonly label: string;
  readonly value: string;
}

export function SetupTabs({ props, slots }: ViewComponentProps): ReactNode {
  const tabs = (props.tabs ?? []) as readonly Tab[];
  const [value, setValue] = useState(tabs[0]?.value ?? '');
  return (
    <TabList label={String(props.label ?? '')} tabs={tabs} value={value} onValueChange={setValue}>
      {tabs.map((tab, index) => (
        <TabsPanel key={tab.value} value={tab.value}>
          {slots[`tab${index + 1}`]}
        </TabsPanel>
      ))}
    </TabList>
  );
}
