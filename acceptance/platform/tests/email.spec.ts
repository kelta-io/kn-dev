import { registerGeneratedSecret } from '../../support/credential-results';
/**
 * P2.07 — kn-notify: templated email over SMTP, the email log, message templates
 * (spec: kn-dev/specs/p2/07-notify-minimal.md, §6).
 *
 * Kelta Next only. Black-box: kn-notify's `/api/notify/email-messages`, core's generic
 * `/api/message-templates`, and the mail as the stack's Mailpit received it. Status (2026-11-02):
 * written with the spec, not yet run; every case skips until slice p2/07 is built.
 * Environment: support/email.ts.
 *
 * Each case uses its own recipient address and its own template keys, and deletes the templates
 * it created. The one case that edits a package template (`user.password_changed`, `en`) reverts
 * it to the package's version before it ends.
 */
import { randomUUID } from 'node:crypto';
import { storedId, wire } from '../../support/wire';
import { checkAnswer, describe as describeViolations, JSON_API, type Answer } from '../../api/support/jsonapi';
import { expect, test } from '@playwright/test';

import {
  MAILPIT_URL,
  MESSAGES,
  TEMPLATES,
  WAITS,
  createTemplate,
  deleteTemplate,
  expectNoMail,
  freshKey,
  freshRecipient,
  send,
  templateBody,
  templateRow,
  waitForMail,
  waitForStatus,
} from '../support/email';
import { SETTLE_MS, admin, call, expectError, isRecord, member, resourceOf, resourcesOf, tenantB } from '../support/settings';
import { forSlice } from '../support/slices';

/** A template with one required plain variable and one optional one. */
function greeting(key: string) {
  return {
    key,
    subject: 'Hello {{ firstName }} from {{ tenant.name }}',
    html: '<p>Hi {{ firstName }}, your code is <b>{{ code }}</b>.</p>',
    text: 'Hi {{ firstName }}, your code is {{ code }}.',
    variables: {
      type: 'object',
      required: ['firstName', 'code'],
      properties: { firstName: { type: 'string', maxLength: 100 }, code: { type: 'string', maxLength: 100 } },
    },
  };
}

test.use({trace: 'off'});

