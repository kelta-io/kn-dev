// The mail template model (kn-dev spec p8/45 R28-R39).
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { JsonObject } from '../documents/model.ts';
import {
  addresses,
  asBlocks,
  asHtml,
  isFreeName,
  previewed,
  printable,
  remoteImages,
  renameVariable,
  setRequired,
  setVariable,
  typeOf,
  valuesFor,
  withType,
} from './mail.ts';
import { newMail } from './NewMessageTemplate.tsx';
import { withPart } from './Settings.tsx';

const ITEM: JsonObject = {
  subject: 'Due {{ title }}',
  body: {
    blocks: [
      {
        type: 'paragraph',
        content: [
          { type: 'variable', name: 'title' },
          { type: 'text', text: 'title' },
        ],
      },
      { type: 'button', label: 'title', href: { variable: 'title' } },
      {
        type: 'if',
        when: { variable: 'title', equals: 'title' },
        // biome-ignore lint/suspicious/noThenProperty: `then` is the stored format's member.
        then: [{ type: 'paragraph', content: [{ type: 'link', text: { variable: 'title' }, href: 'https://x.test' }] }],
      },
    ],
  },
  variables: {
    type: 'object',
    properties: {
      title: { type: 'string', title: 'Title' },
      url: { type: 'string', format: 'uri' },
      count: { type: ['integer', 'null'] },
      rows: { type: 'array' },
    },
    required: ['title'],
    additionalProperties: false,
  },
};

describe('a mail template', () => {
  it('offers the variables that are one value, and the names every mail has', () => {
    const every = ['tenant.name', 'tenant.brand.name', 'tenant.appUrl', 'recipient.email'];
    expect(printable(ITEM.variables)).toEqual(['title', 'url', 'count', ...every]);
    expect(addresses(ITEM.variables)).toEqual(['title', 'url', 'tenant.appUrl']);
    expect([undefined, { type: 'object' }, { type: ['string', 'number'] }].map(typeOf)).toEqual([
      'other',
      'other',
      'other',
    ]);
  });

  it('a rename follows into every block that names the variable, and into no other word', () => {
    const next = renameVariable(ITEM, 'title', 'subject');
    expect(JSON.stringify(next.body)).toBe(
      JSON.stringify(ITEM.body)
        .replaceAll('"name":"title"', '"name":"subject"')
        .replaceAll('"variable":"title"', '"variable":"subject"'),
    );
    expect(Object.keys((next.variables as JsonObject).properties as JsonObject)).toEqual([
      'subject',
      'url',
      'count',
      'rows',
    ]);
    expect((next.variables as JsonObject).required).toEqual(['subject']);
    expect(next.subject).toBe('Due {{ title }}');
  });

  it('adds, types, requires and removes a variable, and keeps the rest of the schema', () => {
    const added = setRequired(setVariable(ITEM, 'extra', withType({ title: 'E', maxLength: 5 }, 'uri')), 'extra', true);
    const variables = added.variables as JsonObject;
    expect((variables.properties as JsonObject).extra).toEqual({ title: 'E', type: 'string', format: 'uri' });
    expect(variables.required).toEqual(['title', 'extra']);
    expect(variables.additionalProperties).toBe(false);
    expect(setVariable(added, 'extra', undefined)).toEqual(ITEM);
    expect(['a b', '1a', 'tenant', 'title', 'fine_1'].map((name) => isFreeName(name, ['title']))).toEqual([
      false,
      false,
      false,
      false,
      true,
    ]);
  });

  it('asks the preview with the sources it has, and not at all while it is empty', () => {
    expect(previewed(ITEM)).toEqual(ITEM);
    const html = asHtml(ITEM, { html: '<p>{{ title }}</p>', text: '{{ title }}' });
    expect(html.body).toBeNull();
    expect(previewed(html)).toEqual({
      subject: ITEM.subject,
      html: '<p>{{ title }}</p>',
      text: '{{ title }}',
      variables: ITEM.variables,
    });
    const blocks = asBlocks(html);
    expect([blocks.html, blocks.text, previewed(blocks)]).toEqual([null, null, null]);
    expect(valuesFor(ITEM.variables, { title: 'A', gone: 1 })).toEqual({ title: 'A' });
  });

  it('a new one starts with blocks', () => {
    const made = newMail('Visit booked', 'visit_booked', 'en');
    expect(made).toMatchObject({ body: { blocks: [{ type: 'paragraph' }] } });
    expect(made).not.toHaveProperty('html');
  });

  it('keeps a part of another channel while it has words', () => {
    const one = withPart(null, 'sms', 'text', 'Hi');
    expect(one).toEqual({ sms: { text: 'Hi' } });
    expect(withPart(one as JsonObject, 'sms', 'text', '')).toBeNull();
    expect(withPart({ sms: { text: 'Hi' }, chat: { text: 'x' } }, 'chat', 'text', '')).toEqual({ sms: { text: 'Hi' } });
  });

  it('counts the pictures of the network', () => {
    const html = [
      '<img src="https://a.test/1.png">',
      "<img src='//a.test/2.png'>",
      '<img src=https&#x3a;&#x2F;&#47;a.test/3.png>',
      '<td background="https://a.test/4.png" style="background:url(https://a.test/5.png)">',
      '<img src="data:image/png;base64,AA=="><a href="https://a.test/">https://a.test</a>',
    ].join('');
    expect(remoteImages(html)).toBe(5);
  });
});

describe('the HTML of a preview (kn-dev spec p8/45 R38)', () => {
  const SRC = join(process.cwd(), 'mfe', 'setup', 'src');
  const files = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) return files(path);
      return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
    });
  const naming = (pattern: RegExp): string[] =>
    files(SRC)
      .filter((path) => pattern.test(readFileSync(path, 'utf8')))
      .map((path) => path.slice(SRC.length + 1))
      .sort();

  it('is asked for and shown by one file, in the frame that can do nothing', () => {
    expect(naming(/MESSAGE_TEMPLATE_PREVIEWS/)).toEqual(['api.ts', 'blocks/mail/MailPreview.tsx']);
    expect(naming(/drawn\.html|\.drawn\b.*html/)).toEqual(['blocks/mail/MailPreview.tsx']);
    expect(naming(/dangerouslySetInnerHTML|\.innerHTML|srcdoc=|srcDoc/)).toEqual([]);
    expect(readFileSync(join(SRC, 'blocks/mail/MailPreview.tsx'), 'utf8')).toMatch(
      /<HtmlDocument\s+content=\{drawn\.html\}/,
    );
  });
});
