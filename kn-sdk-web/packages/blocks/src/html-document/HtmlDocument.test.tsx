import type { RenderModelHtmlDocument } from '@kn/protocol';
import { I18nProvider } from '@kn/ui';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { createViewRegistry, type ViewComponentProps } from '../view-runtime/registry.tsx';
import { CSP_BLOCKED, CSP_IMAGES, frameDocument, frameHeight, loadRemoteImages } from './frame.ts';
import { HtmlDocument, HtmlDocumentNode } from './HtmlDocument.tsx';

afterEach(cleanup);

const HTML = '<p>Hi</p><img alt="a" data-kn-remote-src="https://img.example.com/a.png"><img src="cid:x">';

/** The last model the core gave the node. */
let lastModel: RenderModelHtmlDocument | undefined;

function Recording(props: ViewComponentProps<RenderModelHtmlDocument>): ReactNode {
  lastModel = props.model;
  return <HtmlDocumentNode {...props} />;
}

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.html-document');
  if (entry === undefined) throw new Error('kn.html-document is not compiled');
  return new Map([...base, ['kn.html-document', { ...entry, Component: Recording as never }]]);
}

function frame(testId = 'view-node-doc-document'): HTMLIFrameElement {
  return screen.getByTestId(`${testId}-frame`) as HTMLIFrameElement;
}

describe('kn.html-document (kn-dev spec p4/16 G8)', () => {
  it('sandbox', async () => {
    await renderCoreView({
      definition: { nodes: [component('doc', 'kn.html-document', { content: HTML, height: 2000 })] },
      registry: registry(),
    });
    // The empty sandbox: no token at all, so no script, form, popup or same origin.
    expect(frame().getAttribute('sandbox')).toBe('');
    expect(frame().getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(frame().getAttribute('height')).toBe('2000');
    expect(frame().getAttribute('title')).toBe('Document');
    expect(frameHeight(10)).toBe(120);
    expect(frameHeight('x')).toBe(480);
  });

  it('srcdoc CSP', () => {
    const document = frameDocument(HTML, false);
    // The CSP meta is the first element of the head: the shell's Trusted Types policy needs it there.
    expect(
      document.startsWith(
        `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="${CSP_BLOCKED}">`,
      ),
    ).toBe(true);
    expect(CSP_BLOCKED).toBe(
      "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'",
    );
    expect(document).toContain('<meta name="referrer" content="no-referrer">');
    expect(frameDocument(HTML, true)).toContain(`content="${CSP_IMAGES}"`);
    expect(CSP_IMAGES).toContain('img-src data: https:;');
  });

  it('parked images load through the core, in the web frame document the core agrees with', async () => {
    expect(loadRemoteImages(HTML)).toBe('<p>Hi</p><img alt="a" src="https://img.example.com/a.png"><img src="cid:x">');
    // Only an attribute after whitespace: text that merely contains the name is left alone.
    expect(loadRemoteImages('<p>xdata-kn-remote-src="y"</p>')).toBe('<p>xdata-kn-remote-src="y"</p>');
    const harness = await renderCoreView({
      definition: {
        nodes: [component('doc', 'kn.html-document', { content: HTML, blockedImages: 1, title: 'Message' })],
      },
      registry: registry(),
    });
    expect(frame().getAttribute('title')).toBe('Message');
    expect(frame().getAttribute('srcdoc')).toContain('data-kn-remote-src=');
    expect(frame().getAttribute('srcdoc')).toContain(CSP_BLOCKED);
    expect(frame().getAttribute('srcdoc')).toBe(lastModel?.document);
    expect(screen.getByTestId('view-node-doc-document-remote-images').textContent).toContain(
      '1 remote image is blocked.',
    );
    fireEvent.click(screen.getByTestId('view-node-doc-document-load-images'));
    await harness.settle();
    expect(frame().getAttribute('srcdoc')).not.toContain('data-kn-remote-src=');
    expect(frame().getAttribute('srcdoc')).toContain(CSP_IMAGES);
    expect(screen.queryByTestId('view-node-doc-document-load-images')).toBeNull();
    // The frame's document is the web's own; the core's model builds the same one (p2/46 R44).
    expect(lastModel?.imagesLoaded).toBe(true);
    expect(frame().getAttribute('srcdoc')).toBe(lastModel?.document);
    expect(harness.server.requests.filter((request) => request.method !== 'GET')).toEqual([]);
  });

  it('a document with nothing blocked shows no Load images', async () => {
    await renderCoreView({
      definition: { nodes: [component('doc', 'kn.html-document', { content: '<p>x</p>' })] },
      registry: registry(),
    });
    expect(screen.queryByTestId('view-node-doc-document-remote-images')).toBeNull();
  });

  it('standalone, keeps its own Load images choice', () => {
    render(
      <I18nProvider messages={MESSAGES}>
        <HtmlDocument content={HTML} blockedImages={1} />
      </I18nProvider>,
    );
    expect(frame('html-document').getAttribute('srcdoc')).toContain(CSP_BLOCKED);
    fireEvent.click(screen.getByTestId('html-document-load-images'));
    expect(frame('html-document').getAttribute('srcdoc')).toContain(CSP_IMAGES);
  });
});
