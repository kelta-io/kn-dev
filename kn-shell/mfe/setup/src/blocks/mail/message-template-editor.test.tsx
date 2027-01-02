// `kn.message-template-editor` and `kn.message-template-new` (kn-dev spec p8/45 R26, R37-R39).
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, jsonApi, list, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { MessageTemplateEditor } from './MessageTemplateEditor.tsx';
import { NewMessageTemplate } from './NewMessageTemplate.tsx';

const ID = '0190a000-0000-7000-8000-00000000e001';
const SENT = '0190a000-0000-7000-8000-00000000e002';
const BODY = {
  blocks: [
    {
      type: 'paragraph',
      content: [
        { type: 'text', text: 'Hello ' },
        { type: 'variable', name: 'firstName' },
      ],
    },
    { type: 'button', label: 'Open', href: { variable: 'link' } },
  ],
};
const ITEM = {
  key: 'visit.booked',
  locale: 'en',
  name: 'Visit booked',
  subject: 'Your visit',
  body: BODY,
  html: null,
  text: null,
  transactional: true,
  category: null,
  channels: null,
  variables: {
    type: 'object',
    properties: { firstName: { type: 'string', title: 'First name' }, link: { type: 'string', format: 'uri' } },
    required: ['link'],
    additionalProperties: false,
  },
};
const HTML = '<p>Hello Ada</p><img src="https://images.example/a.png"><script>window.ran = 1</script>';
const [seed] = SEED_ROUTES;
if (seed === undefined) throw new Error('no seeded route');
const ROWS = [
  ...SEED_ROUTES.filter((row) => !row.path.startsWith('/message-templates')),
  { ...seed, id: 'mt-list', name: 'core.message-templates', path: '/message-templates' },
  { ...seed, id: 'mt-edit', name: 'core.message-templates.edit', path: '/message-templates/:id' },
];
type Attributes = Record<string, unknown>;
const attributesOf = (request: ApiRequest) => (request.body as { data: { attributes: Attributes } }).data.attributes;
const sentTo = (requests: readonly ApiRequest[], method: string, path: string) =>
  requests.filter((request) => request.method === method && request.path === path).map(attributesOf);
const previews = (requests: readonly ApiRequest[]) => sentTo(requests, 'POST', '/api/message-template-previews');

function setup(overrides: Record<string, ApiHandler> = {}, item: Attributes = ITEM) {
  return renderBlock(
    MessageTemplateEditor,
    { template: ID, listRoute: 'core.message-templates' },
    {
      rows: ROWS,
      system: { VIEW_SETUP: true, CUSTOMIZE_APPLICATION: true, SEND_EMAIL: true },
      api: {
        [`GET /api/message-templates/${ID}`]: () =>
          jsonApi(200, { data: { type: 'message-templates', id: ID, attributes: item } }, { ETag: '"v1"' }),
        [`PATCH /api/message-templates/${ID}`]: (request) =>
          jsonApi(
            200,
            { data: { type: 'message-templates', id: ID, attributes: { ...item, ...attributesOf(request) } } },
            { ETag: '"v2"' },
          ),
        'POST /api/message-template-previews': (request) => {
          const { template, values } = attributesOf(request) as { template: Attributes; values: Attributes };
          return jsonApi(201, {
            data: {
              type: 'message-template-previews',
              id: 'mtp_1',
              attributes: {
                subject: `${String(template.subject)}!`,
                html: HTML,
                text: 'Hello Ada',
                values: { firstName: 'First name', link: 'https://example.com/', ...values },
                source: 'body' in template ? { html: '<p>{{ firstName }}</p>', text: '{{ firstName }}' } : null,
              },
            },
          });
        },
        'GET /api/notification-categories': () =>
          list(
            [{ type: 'notification-categories', id: 'c1', attributes: { key: 'visits', displayName: 'Visits' } }],
            '/api/notification-categories',
          ),
        'GET /api/notification-channels': () =>
          list(
            [
              {
                type: 'notification-channels',
                id: 'h1',
                attributes: { key: 'email', displayName: 'Email', parts: ['html'] },
              },
              {
                type: 'notification-channels',
                id: 'h2',
                attributes: { key: 'sms', displayName: 'Text', parts: ['text'] },
              },
            ],
            '/api/notification-channels',
          ),
        'GET /api/me': () =>
          jsonApi(200, { data: { type: 'users', id: 'u1', attributes: { email: 'admin@example.com' } } }),
        'POST /api/notify/email-messages': () =>
          jsonApi(201, { data: { type: 'email-messages', id: SENT, attributes: { status: 'QUEUED' } } }),
        ...overrides,
      },
    },
  );
}

type Rendered = ReturnType<typeof setup>;
const save = async ({ user, requests }: Rendered): Promise<Attributes> => {
  await user.click(screen.getByTestId('mail-editor-save'));
  await waitFor(() => expect(sentTo(requests, 'PATCH', `/api/message-templates/${ID}`)).toHaveLength(1));
  return sentTo(requests, 'PATCH', `/api/message-templates/${ID}`)[0] as Attributes;
};
const tab = async ({ user }: Rendered, name: string) => user.click(screen.getByRole('tab', { name }));
const palette = () => within(screen.getByTestId('document-editor-palette'));

