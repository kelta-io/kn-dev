import type { Story, StoryDefault } from '@ladle/react';
import { CHROME_ICON_NAMES, Icon } from './Icon.tsx';
import { TONES } from './tokens.ts';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'ui/Icon',
  meta: { components: ['kn.icon'] },
} satisfies StoryDefault;

/** The chrome set: static imports, drawn at once (kn-dev spec p8/14 R7). */
export const ChromeSet: Story = () => (
  <ul className="m-0 grid list-none grid-cols-6 gap-3 p-4 text-fg">
    {CHROME_ICON_NAMES.map((name) => (
      <li key={name} className="flex flex-col items-center gap-1 text-xs">
        <Icon name={name} className="size-5" />
        {name}
      </li>
    ))}
  </ul>
);

/** Names outside the chrome set load their own module on first use; an alias draws its target. */
export const LoadedOnUse: Story = () => (
  <ul className="m-0 grid list-none grid-cols-6 gap-3 p-4 text-fg">
    {['rocket', 'sailboat', 'gauge', 'workflow', 'activity', 'alert-circle'].map((name) => (
      <li key={name} className="flex flex-col items-center gap-1 text-xs">
        <Icon name={name} className="size-5" />
        {name}
      </li>
    ))}
  </ul>
);

export const TonesAndSizes: Story = () => (
  <div className="flex flex-col gap-3 p-4 text-fg">
    <div className="flex items-center gap-3">
      {TONES.map((tone) => (
        <Icon key={tone} name="circle-alert" tone={tone} label={tone} />
      ))}
    </div>
    <div className="flex items-center gap-3">
      <Icon name="star" size="sm" label="Small" />
      <Icon name="star" size="md" label="Medium" />
      <Icon name="star" size="lg" label="Large" />
    </div>
  </div>
);

export const Labelled: Story = () => (
  <div className="p-4 text-fg">
    <Icon name="lock" label="Locked" />
  </div>
);

export const UnknownName: Story = () => (
  <div className="p-4 text-fg">
    <Icon name="not-in-the-set" label="Default icon" />
  </div>
);
