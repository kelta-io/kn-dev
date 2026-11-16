// The setup chrome's blocks (kn-dev spec p2/41): one entry, so the setup host loads them as one lazy
// chunk when the chrome view first mounts them.
import { defineBlock } from '../blocks/define.ts';
import {
  SetupBrand,
  SetupBreadcrumb,
  SetupCommandPalette,
  SetupFrame,
  SetupMenu,
  SetupPageOutlet,
  SetupShellSlot,
  SetupUserMenu,
} from './blocks.tsx';

export const setupFrameBlock = defineBlock('kn.setup-frame', SetupFrame);
export const brandBlock = defineBlock('kn.brand', SetupBrand);
export const breadcrumbBlock = defineBlock('kn.setup-breadcrumb', SetupBreadcrumb);
export const shellSlotBlock = defineBlock('kn.shell-slot', SetupShellSlot);
export const userMenuBlock = defineBlock('kn.user-menu', SetupUserMenu);
export const menuBlock = defineBlock('kn.setup-menu', SetupMenu);
export const commandPaletteBlock = defineBlock('kn.command-palette', SetupCommandPalette);
export const outletBlock = defineBlock('kn.outlet', SetupPageOutlet);