test.describe('Email', forSlice('p2/07'), () => {
  test.beforeAll(() => { expect(MAILPIT_URL, WAITS.mailpit).not.toBeNull(); });

  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) {
      await deleteTemplate(request, admin, id);
    }
  });

  test('a send renders the template and reaches the recipient', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient();

    const sent = await send(request, admin, { to, templateKey: key, variables: { firstName: 'Ada', code: 'A-17' } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);

    const mail = await waitForMail(request, to);
    expect(mail.to).toEqual([to]);
    expect(mail.subject).toMatch(/^Hello Ada from .+/);
    expect(mail.html).toContain('<b>A-17</b>');
    expect(mail.text).toContain('Hi Ada, your code is A-17.');
    expect(mail.from, 'the From address is notify.from.address').not.toBe('');
    expect(mail.headers['auto-submitted']).toEqual(['auto-generated']);
  });

  test('Notify public create list and get negotiate JSON API and retain resource and error contracts', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient();
    const payload = {data:{type:'email-messages',attributes:{to,templateKey:key,variables:{firstName:'Ada',code:'contract'}}}};
    expect(admin.token, 'selected conformance requires an actual admin token').toBeTruthy();
    const slug = new URL(admin.base).pathname.split('/').filter(Boolean).at(-1);
    if (!slug) throw new Error('selected conformance requires a tenant base');
    const context={slug};
    async function raw(method: 'GET' | 'POST', path: string, accept = JSON_API, contentType = JSON_API, body?: unknown): Promise<Answer> {
      const response = await request.fetch(`${admin.base}${path}`, {method, failOnStatusCode:false,
        headers:{Authorization:`Bearer ${admin.token}`,Accept:accept,...(body === undefined ? {} : {'Content-Type':contentType})},
        ...(body === undefined ? {} : {data:JSON.stringify(body)}),
      });
      const text=await response.text();
      return {status:response.status(),headers:response.headers(),body:text === '' ? null : JSON.parse(text)};
    }
    function conform(answer: Answer, status: number) {
      expect(answer.status, JSON.stringify(answer.body)).toBe(status);
      const violations=checkAnswer(answer,context);
      expect(violations,describeViolations(violations)).toEqual([]);
    }
    const made=await raw('POST',MESSAGES,JSON_API,JSON_API,payload); conform(made,201);
    const document=made.body;
    if (!isRecord(document) || !isRecord(document.data)) throw new Error('created resource required');
    const id=String(document.data.id);
    expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
    expect(document.data.type).toBe('email-messages');
    expect(isRecord(document.data.attributes) ? document.data.attributes.status : null).toBe('QUEUED');
    expect(made.headers.location).toBeTruthy();
    const location=new URL(made.headers.location!,admin.base);
    expect(location.origin).toBe(new URL(admin.base).origin);
    expect(location.pathname).toBe(`${new URL(admin.base).pathname}${MESSAGES}/${id}`);
    const self=isRecord(document.data.links)?document.data.links.self:undefined;
    expect(typeof self).toBe('string'); expect(new URL(String(self),admin.base).pathname).toBe(location.pathname);
    const item=await raw('GET',`${MESSAGES}/${id}`); conform(item,200);
    expect(isRecord(item.body)&&isRecord(item.body.data)?item.body.data.id:null).toBe(id);
    const listed=await raw('GET',`${MESSAGES}?filter[to]=${encodeURIComponent(to)}&page[size]=1`); conform(listed,200);
    if (!isRecord(listed.body)) throw new Error('list document required');
    expect(Array.isArray(listed.body.data)?listed.body.data.filter(isRecord).map(row=>row.id):null).toEqual([id]);
    const meta=isRecord(listed.body.meta)&&isRecord(listed.body.meta.page)?listed.body.meta.page:{};
    expect(meta).toMatchObject({number:1,size:1,total:1,totalPages:1});
    for(const [method,path,body] of [['POST',MESSAGES,payload],['GET',MESSAGES,undefined],['GET',`${MESSAGES}/${id}`,undefined]] as const) {
      const refused=await raw(method,path,`${JSON_API}; charset=utf-8`,JSON_API,body); conform(refused,406);
      expect(isRecord(refused.body)?refused.body.errors:null).toEqual(expect.arrayContaining([expect.objectContaining({status:'406',code:'NOT_ACCEPTABLE',source:{header:'Accept'}})]));
    }
    const wrongMedia=await raw('POST',MESSAGES,JSON_API,'application/json',payload); conform(wrongMedia,415);
    expect(isRecord(wrongMedia.body)?wrongMedia.body.errors:null).toEqual(expect.arrayContaining([expect.objectContaining({status:'415',code:'UNSUPPORTED_MEDIA_TYPE',source:{header:'Content-Type'}})]));
    const wrongType=await raw('POST',MESSAGES,JSON_API,JSON_API,{data:{...payload.data,type:'other-messages'}}); conform(wrongType,409);
    expect(isRecord(wrongType.body)?wrongType.body.errors:null).toEqual(expect.arrayContaining([expect.objectContaining({status:'409',code:'TYPE_CONFLICT',source:{pointer:'/data/type'}})]));
    await waitForMail(request,to);
    expect((await waitForStatus(request,admin,id,['SENT','FAILED'])).status).toBe('SENT');
  });

  test('numeric variables retain scalar comparisons and render in every mail part', async ({ request }) => {
    const key = freshKey();
    const condition = '{% if count == 3 and amount > 1 %}numeric{% else %}wrong{% endif %}';
    created.push(await createTemplate(request, admin, {
      key, subject: `Count {{ count }} amount {{ amount }} ${condition}`,
      html: `<p>Count <b>{{ count }}</b> amount <i>{{ amount }}</i> ${condition}</p>`,
      text: `Count {{ count }} amount {{ amount }} ${condition}`,
      variables: {type: 'object', required: ['count', 'amount'], properties: {
        count: {type: 'integer'}, amount: {type: 'number'},
      }},
    }));
    const to = freshRecipient();
    const sent = await send(request, admin, {to, templateKey: key, variables: {count: 3, amount: 1.25}});
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    const mail = await waitForMail(request, to);
    expect(mail.subject).toBe('Count 3 amount 1.25 numeric');
    expect(mail.html).toContain('<p>Count <b>3</b> amount <i>1.25</i> numeric</p>');
    expect(mail.text.trimEnd()).toBe('Count 3 amount 1.25 numeric');
    expect((await waitForStatus(request, admin, resourceOf(sent).id, ['SENT', 'FAILED'])).status).toBe('SENT');
  });

  test('variable values are escaped in the HTML part only', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient();
    const name = '<img src=x onerror=alert(1)> & "Ada"';

    const sent = await send(request, admin, { to, templateKey: key, variables: { firstName: name, code: '1' } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);

    const mail = await waitForMail(request, to);
    expect(mail.html).not.toContain('<img src=x');
    expect(mail.html).toContain('&lt;img src=x onerror=alert(1)&gt;');
    expect(mail.text).toContain(name);
    expect(mail.subject).toContain(name);
  });

  test('the message is created QUEUED and its log entry ends SENT', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient();

    const sent = await send(request, admin, { to, templateKey: key, variables: { firstName: 'Ada', code: '2' } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    const message = resourceOf(sent);
    expect(message.type).toBe('email-messages');
    expect(['QUEUED', 'SENDING', 'SENT']).toContain(message.attributes.status);
    expect(message.attributes.to).toBe(to);
    expect(message.attributes.templateKey).toBe(key);
    expect(message.attributes.locale).toBe('en');
    expect(message.attributes.source).toBe('api');
    expect(sent.location, 'Location is the resource link').toMatch(new RegExp(`/api/notify/email-messages/${message.id}$`));

    const done = await waitForStatus(request, admin, message.id, ['SENT', 'FAILED']);
    expect(done.status, JSON.stringify(done)).toBe('SENT');
    expect(typeof done.sentAt).toBe('string');
    expect(done.attempts).toBe(1);
    expect(done.subject).toMatch(/^Hello Ada from /);
    for (const hidden of ['variables', 'html', 'text', 'bodyHtml', 'bodyText', 'idempotencyKey']) {
      expect(done, `${hidden} is never served`).not.toHaveProperty(hidden);
    }
  });

  test('an unknown template key is refused and nothing is sent', async ({ request }) => {
    const to = freshRecipient();
    const sent = await send(request, admin, { to, templateKey: freshKey(), variables: {} });
    const error = expectError(sent, 400, 'UNKNOWN_TEMPLATE');
    expect(error.source?.pointer).toBe('/data/attributes/templateKey');
    await expectNoMail(request, to, SETTLE_MS);
  });

  test('a missing required variable is refused and nothing is sent', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient();

    const sent = await send(request, admin, { to, templateKey: key, variables: { firstName: 'Ada' } });
    const error = expectError(sent, 400, 'required');
    expect(error).toMatchObject({ status: '400', title: 'Validation Error', source: { pointer: '/data/attributes/variables/code' } });
    expect(error.detail).toBe('Variable does not satisfy the template schema constraint');
    expect(error.meta?.constraint).toBeUndefined();
    await expectNoMail(request, to, SETTLE_MS);
  });

  test('a .invalid recipient is never sent and is logged FAILED', async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const to = freshRecipient('nowhere.invalid');

    const sent = await send(request, admin, { to, templateKey: key, variables: { firstName: 'Ada', code: '3' } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    const done = await waitForStatus(request, admin, resourceOf(sent).id, ['SENT', 'FAILED']);
    expect(done.status).toBe('FAILED');
    expect(String(done.lastError)).toMatch(/^RESERVED_RECIPIENT/);
    expect(String(done.lastError)).not.toContain(to);
    await expectNoMail(request, to, 0);
  });

  test("the log lists a record's mail, newest first", async ({ request }) => {
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const record = { type: 'users', id: wire('usr', randomUUID()) };
    const ids: string[] = [];
    for (const code of ['first', 'second']) {
      const sent = await send(request, admin, {
        to: freshRecipient(),
        templateKey: key,
        variables: { firstName: 'Ada', code },
        record,
      });
      expect(sent.status, JSON.stringify(sent.body)).toBe(201);
      ids.push(resourceOf(sent).id);
    }

    const list = await call(request, admin, 'GET', `${MESSAGES}?filter[record]=${record.id}`);
    expect(list.status, JSON.stringify(list.body)).toBe(200);
    expect(resourcesOf(list).map((message) => message.id)).toEqual([ids[1], ids[0]]);
    const first = (list.body.data as Record<string, unknown>[])[0];
    // P10/09 requires typed input; the email-log projection still serves the stored UUID
    // and P8/23 R22 supports both filter representations.
    const storedRecord = { type: record.type, id: storedId('usr', record.id) };
    expect(first.relationships).toMatchObject({ record: { data: storedRecord } });
    const byStored = await call(request, admin, 'GET', `${MESSAGES}?filter[record]=${storedRecord.id}`);
    expect(byStored.status, JSON.stringify(byStored.body)).toBe(200);
    expect(resourcesOf(byStored).map((message) => message.id)).toEqual([ids[1], ids[0]]);

    const other = await call(request, admin, 'GET', `${MESSAGES}?filter[record]=${wire('usr', randomUUID())}`);
    expect(other.status).toBe(200);
    expect(resourcesOf(other)).toEqual([]);
  });

  test('a secret variable never reaches the log', async ({ request }) => {
    const key = freshKey();
    created.push(
      await createTemplate(request, admin, {
        key,
        subject: 'Your link',
        html: '<a href="{{ link }}">Open</a>',
        text: 'Open {{ link }}',
        variables: {
          type: 'object',
          required: ['link'],
          properties: { link: { type: 'string', maxLength: 500, 'x-kn-secret': true } },
        },
      }),
    );
    const to = freshRecipient();
    const secret = `https://example.com/claim/${randomUUID()}`;
    registerGeneratedSecret(secret);

    const sent = await send(request, admin, { to, templateKey: key, variables: { link: secret } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    expect(JSON.stringify(sent.body)).not.toContain(secret);

    const mail = await waitForMail(request, to);
    expect(mail.text).toContain(secret);

    const id = resourceOf(sent).id;
    await waitForStatus(request, admin, id, ['SENT']);
    const one = await call(request, admin, 'GET', `${MESSAGES}/${id}`);
    const list = await call(request, admin, 'GET', `${MESSAGES}?filter[to]=${encodeURIComponent(to)}`);
    expect(JSON.stringify(one.body)).not.toContain(secret);
    expect(JSON.stringify(list.body)).not.toContain(secret);
  });

  test("another tenant's message is not found", async ({ request }) => {
    expect(tenantB, WAITS.tenantB).not.toBeNull();
    const key = freshKey();
    created.push(await createTemplate(request, admin, greeting(key)));
    const sent = await send(request, admin, { to: freshRecipient(), templateKey: key, variables: { firstName: 'Ada', code: '4' } });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    const id = resourceOf(sent).id;

    const other = tenantB!;
    expectError(await call(request, other, 'GET', `${MESSAGES}/${id}`), 404, 'NOT_FOUND');
    const list = await call(request, other, 'GET', `${MESSAGES}?filter[record]=${randomUUID()}`);
    expect(resourcesOf(list).map((message) => message.id)).not.toContain(id);
  });
});

test.describe('Email permissions', forSlice('p2/07'), () => {
  test('a member cannot send', async ({ request }) => {
    const to = freshRecipient();
    const sent = await send(request, member, { to, templateKey: 'user.password_changed', variables: { changedAt: 'now' } });
    expectError(sent, 403, 'FORBIDDEN');
    expect(MAILPIT_URL, WAITS.mailpit).not.toBeNull();
    await expectNoMail(request, to, SETTLE_MS);
  });

  test('a member cannot read the log', async ({ request }) => {
    expectError(await call(request, member, 'GET', MESSAGES), 403, 'FORBIDDEN');
  });
});

test.describe('Email templates', forSlice('p2/07'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) {
      await deleteTemplate(request, admin, id);
    }
  });

  test("the recipient's locale, then its language, then the default", async ({ request }) => {
    expect(MAILPIT_URL, WAITS.mailpit).not.toBeNull();
    const key = freshKey();
    const variables = { type: 'object', properties: {} };
    created.push(await createTemplate(request, admin, { key, locale: 'en', subject: 'English', html: '<p>en</p>', variables }));
    created.push(await createTemplate(request, admin, { key, locale: 'de', subject: 'Deutsch', html: '<p>de</p>', variables }));

    const cases: [string | undefined, string, string][] = [
      ['de', 'de', 'Deutsch'],
      ['de-CH', 'de', 'Deutsch'],
      ['fr', 'en', 'English'],
      [undefined, 'en', 'English'],
    ];
    for (const [locale, chosen, subject] of cases) {
      const to = freshRecipient();
      const sent = await send(request, admin, { to, templateKey: key, locale, variables: {} });
      expect(sent.status, JSON.stringify(sent.body)).toBe(201);
      expect(resourceOf(sent).attributes.locale, `locale ${locale ?? '(none)'}`).toBe(chosen);
      expect((await waitForMail(request, to)).subject).toBe(subject);
    }
  });

  test('a tenant edit of a package template is used, and a revert restores it', async ({ request }) => {
    expect(MAILPIT_URL, WAITS.mailpit).not.toBeNull();
    const row = await templateRow(request, admin, 'user.password_changed', 'en');
    const original = String(row.attributes.subject);
    const edited = `Edited ${randomUUID().slice(0, 8)}`;
    const variables = { firstName: 'Ada', changedAt: '2026-11-02T10:00:00Z' };

    const patch = await call(request, admin, 'PATCH', `${TEMPLATES}/${row.id}`, {
      data: { type: 'message-templates', id: row.id, attributes: { subject: edited } },
    });
    expect(patch.status, JSON.stringify(patch.body)).toBe(200);
    try {
      const to = freshRecipient();
      expect((await send(request, admin, { to, templateKey: 'user.password_changed', variables })).status).toBe(201);
      expect((await waitForMail(request, to)).subject).toBe(edited);
    } finally {
      const revert = await call(request, admin, 'POST', `${TEMPLATES}/${row.id}/_revert`, {
        data: { type: 'metadata-reverts', attributes: { version: 1 } },
      });
      expect(revert.status, JSON.stringify(revert.body)).toBe(201);
    }

    const after = await templateRow(request, admin, 'user.password_changed', 'en');
    expect(after.attributes.subject).toBe(original);
    const to = freshRecipient();
    expect((await send(request, admin, { to, templateKey: 'user.password_changed', variables })).status).toBe(201);
    expect((await waitForMail(request, to)).subject).not.toBe(edited);
  });

  test('a template with a syntax error is refused on save', async ({ request }) => {
    const result = await call(
      request,
      admin,
      'POST',
      TEMPLATES,
      templateBody({ key: freshKey(), subject: 'Hi', html: '<p>{{ firstName </p>', variables: { type: 'object', properties: { firstName: { type: 'string' } } } }),
    );
    const error = expectError(result, 400, 'templateSyntax');
    expect(error).toMatchObject({ status: '400', title: 'Validation Error', source: { pointer: '/data/attributes/html' }, meta: { line: 1 } });
    expect(error.detail).toMatch(/^Template syntax error at line 1: .+/);
  });

  test('a template that uses an undeclared variable is refused', async ({ request }) => {
    const result = await call(
      request,
      admin,
      'POST',
      TEMPLATES,
      templateBody({ key: freshKey(), subject: 'Hi', html: '<p>{{ nobody }}</p>', variables: { type: 'object', properties: {} } }),
    );
    const error = expectError(result, 400, 'undeclaredVariable');
    expect(error).toMatchObject({ status: '400', title: 'Validation Error', source: { pointer: '/data/attributes/html' }, detail: "Variable 'nobody' is not declared" });
  });

  test('a secret variable may not be in the subject', async ({ request }) => {
    const result = await call(
      request,
      admin,
      'POST',
      TEMPLATES,
      templateBody({
        key: freshKey(),
        subject: 'Your link {{ link }}',
        html: '<p>{{ link }}</p>',
        variables: { type: 'object', properties: { link: { type: 'string', 'x-kn-secret': true } } },
      }),
    );
    const error = expectError(result, 400, 'secretVariable');
    expect(error).toMatchObject({ status: '400', title: 'Validation Error', source: { pointer: '/data/attributes/subject' }, detail: "The subject cannot use the secret variable 'link'" });
  });
});

