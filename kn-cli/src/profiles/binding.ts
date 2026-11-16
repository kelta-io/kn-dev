/**
 * Which profile a sign-in writes (spec p5/19 R6, C7). A profile is bound to one base URL.
 *
 * - With `--profile` (or `KN_PROFILE`): that profile; an existing one bound to another base URL is
 *   refused.
 * - Without: the active profile when it is bound to the same base URL; an active profile bound to
 *   another refuses `PROFILE_TENANT_MISMATCH` (exit 2) and changes nothing; with no active
 *   profile, one named after the slug, which becomes the default.
 */
import type { BaseUrl } from '../config/baseUrl.ts';
import { type Config, checkProfileName, type Profile } from '../config/store.ts';
import { CliError } from '../errors.ts';

export interface Binding {
  name: string;
  existing: Profile | null;
  makeDefault: boolean;
}

function mismatch(name: string, profile: Profile, base: BaseUrl): CliError {
  return new CliError(
    'PROFILE_TENANT_MISMATCH',
    `the profile ${name} is bound to ${profile.baseUrl}, not ${base.value}; pass --profile <new name> to sign in to another tenant`,
  );
}

export function bindProfile(config: Config, explicitName: string | undefined, base: BaseUrl): Binding {
  if (explicitName !== undefined) {
    const name = checkProfileName(explicitName);
    const existing = config.profiles[name] ?? null;
    if (existing !== null && existing.baseUrl !== base.value) throw mismatch(name, existing, base);
    return { name, existing, makeDefault: config.defaultProfile === null };
  }
  const active = config.defaultProfile;
  if (active !== null) {
    const profile = config.profiles[active];
    if (profile !== undefined) {
      if (profile.baseUrl !== base.value) throw mismatch(active, profile, base);
      return { name: active, existing: profile, makeDefault: false };
    }
  }
  const name = checkProfileName(base.slug);
  const existing = config.profiles[name] ?? null;
  if (existing !== null && existing.baseUrl !== base.value) throw mismatch(name, existing, base);
  return { name, existing, makeDefault: true };
}
