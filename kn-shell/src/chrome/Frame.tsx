// The one frame of the app, the portal and setup (kn-dev spec p8/36 R1–R6, R9, R11, R13). From
// 1024 px: a sidebar at the inline start, which the user can collapse to a rail, and the page beside
// it. Below that, and at every width for a page that asks for the whole width (the flow designer,
// the layout editor): a top bar whose menu button opens the same sidebar as a modal panel. Only one
// of the two is mounted, so each part (the search shortcut, the user menu) exists once. The page
// keeps its place in the tree when the layout changes, so it never remounts.
import type { UiMenuItems } from '@kn/sdk';
import type { FrameProps, MenuArea, MenuItemsProps } from '@kn/shell-api/setup';
import { Button, Dialog, Icon, useT } from '@kn/ui';
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useLocation } from 'react-router';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { BarMenu } from './BarMenu.tsx';
import { FrameContext, type FramePlace, type FrameValue, useFrame } from './framePlace.ts';
import { useCompactWindow, useFrameState } from './frameState.tsx';
import { MenuItems } from './MenuItems.tsx';
import { Brand, SkipLinks } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const NAVIGATION_ID = 'main-navigation';

/** Asks the frame for the whole width while the calling page is mounted (R13). */
export function useFullPage(): void {
  const hold = useFrame()?.holdFullPage;
  useLayoutEffect(() => hold?.(), [hold]);
}

/** The menu of a frame's sidebar: the navigation landmark, the one part that scrolls (R2). */
export function FrameMenu(props: Omit<MenuItemsProps, 'layout'>): ReactNode {
  const t = useT();
  const frame = useFrame();
  // In the panel the top bar's landmark holds the id: the skip link leads to the menu button.
  const id = frame?.place === 'panel' ? undefined : NAVIGATION_ID;
  return (
    <nav id={id} tabIndex={-1} aria-label={frame?.label ?? t('shell.nav.objects')} className="kn-sidebar-menu">
      <MenuItems {...props} layout="sidebar" />
    </nav>
  );
}

function TopBar({
  area,
  label,
  items,
  menu,
}: {
  readonly area: MenuArea;
  readonly label: string;
  readonly items: UiMenuItems;
  /** The menu button; null for a frame with no sidebar. */
  readonly menu: ReactNode;
}): ReactNode {
  return (
    <header className="kn-frame-bar">
      {menu === null ? null : (
        <nav id={NAVIGATION_ID} tabIndex={-1} aria-label={label}>
          {menu}
        </nav>
      )}
      <Brand />
      <div className="min-w-0 flex-1" />
      <CommandPalette items={items} />
      <BarMenu area={area} />
      <UserMenu area={area} />
    </header>
  );
}

export function Frame({ area, label, items, sidebar, header, testId, children }: FrameProps): ReactNode {
  const t = useT();
  const { collapsed, setCollapsed } = useFrameState();
  const [fullPages, setFullPages] = useState(0);
  const compact = useCompactWindow() || fullPages > 0;
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const hasSidebar = sidebar !== undefined && sidebar !== null;
  const close = useCallback(() => setOpen(false), []);
  const holdFullPage = useCallback(() => {
    setFullPages((count) => count + 1);
    return () => setFullPages((count) => count - 1);
  }, []);
  // Any way to another page closes the panel, a New choice or "Back to app" included.
  const { pathname, search } = useLocation();
  // biome-ignore lint/correctness/useExhaustiveDependencies: closes when the page changes.
  useEffect(close, [close, pathname, search, compact]);

  const at = useMemo(() => {
    const value = (place: FramePlace): FrameValue => ({
      place,
      covered: compact && place !== 'bar',
      label,
      close,
      holdFullPage,
    });
    return {
      sidebar: value(collapsed ? 'rail' : 'sidebar'),
      panel: value('panel'),
      bar: value('bar'),
      header: value('header'),
    };
  }, [collapsed, compact, label, close, holdFullPage]);

  return (
    <div
      data-testid={testId}
      data-nav={!hasSidebar && !compact ? 'none' : compact ? 'bar' : collapsed ? 'rail' : 'sidebar'}
      className="kn-frame"
    >
      <SkipLinks navigation={hasSidebar} />
      {compact ? (
        <FrameContext.Provider value={at.bar}>
          <TopBar
            area={area}
            label={label}
            items={items}
            menu={
              hasSidebar ? (
                <Button
                  ref={button}
                  variant="ghost"
                  size="icon"
                  testId="nav-menu-button"
                  aria-label={t('shell.nav.menu')}
                  aria-haspopup="dialog"
                  aria-expanded={open}
                  onClick={() => {
                    // Safari does not focus a pressed button, and the panel returns focus to it.
                    button.current?.focus();
                    setOpen(true);
                  }}
                >
                  <Icon name="menu" />
                </Button>
              ) : null
            }
          />
        </FrameContext.Provider>
      ) : hasSidebar ? (
        <FrameContext.Provider value={at.sidebar}>
          <header className="kn-sidebar" data-testid="nav-sidebar">
            <div className="kn-sidebar-body">{sidebar}</div>
            <Button
              variant="secondary"
              size="icon"
              className="kn-sidebar-toggle"
              testId="nav-collapse"
              aria-label={t(collapsed ? 'shell.nav.expand' : 'shell.nav.collapse')}
              onClick={() => setCollapsed(!collapsed)}
            >
              <Icon name={collapsed ? 'chevron-right' : 'chevron-left'} />
            </Button>
          </header>
        </FrameContext.Provider>
      ) : null}
      <FrameContext.Provider value={at.header}>
        <div className="kn-frame-page">
          {header === undefined || header === null ? null : <div className="kn-frame-header">{header}</div>}
          {children}
        </div>
      </FrameContext.Provider>
      {compact && open ? (
        <FrameContext.Provider value={at.panel}>
          <Dialog
            open
            onOpenChange={setOpen}
            title={t('shell.nav.menu')}
            presentation="drawer"
            testId="nav-panel"
            className="kn-sidebar-panel start-0 end-auto w-[min(18rem,85vw)] border-s-0 border-e bg-bg"
          >
            <div className="kn-sidebar-body">{sidebar}</div>
          </Dialog>
        </FrameContext.Provider>
      ) : null}
    </div>
  );
}
