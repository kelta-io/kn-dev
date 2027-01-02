/**
 * P8.45 R26, R37–R39 — the mail template editor (spec: kn-dev/specs/p8/45-one-authoring-system.md).
 *
 * Kelta Next only. Browser cases at `/message-templates`, signed in as the admin. Each case makes its
 * own template under a fresh key and deletes it. What a mail looks like when it arrives is the
 * platform suite's (`email.spec.ts`); here the preview and the saved row are.
 */
import { api, expect, isRecord, requireSlices, tenantPath, test, uniqueName } from '../../support/ui';
import { forSlice } from '../../support/slices';
import type { APIRequestContext } from '@playwright/test';

const TEMPLATES = '/api/message-templates';
const PREVIEWS = '/api/message-template-previews';
const key = () => uniqueName('acc').toLowerCase().replace(/[^a-z0-9]+/g, '_');

const ATTRIBUTES = {
  locale: 'en',
  name: 'Visit booked',
  subject: 'Your visit, {{ firstName }}',
  body: {
    blocks: [
      {
        type: 'paragraph',
        content: [
          { type: 'text', text: 'Hello ' },
          { type: 'variable', name: 'firstName' },
        ],
      },
    ],
  },
  variables: {
    type: 'object',
    properties: { firstName: { type: 'string', title: 'First name', maxLength: 100 } },
    required: ['firstName'],
    additionalProperties: false,
  },
};

async function made(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
  const reply = await api(request, 'POST', TEMPLATES, {
    data: { type: 'message-templates', attributes: { ...ATTRIBUTES, key: key(), ...attributes } },
  });
  expect(reply.status, reply.text).toBe(201);
  return String((reply.body.data as { id: string }).id);
}

async function saved(request: APIRequestContext, id: string): Promise<Record<string, unknown>> {
  const reply = await api(request, 'GET', `${TEMPLATES}/${id}`);
  expect(reply.status, reply.text).toBe(200);
  const { data } = reply.body;
  return isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
}

const remove = async (request: APIRequestContext, id: string | undefined): Promise<void> => {
  if (id !== undefined) await api(request, 'DELETE', `${TEMPLATES}/${id}`);
};

