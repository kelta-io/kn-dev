// Types of `module-scope.mjs`, for `vite.config.ts`.
import type { Plugin } from 'vite';

export const MODULE_SCOPE: '/ui/modules/';
export const REFUSED_ENTRY: 'shared-module-refused';
export const REFUSED_CODE: string;
export function moduleFacadeName(specifier: string): string;
export function moduleFacadeCode(specifier: string, names: readonly string[]): string;
export function withModuleScope(
  map: { readonly imports?: Readonly<Record<string, string>> },
  facades: Readonly<Record<string, string>>,
  refused: string,
): { imports: Record<string, string>; scopes: Record<string, Record<string, string>> };
export function knModuleScope(options: {
  readonly surfaceFile: string;
  readonly hashesInclude: string;
  readonly buildInfo: string;
}): Plugin;
