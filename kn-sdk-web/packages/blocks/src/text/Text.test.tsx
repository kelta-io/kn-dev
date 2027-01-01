import { cleanup, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';

afterEach(cleanup);

const text = (value: string, ...marks: string[]) =>
  marks.length === 0 ? { type: 'text', text: value } : { type: 'text', text: value, marks };

const DOCUMENT = {
  type: 'doc',
  version: 1,
  children: [
    { type: 'heading', level: 1, children: [text('What this shows')] },
    { type: 'paragraph', children: [text('Closed deals, '), text('this year', 'bold')] },
    {
      type: 'list',
      ordered: false,
      items: [{ children: [{ type: 'paragraph', children: [text('Won')] }] }],
    },
    {
      type: 'paragraph',
      children: [{ type: 'link', href: 'https://example.com/terms', children: [text('Terms')] }],
    },
  ],
};

describe('kn.text (kn-dev spec p11/04 R33)', () => {
  it('draws headings, paragraphs, lists, marks and links', async () => {
    await renderCoreView({ definition: { nodes: [component('words', 'kn.text', { content: DOCUMENT })] } });
    expect(screen.getByRole('heading', { level: 3, name: 'What this shows' })).toBeTruthy();
    expect(screen.getByText('this year').className).toContain('font-semibold');
    expect(screen.getByRole('listitem').textContent).toBe('Won');
    const link = screen.getByRole('link', { name: 'Terms' });
    expect(link.getAttribute('href')).toBe('https://example.com/terms');
    expect(link.getAttribute('rel')).toBe('noopener noreferrer');
  });
});