test.describe('P8.45 the mail template editor', forSlice('p8/45'), () => {
  requireSlices();

  test('a new mail starts with blocks and shows itself while it is written', async ({ page, request }) => {
    const name = key();
    let id: string | undefined;
    try {
      await page.goto(tenantPath('/message-templates'));
      await page.getByRole('link', { name: /^new$/i }).click();
      await page.getByTestId('mail-new-name').fill(name.replaceAll('_', ' '));
      await expect(page.getByTestId('mail-new-key')).toHaveValue(name);
      await page.getByTestId('mail-new-locale').fill('en');
      const answered = page.waitForResponse(
        (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith(TEMPLATES),
      );
      await page.getByTestId('mail-new-create').click();
      const created = await answered;
      expect(created.status(), await created.text()).toBe(201);
      id = ((await created.json()) as { data: { id: string } }).data.id;
      await expect(page).toHaveURL(tenantPath(`/message-templates/${id}`));

      await page.getByTestId('document-editor-palette').getByRole('button', { name: 'Button' }).click();
      await page.getByTestId('mail-editor-button-label').fill('See the visit');
      await page.getByTestId('mail-editor-address').fill('http://example.com/visit');
      // The preview makes the save's checks: the address is refused at its block.
      await expect(page.locator('[data-testid="document-editor-block"][data-problem="true"]')).toHaveCount(1);
      await page.getByTestId('mail-editor-address').fill('https://example.com/visit');
      await expect(page.getByTestId('mail-editor-problem-count')).toHaveCount(0);
      const frame = page.getByTestId('mail-editor-preview-html-frame');
      await expect(frame).toHaveAttribute('sandbox', '');
      await expect(frame.contentFrame().getByRole('link', { name: 'See the visit' })).toBeVisible();
      await page.getByTestId('mail-editor-part-text').click();
      await expect(page.getByTestId('mail-editor-preview-text')).toContainText('See the visit: https://example.com/visit');

      await page.getByTestId('mail-editor-save').click();
      await expect(page.getByTestId('mail-editor-dirty')).toHaveCount(0);
      const { body, html } = await saved(request, id);
      expect(html ?? null).toBeNull();
      expect((body as { blocks: unknown[] }).blocks[1]).toEqual({
        type: 'button',
        label: 'See the visit',
        href: 'https://example.com/visit',
      });
    } finally {
      await remove(request, id);
    }
  });

  test('a sample value shows in the preview and in a test, and is never saved', async ({ page, request }) => {
    let id: string | undefined;
    try {
      id = await made(request, {});
      const before = await saved(request, id);
      await page.goto(tenantPath(`/message-templates/${id}`));
      await page.getByTestId('mail-editor-samples').locator('summary').click();
      await page.getByTestId('mail-editor-samples').getByLabel('First name').fill('Grace');
      await expect(page.getByTestId('mail-editor-preview-subject')).toContainText('Your visit, Grace');
      await expect(page.getByTestId('mail-editor-dirty')).toHaveCount(0);

      await page.getByTestId('mail-editor-subject').fill('Another subject');
      await page.getByRole('tab', { name: 'Send a test' }).click();
      await expect(page.getByTestId('mail-editor-test-unsaved')).toBeVisible();
      await page.getByTestId('email-test-send-recipient').fill('mail-editor@example.com');
      const sending = page.waitForRequest(
        (sent) => sent.method() === 'POST' && new URL(sent.url()).pathname.endsWith('/api/notify/email-messages'),
      );
      await page.getByTestId('email-test-send-button').click();
      const sent = await sending;
      expect(sent.postDataJSON()).toMatchObject({
        data: {
          attributes: { templateKey: before.key, locale: 'en', variables: { firstName: 'Grace' } },
        },
      });
      expect((await sent.response())?.status(), 'the variables the template requires are there').toBe(201);
      expect(await saved(request, id)).toMatchObject({ subject: before.subject, variables: before.variables });
    } finally {
      await remove(request, id);
    }
  });

  test('a mail goes on in HTML from its blocks, and back only to an empty one', async ({ page, request }) => {
    let id: string | undefined;
    try {
      id = await made(request, {});
      await page.goto(tenantPath(`/message-templates/${id}`));
      await page.getByTestId('mail-editor-write-html').click();
      await expect(page.getByTestId('mail-editor-html')).toHaveValue(/Hello \{% if firstName is defined/);
      const source = await page.getByTestId('mail-editor-html').inputValue();
      await page.getByTestId('mail-editor-save').click();
      await expect(page.getByTestId('mail-editor-dirty')).toHaveCount(0);
      const row = await saved(request, id);
      expect([row.body ?? null, row.html]).toEqual([null, source]);

      // The same mail: what the blocks made is what their HTML makes.
      const shown = async (template: Record<string, unknown>) => {
        const reply = await api(request, 'POST', PREVIEWS, {
          data: {
            type: 'message-template-previews',
            attributes: {
              template: { subject: ATTRIBUTES.subject, variables: ATTRIBUTES.variables, ...template },
              values: { firstName: 'Ada' },
            },
          },
        });
        expect(reply.status, reply.text).toBe(201);
        const { html, text } = (reply.body.data as { attributes: Record<string, unknown> }).attributes;
        return { html, text };
      };
      expect(await shown({ html: row.html, text: row.text })).toEqual(await shown({ body: ATTRIBUTES.body }));

      await page.getByTestId('mail-editor-use-blocks').click();
      await page.getByTestId('mail-editor-blocks-confirm').click();
      await expect(page.getByTestId('document-editor-palette')).toBeVisible();
      await expect(page.getByTestId('document-editor-block')).toHaveCount(0);
    } finally {
      await remove(request, id);
    }
  });

  test('a picture of the network loads only when the author asks', async ({ page, request }) => {
    let id: string | undefined;
    const asked: string[] = [];
    try {
      id = await made(request, {
        body: null,
        html: '<p>Hello</p><img src="https://images.example/a.png" alt="A"><script>document.title = "ran"</script>',
        text: 'Hello',
        subject: 'Pictures',
        variables: { type: 'object', properties: {}, additionalProperties: false },
      });
      await page.route('https://images.example/**', (route) => {
        asked.push(route.request().url());
        return route.fulfill({ status: 200, contentType: 'image/png', body: '' });
      });
      await page.goto(tenantPath(`/message-templates/${id}`));
      const frame = page.getByTestId('mail-editor-preview-html-frame');
      await expect(frame.contentFrame().getByText('Hello')).toBeVisible();
      expect(asked).toEqual([]);
      expect(await page.title()).not.toBe('ran');
      await expect(frame).not.toHaveAttribute('srcdoc', /img-src[^;"]*https:/);
      // The button opens the frame's own policy. Which origins then load is also the shell's:
      // the operator's `edge.image-origins`, which this stack leaves empty.
      await page.getByTestId('mail-editor-preview-html-load-images').click();
      await expect(frame).toHaveAttribute('srcdoc', /img-src[^;"]*https:/);
      await expect(frame).toHaveAttribute('sandbox', '');
      await expect(frame.contentFrame().getByText('Hello')).toBeVisible();
      expect(await page.title()).not.toBe('ran');
    } finally {
      await remove(request, id);
    }
  });
});
