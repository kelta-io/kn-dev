import { DropdownMenu, Popover as RadixPopover, Tabs as RadixTabs, Tooltip as RadixTooltip } from 'radix-ui';
import { type ComponentPropsWithoutRef, type ReactNode, type Ref, useRef } from 'react';
import { cn } from './cn.ts';
import { Icon } from './Icon.tsx';

// Menus and popovers sit at elevation e2 (kn-dev spec ops/ui-ledger R16).
const floating = 'z-50 rounded-lg border border-border bg-surface p-1 text-fg shadow-e2';

export interface PopoverProps {
  /** The element that opens it (a `Button`). */
  readonly trigger: ReactNode;
  readonly children: ReactNode;
  readonly open?: boolean;
  readonly onOpenChange?: (open: boolean) => void;
  readonly testId?: string | undefined;
  readonly className?: string;
  /**
   * The trigger is only the anchor of a preview someone else opens and closes (kn-dev spec p8/29
   * R12): it does not toggle the popover, and focus stays where it is when the content opens or
   * closes, or moves outside it. The caller handles pointer, focus and `Escape`.
   */
  readonly anchor?: boolean;
  /** The content's accessible name. */
  readonly label?: string | undefined;
  /** Handlers and attributes of the content element (a preview tracks the pointer and focus on it). */
  readonly contentProps?: Omit<ComponentPropsWithoutRef<'div'>, 'className' | 'children'>;
  readonly contentRef?: Ref<HTMLDivElement>;
}

/**
 * Non-modal floating content (Radix Popover). Keyboard: the trigger toggles it; Escape closes
 * and returns focus. ARIA: the trigger has `aria-expanded` and `aria-controls`; the content is
 * a `dialog`. With `anchor` the trigger is only the anchor (see `anchor`).
 */
export function Popover({
  trigger,
  children,
  open,
  onOpenChange,
  testId,
  className,
  anchor = false,
  label,
  contentProps,
  contentRef,
}: PopoverProps): ReactNode {
  return (
    <RadixPopover.Root
      {...(open === undefined ? {} : { open })}
      {...(onOpenChange === undefined ? {} : { onOpenChange })}
    >
      {anchor ? (
        <RadixPopover.Anchor asChild>{trigger}</RadixPopover.Anchor>
      ) : (
        <RadixPopover.Trigger asChild>{trigger}</RadixPopover.Trigger>
      )}
      <RadixPopover.Portal>
        <RadixPopover.Content
          {...contentProps}
          {...(contentRef === undefined ? {} : { ref: contentRef })}
          {...(label === undefined ? {} : { 'aria-label': label })}
          {...(anchor
            ? {
                onOpenAutoFocus: (event: Event) => event.preventDefault(),
                onCloseAutoFocus: (event: Event) => event.preventDefault(),
                onFocusOutside: (event: Event) => event.preventDefault(),
              }
            : {})}
          data-testid={testId}
          sideOffset={4}
          className={cn(floating, 'p-3', className)}
        >
          {children}
        </RadixPopover.Content>
      </RadixPopover.Portal>
    </RadixPopover.Root>
  );
}

export interface MenuItem {
  readonly key: string;
  readonly label: string;
  readonly onSelect: () => void;
  readonly icon?: string;
  readonly testId?: string | undefined;
  readonly tone?: 'danger';
  readonly disabled?: boolean;
  /** A second line under the label, such as why the item is off. */
  readonly hint?: string | undefined;
  /**
   * The action moves focus itself (it opens a cell): it runs once the menu has closed, and focus
   * does not go back to the trigger, which would take it from there.
   */
  readonly movesFocus?: boolean;
}

export interface MenuProps {
  /** The button that opens it; give an icon-only trigger an `aria-label`. */
  readonly trigger: ReactNode;
  readonly items: readonly MenuItem[];
  /** Extra content after the items (a radio group, a label). */
  readonly children?: ReactNode;
  readonly align?: 'start' | 'end';
  readonly testId?: string | undefined;
  /** Tells when it opens and closes: a menu in each row of a long list makes its items only then. */
  readonly onOpenChange?: (open: boolean) => void;
}

