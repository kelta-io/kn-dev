import { describe, expect, it } from 'vitest';
import { nextSearch } from './address.ts';

describe('the query an effect of the core leaves', () => {
  it('a report replaces every parameter of its own and keeps the rest', () => {
    expect(nextSearch('?p.stage=open&p.period=this-month&tab=x', { 'p.stage': 'won' }, 'parameters')).toBe(
      '?tab=x&p.stage=won',
    );
    expect(nextSearch('?p.stage=open', {}, 'parameters')).toBe('');
  });

  it('a list keeps a report’s parameters, and a drawer keeps both', () => {
    expect(nextSearch('?p.stage=open&sort=name', { sort: 'size' }, undefined)).toBe('?p.stage=open&sort=size');
    expect(nextSearch('?p.stage=open&sort=name&panel=a', { panel: 'b' }, 'push')).toBe(
      '?p.stage=open&sort=name&panel=b',
    );
  });
});