describe('kn.message-template-editor', () => {
  it('adds a mail block and a variable picked from a list, and saves only what changed', async () => {
    const view = setup();
    const { user } = view;
    await screen.findByTestId('mail-editor');
    expect(palette().queryByRole('button', { name: /table|page break/i })).toBeNull();
    await user.click(palette().getByRole('button', { name: /button/i }));
    await user.type(screen.getByTestId('mail-editor-button-label'), 'Reply');
    await user.selectOptions(screen.getByTestId('mail-editor-address-kind'), 'variable');
    const names = within(screen.getByTestId('mail-editor-address-variable')).getAllByRole('option');
    expect(names.map((option) => option.getAttribute('value'))).toEqual(['', 'firstName', 'link', 'tenant.appUrl']);
    await user.selectOptions(screen.getByTestId('mail-editor-address-variable'), 'link');
    const sent = await save(view);
    expect(sent).toEqual({
      body: { blocks: [...BODY.blocks, { type: 'button', label: 'Reply', href: { variable: 'link' } }] },
    });
  });

  it('a condition reads one variable, and its blocks sit inside it', async () => {
    const view = setup();
    const { user } = view;
    await screen.findByTestId('mail-editor');
    await user.click(palette().getByRole('button', { name: /^(condition|if|show if)/i }));
    await user.selectOptions(screen.getByTestId('mail-editor-if-variable'), 'firstName');
    await user.selectOptions(screen.getByTestId('mail-editor-if-test'), 'equals');
    await user.type(screen.getByTestId('mail-editor-if-value'), 'Ada');
    const body = (await save(view)).body as typeof BODY;
    // biome-ignore lint/suspicious/noThenProperty: `then` is the stored format's member.
    expect(body.blocks[2]).toEqual({ type: 'if', when: { variable: 'firstName', equals: 'Ada' }, then: [] });
  });

  it('shows the mail in a frame that can do nothing, and its pictures only when asked', async () => {
    const view = setup();
    const { user } = view;
    const frame = (await screen.findByTestId(
      'mail-editor-preview-html-frame',
      {},
      { timeout: 3000 },
    )) as HTMLIFrameElement;
    expect(frame).toHaveAttribute('sandbox', '');
    expect(frame).toHaveAttribute('referrerpolicy', 'no-referrer');
    expect(frame.getAttribute('srcdoc')).toContain(HTML);
    expect(frame.getAttribute('srcdoc')).toMatch(
      /^<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:;/,
    );
    expect(document.querySelector('script:not([src])[data-ran], img[src^="https://images.example"]')).toBeNull();
    expect(screen.getByTestId('mail-editor-preview-html-remote-images')).toHaveTextContent('1');
    await user.click(screen.getByTestId('mail-editor-preview-html-load-images'));
    expect(screen.getByTestId('mail-editor-preview-html-frame').getAttribute('srcdoc')).toContain(
      'img-src data: https:',
    );
    expect(screen.getByTestId('mail-editor-preview-subject')).toHaveTextContent('Your visit!');
    await user.click(screen.getByTestId('mail-editor-width-phone'));
    expect(screen.getByTestId('mail-editor-preview-page')).toHaveStyle({ width: '375px' });
    await user.click(screen.getByTestId('mail-editor-part-text'));
    expect(screen.getByTestId('mail-editor-preview-text')).toHaveTextContent('Hello Ada');
  });

  it('draws with the sample values the author changes, and never saves them', async () => {
    const view = setup();
    const { user, requests } = view;
    await screen.findByTestId('mail-editor-preview-html-frame', {}, { timeout: 3000 });
    expect(previews(requests)[0]).toMatchObject({ values: {} });
    const samples = within(screen.getByTestId('mail-editor-samples'));
    fireEvent.change(samples.getByLabelText(/First name/), { target: { value: 'Grace' } });
    await waitFor(() => expect(previews(requests).at(-1)).toMatchObject({ values: { firstName: 'Grace' } }), {
      timeout: 3000,
    });
    expect(screen.queryByTestId('mail-editor-dirty')).toBeNull();
    await user.type(screen.getByTestId('mail-editor-subject'), '.');
    expect(Object.keys(await save(view))).toEqual(['subject']);
  });

  it("marks the block a preview's refusal names", async () => {
    setup({
      'POST /api/message-template-previews': () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'messageLinkInvalid',
              detail: 'The address must start with https:.',
              source: { pointer: '/data/attributes/template/body/blocks/1/href' },
            },
          ],
        }),
    });
    await screen.findByTestId('mail-editor-preview-failed', {}, { timeout: 3000 });
    const marked = document.querySelector('[data-testid="document-editor-block"][data-problem="true"]');
    expect(marked).toHaveAttribute('data-pointer', '/body/blocks/1');
    expect(screen.getByTestId('mail-editor-problem-count')).toHaveTextContent('1');
  });

  it('goes on in HTML from what the blocks make, and back only to an empty mail', async () => {
    const view = setup();
    const { user } = view;
    await user.click(await screen.findByTestId('mail-editor-write-html'));
    await waitFor(() => expect(screen.getByTestId('mail-editor-html')).toHaveValue('<p>{{ firstName }}</p>'));
    expect(screen.getByTestId('mail-editor-text')).toHaveValue('{{ firstName }}');
    expect(screen.queryByTestId('document-editor-palette')).toBeNull();
    expect(await save(view)).toEqual({ body: null, html: '<p>{{ firstName }}</p>', text: '{{ firstName }}' });
    await user.click(screen.getByTestId('mail-editor-use-blocks'));
    expect(screen.getByTestId('mail-editor-html')).toBeInTheDocument();
    await user.click(screen.getByTestId('mail-editor-blocks-confirm'));
    await screen.findByTestId('document-editor-palette');
    expect(screen.queryAllByTestId('document-editor-block')).toHaveLength(0);
  });

  it('renames a variable in its blocks too, and edits the settings', async () => {
    const view = setup();
    const { user } = view;
    await screen.findByTestId('mail-editor');
    await tab(view, 'Variables');
    const [first] = screen.getAllByTestId('mail-editor-variable-rename');
    await user.clear(first as HTMLElement);
    await user.type(first as HTMLElement, 'given');
    await user.tab();
    await tab(view, 'Settings');
    await user.selectOptions(await screen.findByTestId('mail-editor-category'), 'visits');
    await user.type(await screen.findByTestId('mail-editor-channel-sms-text'), 'Hi');
    expect(screen.queryByTestId('mail-editor-channel-email-html')).toBeNull();
    const sent = await save(view);
    expect(sent).toMatchObject({ category: 'visits', channels: { sms: { text: 'Hi' } } });
    expect((sent.body as typeof BODY).blocks[0]?.content?.[1]).toEqual({ type: 'variable', name: 'given' });
    expect(Object.keys((sent.variables as typeof ITEM.variables).properties)).toEqual(['given', 'link']);
  });

  it('sends a test of the saved version with the sample values, and says so when the draft differs', async () => {
    const view = setup();
    const { user, requests } = view;
    await user.type(await screen.findByTestId('mail-editor-subject'), ' today');
    await tab(view, 'Send a test');
    expect(screen.getByTestId('mail-editor-test-unsaved')).toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('email-test-send-recipient')).toHaveValue('admin@example.com'));
    await user.click(screen.getByTestId('email-test-send-button'));
    await waitFor(() => expect(sentTo(requests, 'POST', '/api/notify/email-messages')).toHaveLength(1));
    expect(sentTo(requests, 'POST', '/api/notify/email-messages')[0]).toEqual({
      to: 'admin@example.com',
      templateKey: 'visit.booked',
      locale: 'en',
      variables: { firstName: 'First name', link: 'https://example.com/' },
    });
    expect(previews(requests).at(-1)).toMatchObject({ template: { subject: 'Your visit' } });
  });
});