/**
 * An action menu (Radix DropdownMenu, the WAI-ARIA menu button pattern). Keyboard: Enter, Space
 * or Down opens it on the first item; arrows move; Enter chooses; Escape closes and returns
 * focus; typing jumps. ARIA: `aria-haspopup="menu"` trigger, `role="menu"`, `role="menuitem"`.
 */
export function Menu({ trigger, items, children, align = 'end', testId, onOpenChange }: MenuProps): ReactNode {
  const afterClose = useRef<(() => void) | null>(null);
  return (
    <DropdownMenu.Root {...(onOpenChange === undefined ? {} : { onOpenChange })}>
      <DropdownMenu.Trigger asChild>{trigger}</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          data-testid={testId}
          align={align}
          sideOffset={4}
          className={cn(floating, 'max-h-[70vh] min-w-44 overflow-y-auto')}
          onCloseAutoFocus={(event) => {
            const run = afterClose.current;
            if (run === null) return;
            afterClose.current = null;
            event.preventDefault();
            run();
          }}
        >
          {items.map((item) => (
            <DropdownMenu.Item
              key={item.key}
              data-testid={item.testId}
              {...(item.disabled === undefined ? {} : { disabled: item.disabled })}
              onSelect={
                item.movesFocus === true
                  ? () => {
                      afterClose.current = item.onSelect;
                    }
                  : item.onSelect
              }
              className={cn(
                'flex cursor-default select-none items-center gap-2 rounded-sm px-2 py-1.5 text-sm outline-none data-[disabled]:opacity-50 data-[highlighted]:bg-accent',
                item.tone === 'danger' ? 'text-danger' : null,
              )}
            >
              {item.icon === undefined ? null : <Icon name={item.icon} />}
              {item.hint === undefined ? (
                item.label
              ) : (
                <span className="flex max-w-72 flex-col">
                  <span>{item.label}</span>
                  <span className="text-muted-fg text-xs">{item.hint}</span>
                </span>
              )}
            </DropdownMenu.Item>
          ))}
          {children}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export const MenuSeparator = (): ReactNode => <DropdownMenu.Separator className="my-1 h-px bg-border" />;
export const MenuLabel = ({ children }: { readonly children: ReactNode }): ReactNode => (
  <DropdownMenu.Label className="px-2 py-1.5 text-muted-fg text-xs">{children}</DropdownMenu.Label>
);

export interface MenuRadioGroupProps {
  readonly value: string;
  readonly onValueChange: (value: string) => void;
  readonly options: readonly { readonly value: string; readonly label: string; readonly testId?: string }[];
}

/** A choice inside a `Menu` (`role="menuitemradio"`, `aria-checked`). */
export function MenuRadioGroup({ value, onValueChange, options }: MenuRadioGroupProps): ReactNode {
  return (
    <DropdownMenu.RadioGroup value={value} onValueChange={onValueChange}>
      {options.map((option) => (
        <DropdownMenu.RadioItem
          key={option.value}
          value={option.value}
          data-testid={option.testId}
          className="flex cursor-default select-none items-center gap-2 rounded-sm py-1.5 pr-2 pl-7 text-sm outline-none data-[highlighted]:bg-accent"
        >
          <DropdownMenu.ItemIndicator className="absolute left-2 inline-flex">
            <Icon name="check" />
          </DropdownMenu.ItemIndicator>
          {option.label}
        </DropdownMenu.RadioItem>
      ))}
    </DropdownMenu.RadioGroup>
  );
}

export interface TabListTab {
  readonly value: string;
  readonly label: string;
  readonly testId?: string;
  /** A count beside the label (kn-dev spec ops/ui-ledger R13); zero stays visible. */
  readonly count?: number;
}

export interface TabListProps {
  readonly wrap?: boolean;
  readonly value: string;
  readonly onValueChange: (value: string) => void;
  readonly tabs: readonly TabListTab[];
  readonly label: string;
  readonly testId?: string | undefined;
  readonly children?: ReactNode;
  /** Links to other pages, drawn after the tabs in the same row (`tabLinkClass`): not tabs. */
  readonly links?: ReactNode;
}

const tabClass =
  '-mb-px inline-flex items-center gap-1.5 whitespace-nowrap border-transparent border-b-2 px-0.5 py-2 font-medium text-muted-fg text-sm transition-colors hover:text-fg';

/** The look of a link in a `TabList`'s `links` (kn-dev spec p8/36 R20). */
export const tabLinkClass = tabClass;

/** A neutral 20 px count pill with tabular figures (kn-dev spec ops/ui-ledger R14). */
export function CountPill({ count }: { readonly count: number }): ReactNode {
  return (
    <span className="tone-neutral inline-flex h-5 min-w-5 items-center justify-center rounded-full px-1.5 font-medium text-xs tabular-nums leading-none">
      {count}
    </span>
  );
}

/**
 * TabList (Radix Tabs), underline tabs (kn-dev spec ops/ui-ledger R13): the active tab is `fg`,
 * semibold, over a 2 px `primary` underline. Keyboard: Left and Right move between tabs and
 * select them; Home and End jump. ARIA: `tablist` (labelled), `tab` with `aria-selected`,
 * `tabpanel`.
 */
export function TabList({ value, onValueChange, tabs, label, testId, children, wrap, links }: TabListProps): ReactNode {
  const row = cn('flex max-w-full gap-4', wrap ? 'flex-wrap' : 'overflow-x-auto');
  const line = 'border-border border-b';
  const list = (
    <RadixTabs.List aria-label={label} className={links === undefined ? cn(row, line) : 'flex gap-4'}>
      {tabs.map((tab) => (
        <RadixTabs.Trigger
          key={tab.value}
          value={tab.value}
          data-testid={tab.testId}
          className={cn(
            tabClass,
            'data-[state=active]:border-primary data-[state=active]:font-semibold data-[state=active]:text-fg',
          )}
        >
          {tab.label}
          {tab.count === undefined ? null : <CountPill count={tab.count} />}
        </RadixTabs.Trigger>
      ))}
    </RadixTabs.List>
  );
  return (
    <RadixTabs.Root value={value} onValueChange={onValueChange} data-testid={testId}>
      {links === undefined ? (
        list
      ) : (
        <div className={cn(row, line)}>
          {list}
          {links}
        </div>
      )}
      {children}
    </RadixTabs.Root>
  );
}

export const TabsPanel = ({ value, children }: { readonly value: string; readonly children: ReactNode }): ReactNode => (
  <RadixTabs.Content value={value} className="mt-3">
    {children}
  </RadixTabs.Content>
);

export interface TooltipProps {
  readonly content: string;
  readonly children: ReactNode;
}

/**
 * A short hint on hover and focus (Radix Tooltip). Never the only label of a control. Keyboard:
 * shown while the trigger has focus; Escape hides it. ARIA: `role="tooltip"`, tied by
 * `aria-describedby`.
 */
export function Tooltip({ content, children }: TooltipProps): ReactNode {
  return (
    <RadixTooltip.Provider delayDuration={300}>
      <RadixTooltip.Root>
        <RadixTooltip.Trigger asChild>{children}</RadixTooltip.Trigger>
        <RadixTooltip.Portal>
          <RadixTooltip.Content sideOffset={4} className="z-50 rounded-md bg-fg px-2 py-1 text-bg text-xs shadow-e2">
            {content}
          </RadixTooltip.Content>
        </RadixTooltip.Portal>
      </RadixTooltip.Root>
    </RadixTooltip.Provider>
  );
}
