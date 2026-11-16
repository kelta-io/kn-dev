import { describe, expect, it } from 'vitest';
import { isSlug, parseLocation, shellPaths } from './tenant.ts';

describe('where the browser is', () => {
  it('the slug is the first path segment', () => {
    expect(parseLocation('/acme-co/app/home')).toEqual({ kind: 'page', slug: 'acme-co', path: '/acme-co/app/home' });
    expect(parseLocation('/acme-co/app/o/projects', '?page=2')).toEqual({
      kind: 'page',
      slug: 'acme-co',
      path: '/acme-co/app/o/projects?page=2',
    });
    expect(parseLocation('/acme-co')).toEqual({ kind: 'page', slug: 'acme-co', path: '/acme-co' });
  });

  it('the bare origin is the chooser', () => {
    expect(parseLocation('/')).toEqual({ kind: 'chooser' });
    expect(parseLocation('')).toEqual({ kind: 'chooser' });
  });

  it('login and the callback are the shell pages under the slug', () => {
    expect(parseLocation('/acme-co/login')).toEqual({ kind: 'login', slug: 'acme-co' });
    expect(parseLocation('/acme-co/auth/callback')).toEqual({ kind: 'callback', slug: 'acme-co' });
    expect(parseLocation('/acme-co/auth/other').kind).toBe('page');
  });

  it('a first segment outside the slug pattern is no workspace', () => {
    for (const path of ['/Acme', '/ab', '/-ab', '/ab-', '/a_b', `/${'a'.repeat(64)}`]) {
      expect(parseLocation(path)).toEqual({ kind: 'not-a-workspace' });
    }
    expect(isSlug('abc')).toBe(true);
    expect(isSlug(`a${'b'.repeat(62)}`)).toBe(true);
  });

  it('builds the fixed shell paths', () => {
    expect(shellPaths.chooser()).toBe('/');
    expect(shellPaths.login('acme-co')).toBe('/acme-co/login');
    expect(shellPaths.login('acme-co', { error: 'access_denied' })).toBe('/acme-co/login?error=access_denied');
    expect(shellPaths.login('acme-co', { loggedOut: true })).toBe('/acme-co/login?logged_out=true');
    expect(shellPaths.callback('acme-co')).toBe('/acme-co/auth/callback');
    expect(shellPaths.app('acme-co')).toBe('/acme-co/app');
  });
});
