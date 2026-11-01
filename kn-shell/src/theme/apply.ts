// A theme is data (spec p1/11 → Theming → Tenant data later; C14): a token map applied through
// CSSOM (`style.setProperty` on `<html>`, allowed by the CSP), never a style element. Phase 1's
// only theme is the built-in default, which `@kn/ui`'s stylesheet already holds, so the shell
// applies nothing at boot; Phase 2's `ui-themes` rows feed this function.
import { applyTokens, COLOR_TOKENS, type TokenMap, tokenVar } from '@kn/ui';

/** Applies `map` over the built-in tokens; `null` returns to them. */
export function applyTheme(map: Partial<TokenMap> | null, root: HTMLElement = document.documentElement): void {
  for (const token of COLOR_TOKENS) {
    root.style.removeProperty(tokenVar(token));
  }
  if (map !== null) {
    applyTokens(map, root);
  }
}
