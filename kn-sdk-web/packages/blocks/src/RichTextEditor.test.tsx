// The rich-text editor (kn-dev spec ops/ui-portability R32): its value and its saves are
// rich-text.v1 documents, and a paste with HTML goes through the TS mirror of the importer.
import { act, screen, waitFor } from '@testing-library/react';
import { $getRoot, $getSelection, type LexicalEditor, PASTE_COMMAND } from 'lexical';
import { describe, expect, it, vi } from 'vitest';
import { RichTextEditor } from './RichTextEditor.tsx';
import type { RichTextDocument } from './richText.ts';
import { renderBlock } from './testing/render.tsx';

const DOCUMENT: RichTextDocument = {
  type: 'doc',
  version: 1,
  children: [
    { type: 'heading', level: 2, children: [{ type: 'text', text: 'Notes' }] },
    {
      type: 'paragraph',
      children: [
        { type: 'text', text: 'Call ' },
        { type: 'text', text: 'before', marks: ['bold', 'italic'] },
        { type: 'break' },
        { type: 'link', href: 'tel:+15550100', children: [{ type: 'text', text: 'office' }] },
      ],
    },
    {
      type: 'quote',
      children: [
        { type: 'paragraph', children: [{ type: 'text', text: 'one' }] },
        { type: 'paragraph', children: [{ type: 'text', text: 'two' }] },
      ],
    },
    {
      type: 'list',
      ordered: true,
      items: [
        {
          children: [
            { type: 'paragraph', children: [{ type: 'text', text: 'first' }] },
            {
              type: 'list',
              ordered: false,
              items: [{ children: [{ type: 'paragraph', children: [{ type: 'text', text: 'inner' }] }] }],
            },
          ],
        },
        { children: [{ type: 'paragraph', children: [{ type: 'text', text: 'second', marks: ['strike'] }] }] },
      ],
    },
  ],
};

async function mount(value: RichTextDocument, onChange: (document: RichTextDocument) => void) {
  renderBlock(
    <RichTextEditor
      aria={{ id: 'c-about' }}
      value={value}
      onChange={onChange}
      onBlur={undefined}
      disabled={false}
      testId="field-about"
    />,
  );
  const root = await screen.findByTestId('field-about');
  const lexical = (root as HTMLElement & { __lexicalEditor?: LexicalEditor }).__lexicalEditor;
  if (lexical === undefined) {
    throw new Error('no Lexical editor on the root');
  }
  return { root, lexical };
}

describe('RichTextEditor', () => {
  it('saves a document, never HTML', async () => {
    const changes = vi.fn<(document: RichTextDocument) => void>();
    const { root, lexical } = await mount(DOCUMENT, changes);
    await waitFor(() => expect(root).toHaveTextContent('Notes'));
    expect(root.querySelector('h2')).toHaveTextContent('Notes');
    expect(root.querySelector('a')).toHaveAttribute('href', 'tel:+15550100');
    // Its own import is not an edit.
    expect(changes).not.toHaveBeenCalled();
    await act(async () => {
      lexical.update(() => {
        $getRoot().selectEnd();
        $getSelection()?.insertText('!');
      });
    });
    await waitFor(() => expect(changes).toHaveBeenCalled());
    const saved = changes.mock.lastCall?.[0];
    expect(typeof saved).toBe('object');
    // The document maps back as it came in, with the one edit.
    const list = DOCUMENT.children[3];
    if (list?.type !== 'list') {
      throw new Error('fixture');
    }
    expect(saved).toEqual({
      ...DOCUMENT,
      children: [
        ...DOCUMENT.children.slice(0, 3),
        {
          ...list,
          items: [
            list.items[0],
            {
              children: [
                {
                  type: 'paragraph',
                  children: [
                    { type: 'text', text: 'second', marks: ['strike'] },
                    { type: 'text', text: '!' },
                  ],
                },
              ],
            },
          ],
        },
      ],
    });
    expect(JSON.stringify(saved)).not.toContain('<');
  });

  it('paste imports HTML through the mirror', async () => {
    const changes = vi.fn<(document: RichTextDocument) => void>();
    const { lexical } = await mount({ type: 'doc', version: 1, children: [] }, changes);
    await act(async () => {
      lexical.update(() => {
        $getRoot().selectEnd();
      });
    });
    const html = '<p>Hi <b>there</b><script>alert(1)</script> <a href="JavaScript:alert(1)">x</a></p>';
    const event = Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: (type: string) => (type === 'text/html' ? html : 'Hi there x') },
    }) as unknown as ClipboardEvent;
    let handled = false;
    await act(async () => {
      lexical.update(() => {
        handled = lexical.dispatchCommand(PASTE_COMMAND, event);
      });
    });
    expect(handled).toBe(true);
    expect(event.defaultPrevented).toBe(true);
    await waitFor(() => expect(changes).toHaveBeenCalled());
    // The script's text is dropped and the unsafe link keeps only its text, as importHtml does.
    expect(changes.mock.lastCall?.[0]).toEqual({
      type: 'doc',
      version: 1,
      children: [
        {
          type: 'paragraph',
          children: [
            { type: 'text', text: 'Hi ' },
            { type: 'text', text: 'there', marks: ['bold'] },
            { type: 'text', text: ' x' },
          ],
        },
      ],
    });
    // Plain text alone is left to the editor.
    const plain = Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: (type: string) => (type === 'text/plain' ? 'plain' : '') },
    }) as unknown as ClipboardEvent;
    await act(async () => {
      lexical.update(() => {
        lexical.dispatchCommand(PASTE_COMMAND, plain);
      });
    });
    expect(plain.defaultPrevented).toBe(false);
  });
});
