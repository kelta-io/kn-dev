import { describe, expect, it, vi } from 'vitest';
import {
  DEFAULT_POLICY_RULES,
  type DefaultPolicyRules,
  KNOWN_STYLE_HTML,
  registerDefaultPolicy,
} from './trustedTypes.ts';

describe('the Trusted Types default policy', () => {
  it('the default policy passes the listed styles and throws on anything else', () => {
    for (const style of KNOWN_STYLE_HTML) {
      expect(DEFAULT_POLICY_RULES.createHTML(style)).toBe(style);
    }
    expect(() => DEFAULT_POLICY_RULES.createHTML('<img src=x onerror=alert(1)>')).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createHTML(`${KNOWN_STYLE_HTML[0]} `)).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createScript('1')).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createScriptURL('/x.js')).toThrow(TypeError);
  });

  it('registers exactly one policy, named default', () => {
    const createPolicy = vi.fn((_name: string, _rules: DefaultPolicyRules) => ({}));
    registerDefaultPolicy({ createPolicy });
    expect(createPolicy).toHaveBeenCalledOnce();
    expect(createPolicy).toHaveBeenCalledWith('default', DEFAULT_POLICY_RULES);
  });

  it('does nothing in a browser without Trusted Types', () => {
    expect(() => registerDefaultPolicy(undefined)).not.toThrow();
  });
});
