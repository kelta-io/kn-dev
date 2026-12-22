import { Button, Dialog } from '@kn/ui';
import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { DrawerNode } from './drawer/Drawer.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Drawer',
  meta: { components: ['kn.drawer'], nodes: ['kn.drawer'] },
} satisfies StoryDefault;

function Demo({ sheet, size }: { readonly sheet: boolean; readonly size: 'sm' | 'md' | 'lg' }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button onClick={() => setOpen(true)}>Open drawer</Button>
      {open ? (
        <Dialog open presentation="drawer" size={size} sheet={sheet} title="Order 1001" onOpenChange={setOpen}>
          <DrawerNode
            testId="view-node-side"
            nodeId="side"
            props={{}}
            slots={{ children: <p>The drawer holds any blocks.</p>, footer: <Button>Save</Button> }}
            slotIds={{}}
            on={{}}
            dispatch={() => {}}
            pending={false}
          />
        </Dialog>
      ) : null}
    </>
  );
}

export const SidePanel: Story = () => <Demo sheet={false} size="md" />;
export const Wide: Story = () => <Demo sheet={false} size="lg" />;
export const Sheet: Story = () => <Demo sheet size="md" />;
