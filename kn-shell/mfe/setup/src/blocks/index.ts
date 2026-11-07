// The view builder's blocks (spec p2/35): one entry, so the setup bundle loads them as one lazy
// chunk on the builder's routes only (R22).
import { Canvas } from './builder/Canvas.tsx';
import { Diagnostics } from './builder/Diagnostics.tsx';
import { Inspector } from './builder/Inspector.tsx';
import { NewView } from './builder/NewView.tsx';
import { Palette } from './builder/Palette.tsx';
import { ViewBuilder } from './builder/ViewBuilder.tsx';
import { defineBlock } from './define.ts';

export const viewBuilderBlock = defineBlock('kn.view-builder', ViewBuilder);
export const builderPaletteBlock = defineBlock('kn.builder-palette', Palette);
export const builderCanvasBlock = defineBlock('kn.builder-canvas', Canvas);
export const builderInspectorBlock = defineBlock('kn.builder-inspector', Inspector);
export const builderDiagnosticsBlock = defineBlock('kn.builder-diagnostics', Diagnostics);
export const viewNewBlock = defineBlock('kn.view-new', NewView);