describe('kn.message-template-new', () => {
  it('creates a template that starts with blocks, in the workspace language, and opens its editor', async () => {
    const { user, requests, router } = renderBlock(
      NewMessageTemplate,
      { editRoute: 'core.message-templates.edit', listRoute: 'core.message-templates' },
      {
        rows: ROWS,
        api: {
          'GET /api/admin/settings': () =>
            jsonApi(200, {
              data: [
                {
                  type: 'effective-settings',
                  id: 'users.locale.default',
                  attributes: { key: 'users.locale.default', value: 'fr_CA' },
                },
              ],
            }),
          'POST /api/message-templates': () =>
            jsonApi(201, { data: { type: 'message-templates', id: ID, attributes: {} } }),
        },
      },
    );
    await waitFor(() => expect(screen.getByTestId('mail-new-locale')).toHaveValue('fr-CA'));
    await user.type(screen.getByTestId('mail-new-name'), 'Visit booked');
    expect(screen.getByTestId('mail-new-key')).toHaveValue('visit_booked');
    await user.click(screen.getByTestId('mail-new-create'));
    await waitFor(() => expect(sentTo(requests, 'POST', '/api/message-templates')).toHaveLength(1));
    expect(sentTo(requests, 'POST', '/api/message-templates')[0]).toEqual({
      key: 'visit_booked',
      locale: 'fr-CA',
      name: 'Visit booked',
      subject: 'Visit booked',
      body: { blocks: [{ type: 'paragraph', content: [{ type: 'text', text: 'Visit booked' }] }] },
      variables: { type: 'object', properties: {}, additionalProperties: false },
    });
    await waitFor(() => expect(router.state.location.pathname).toBe(`/message-templates/${ID}`));
  });
});
