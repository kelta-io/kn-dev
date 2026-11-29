/**
 * The web host's side of the effects (kn-dev spec p2/46 R16, R43, R44, R60; a security path):
 * which effect reaches which host capability. The core has already applied the URL policy (R44);
 * the host repeats the checks it owns where the effect happens: an `http` path stays
 * workspace-relative under `/api/` or `/modules/`, an `openExternal` URL is `http`, `https`,
 * `mailto` or `tel`. Credentials are the host's (R43): no effect carries one.
 */
import type { AnswerResult, CoreEffect, HttpEffect } from '../types.ts';

/** What a web host provides. Every member is the host's own implementation. */
export interface Host {
  /** Sends a request to `/{slug}` + `effect.path` on the host's origin; resolves its answer. */
  http(effect: HttpEffect, signal: AbortSignal): Promise<AnswerResult>;
  navigate(route: string, params: Readonly<Record<string, string>>, replace: boolean): void;
  openExternal(url: string, newTab: boolean, replace: boolean): void;
  toast(severity: string, text: string): void;
  /** Asks the user; resolves true for yes. Rejects when `signal` aborts. */
  confirm(prompt: unknown, signal: AbortSignal): Promise<boolean>;
  realtimeSend(frame: unknown): void;
  signedOut(): void;
}

const SAFE_PATH = /^\/(?:api|modules)\/[^?#\\\s]*$/;

/** Whether the host sends `path`: the core's rule again, before `fetch`. */
export function pathAllowed(path: string): boolean {
  if (!SAFE_PATH.test(path) || path.startsWith('//')) return false;
  const lower = path.toLowerCase();
  if (lower.includes('%2f') || lower.includes('%5c')) return false;
  return path.split('/').every((segment) => {
    const decoded = segment.toLowerCase().replaceAll('%2e', '.');
    return decoded !== '.' && decoded !== '..';
  });
}

/** Whether `openExternal` may open `url`. */
export function externalAllowed(url: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  switch (parsed.protocol) {
    case 'http:':
    case 'https:':
      return parsed.hostname !== '' && parsed.username === '' && parsed.password === '';
    case 'mailto:':
    case 'tel:':
      return parsed.pathname !== '';
    default:
      return false;
  }
}

/** One effect that answers later: what the driver awaits. */
export interface Pending {
  readonly id: string;
  readonly answer: Promise<AnswerResult>;
}

/**
 * Carries out one effect that is not the driver's own (`timer` and `cancel` are). Answers a
 * `Pending` for an effect that answers, `null` otherwise; an effect it does not know is dropped.
 */
export function execute(host: Host, effect: CoreEffect, signal: AbortSignal): Pending | null {
  switch (effect.kind) {
    case 'http': {
      const http = effect as HttpEffect;
      const answer = pathAllowed(http.path)
        ? host.http(http, signal).catch((): AnswerResult => ({ failure: signal.aborted ? 'cancelled' : 'network' }))
        : Promise.resolve<AnswerResult>({ failure: 'network' });
      return { id: http.id, answer };
    }
    case 'confirm': {
      const confirm = effect as { readonly id: string; readonly prompt: unknown };
      const answer = host
        .confirm(confirm.prompt, signal)
        .then((confirmed): AnswerResult => ({ confirmed }))
        .catch((): AnswerResult => ({ confirmed: false }));
      return { id: confirm.id, answer };
    }
    case 'navigate': {
      const go = effect as { route: string; params: Record<string, string>; replace: boolean };
      host.navigate(go.route, go.params, go.replace);
      return null;
    }
    case 'openExternal': {
      const open = effect as { url: string; newTab: boolean; replace: boolean };
      if (externalAllowed(open.url)) host.openExternal(open.url, open.newTab, open.replace);
      return null;
    }
    case 'toast': {
      const toast = effect as { severity: string; text: string };
      host.toast(toast.severity, toast.text);
      return null;
    }
    case 'realtime.send':
      host.realtimeSend((effect as { frame: unknown }).frame);
      return null;
    case 'signedOut':
      host.signedOut();
      return null;
    default:
      return null;
  }
}