/** One paragraph of plain text. */
const said = (text: string) => ({ type: 'paragraph', content: [{ type: 'text', text }] });

/** A reminder drawn from blocks: an optional link, a condition and a fallback. */
function reminder(key: string) {
  return {
    key,
    subject: 'Please return {{ item }}',
    body: {
      blocks: [
        { type: 'logo' },
        {
          type: 'paragraph',
          content: [
            { type: 'text', text: 'Hi ' },
            { type: 'variable', name: 'firstName', fallback: 'there' },
            { type: 'text', text: ', please return ' },
            { type: 'variable', name: 'item' },
            { type: 'text', text: '. {{ item }} is only text here.' },
          ],
        },
        { type: 'if', when: { variable: 'late' }, then: [said('It is overdue.')], else: [said('It is not due yet.')] },
        { type: 'button', label: 'See the loan', href: { variable: 'link' } },
      ],
    },
    variables: {
      type: 'object',
      required: ['item', 'late', 'link'],
      properties: {
        firstName: { type: 'string', maxLength: 100 },
        item: { type: 'string', maxLength: 100 },
        late: { type: 'boolean' },
        link: { type: 'string', maxLength: 200 },
        token: { type: 'string', 'x-kn-secret': true },
      },
    },
  };
}

test.describe('Designed mail', forSlice('p8/45'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) {
      await deleteTemplate(request, admin, id);
    }
  });

  test("a template's body: refused shapes, each at its node", async ({ request }) => {
    const base = reminder(freshKey());
    const blocks = (...list: unknown[]) => ({ ...base, body: { blocks: list } });
    const refused: Array<[string, Parameters<typeof templateBody>[0], string, string]> = [
      ['HTML beside a body', { ...base, html: '<p>x</p>' }, 'body', 'messageSourceRequired'],
      ['neither', { ...base, body: undefined }, 'body', 'messageSourceRequired'],
      ['a plain part beside a body', { ...base, text: 'x' }, 'text', 'messageTextDerived'],
      ['a block of raw HTML', blocks(said('ok'), { type: 'html', html: '<script>' }), 'body/blocks/1', 'oneOf'],
      ['no blocks', blocks(), 'body/blocks', 'minItems'],
      ['an undeclared name', blocks({ type: 'paragraph', content: [{ type: 'variable', name: 'nobody' }] }), 'body/blocks/0/content/0/name', 'undeclaredVariable'],
      ['an undeclared condition', blocks({ type: 'if', when: { variable: 'nobody' }, then: [said('x')] }), 'body/blocks/0/when/variable', 'undeclaredVariable'],
      ['an address that is not https', blocks({ type: 'button', label: 'Go', href: 'http://example.com/' }), 'body/blocks/0/href', 'messageLinkInvalid'],
      ['a script address', blocks({ type: 'button', label: 'Go', href: 'javascript:alert(1)' }), 'body/blocks/0/href', 'messageLinkInvalid'],
      ['a secret in the subject', { ...base, subject: 'Your code {{ token }}' }, 'subject', 'secretVariable'],
    ];
    for (const [what, input, at, code] of refused) {
      const result = await call(request, admin, 'POST', TEMPLATES, templateBody(input));
      if (result.status === 201) created.push(resourceOf(result).id);
      const error = expectError(result, 400, code);
      expect(error.source, what).toEqual({ pointer: `/data/attributes/${at}` });
    }
  });

  test('a designed mail arrives with HTML and text', async ({ request }) => {
    expect(MAILPIT_URL, WAITS.mailpit).not.toBeNull();
    const template = reminder(freshKey());
    created.push(await createTemplate(request, admin, template));
    const variables = { item: 'a <drill>', late: true, link: 'https://example.com/loans/7' };

    // What the preview shows is what arrives, but for a value left out: the preview shows a sample of it,
    // the mail the block's fallback.
    const preview = await call(request, admin, 'POST', '/api/message-template-previews', {
      data: {
        type: 'message-template-previews',
        attributes: { template: { subject: template.subject, body: template.body, variables: template.variables }, values: variables },
      },
    });
    expect(preview.status, JSON.stringify(preview.body)).toBe(201);
    const shown = resourceOf(preview).attributes;

    const to = freshRecipient();
    const sent = await send(request, admin, { to, templateKey: template.key, variables });
    expect(sent.status, JSON.stringify(sent.body)).toBe(201);
    const mail = await waitForMail(request, to);
    expect(mail.subject).toBe('Please return a <drill>');
    expect(mail.html).toContain('a &lt;drill&gt;');
    expect(mail.html).not.toContain('<drill>');
    expect(mail.html).toMatch(/<a [^>]*>See the loan<\/a>/);
    expect(mail.html).not.toContain('It is not due yet.');
    const text = mail.text.replace(/\r\n/g, '\n').trimEnd();
    expect(text).toBe(
      'Hi there, please return a <drill>. {{ item }} is only text here.\n\nIt is overdue.\n\nSee the loan: https://example.com/loans/7',
    );
    expect(shown.subject).toBe(mail.subject);
    expect(String(shown.text).trimEnd()).toBe(text.replace('Hi there,', 'Hi [firstName],'));

    const denied = await call(request, member, 'POST', '/api/message-template-previews', {
      data: { type: 'message-template-previews', attributes: { template: { subject: 'Hi', html: '<p>x</p>', variables: { type: 'object' } } } },
    });
    expectError(denied, 403, 'FORBIDDEN');
  });
});
