import { I18nProvider } from '@kn/ui';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { CSP_BLOCKED, CSP_IMAGES, frameDocument, frameHeight, loadRemoteImages } from './frame.ts';
import { HtmlDocument } from './HtmlDocument.tsx';

afterEach(cleanup);

const HTML = '<p>Hi</p><img alt="a" data-kn-remote-src="https://img.example.com/a.png"><img src="cid:x">';

function frame(): HTMLIFrameElement {
  return screen.getByTestId('html-document-frame') as HTMLIFrameElement;
}

describe('kn.html-document (kn-dev spec p4/16 G8)', () => {
  it('sandbox', () => {
    render(
      <I18nProvider messages={MESSAGES}>
        <HtmlDocument content={HTML} height={50_000} />
      </I18nProvider>,
    );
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

  it('parked images', () => {
    expect(loadRemoteImages(HTML)).toBe('<p>Hi</p><img alt="a" src="https://img.example.com/a.png"><img src="cid:x">');
    // Only an attribute after whitespace: text that merely contains the name is left alone.
    expect(loadRemoteImages('<p>xdata-kn-remote-src="y"</p>')).toBe('<p>xdata-kn-remote-src="y"</p>');
    render(
      <I18nProvider messages={MESSAGES}>
        <HtmlDocument content={HTML} blockedImages={1} />
      </I18nProvider>,
    );
    expect(frame().getAttribute('srcdoc')).toContain('data-kn-remote-src=');
    expect(frame().getAttribute('srcdoc')).toContain(CSP_BLOCKED);
    expect(screen.getByTestId('html-document-remote-images').textContent).toContain('1 remote image is blocked.');
    fireEvent.click(screen.getByTestId('html-document-load-images'));
    expect(frame().getAttribute('srcdoc')).not.toContain('data-kn-remote-src=');
    expect(frame().getAttribute('srcdoc')).toContain(CSP_IMAGES);
    expect(screen.queryByTestId('html-document-load-images')).toBeNull();
  });

  it('a document with nothing blocked shows no Load images', () => {
    render(
      <I18nProvider messages={MESSAGES}>
        <HtmlDocument content="<p>x</p>" />
      </I18nProvider>,
    );
    expect(screen.queryByTestId('html-document-remote-images')).toBeNull();
  });
});
