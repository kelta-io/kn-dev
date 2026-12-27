// P3.10 — The email step: kn-notify's `notify.email` tool (spec p3/10), `kn-notify.email` once the
// stack has built slice p4/07 (a module action of kn-notify, spec p4/07 C20). Kelta Next only.
//
// Each case makes its own template and a recipient no other case uses, launches a flow whose task
// runs the email tool (`EMAIL_TOOL`, support/mail.ts), and reads the run, kn-notify's log and the mail Mailpit received
// (support/mail.ts; MAILPIT_URL is required, never skipped). A flow's final output is its state,
// so the step's output is read at `$.mail`. Flows are deleted before their templates.
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  expectError,
  isRecord,
  RUN_WAIT_MS,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  until,
  update,
  type Resource,
  type Scratch,
} from '../support/api';
import { createFlow, errorNameOf, finishedRun, launched, outputOf, postFlow, relatedId, runSteps } from '../support/flows';
import {
  createTemplate,
  deleteTemplate,
  expectNoMail,
  freshKey,
  freshRecipient,
  EMAIL_TOOL,
  mailFlow,
  mailIdsTo,
  MESSAGES,
  message,
  messageIn,
  stringVariables,
  waitForMail,
} from '../support/mail';
import { removeTenantSetting, writeTenantSetting } from '../support/retention';
import { forSlice, sliceBuilt } from '../support/slices';
import { stepOf } from '../support/waits';
import { storedId } from '../../support/wire';

/** The pointer of a parameter of the task `Mail` in a flow save's body. */
const MAIL_PARAMETERS = '/data/attributes/definition/states/Mail/parameters';

/** The flow mail cap (spec p3/10 C13). */
const FLOW_CAP = 'notify.flows.max-sends-per-hour';

async function ownId(request: APIRequestContext): Promise<string> {
  const me = await call(request, admin, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

/** The step's output at `$.mail` of a final run. */
function mailOutput(run: Resource): Record<string, unknown> {
  const mail = outputOf(run).mail;
  expect(isRecord(mail), `$.mail in ${JSON.stringify(run.attributes.output)}`).toBe(true);
  return mail as Record<string, unknown>;
}

/** The `error` of a failed run, as an object. */
function runError(run: Resource): Record<string, unknown> {
  const error = run.attributes.error;
  expect(isRecord(error), `error in ${JSON.stringify(run.attributes)}`).toBe(true);
  return error as Record<string, unknown>;
}

test.describe('P3.10 email step', forSlice('p3/10'), () => {
  const flows: string[] = [];
  const templates: string[] = [];
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0)) {
      await update(request, admin, `/api/flows/${id}`, 'flows', id, { active: false });
      await until(
        () => call(request, admin, 'DELETE', `/api/flows/${id}`),
        (result) => result.status !== 409,
        RUN_WAIT_MS,
      );
    }
    for (const id of templates.splice(0)) await deleteTemplate(request, admin, id);
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function template(request: APIRequestContext, input: Parameters<typeof createTemplate>[2]): Promise<string> {
    const id = await createTemplate(request, admin, input);
    templates.push(id);
    return id;
  }

  async function flow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<Resource> {
    const made = await createFlow(request, admin, attributes);
    flows.push(made.id);
    return made;
  }

  /** A template of `name` and `team`, and a flow mailing it to `$.input.to`. */
  async function greeting(request: APIRequestContext): Promise<{ key: string; flowId: string }> {
    const key = freshKey();
    await template(request, {
      key,
      subject: 'Hi {{ name }}',
      html: '<p>Hello {{ name }}, from {{ team }}</p>',
      text: 'Hello {{ name }}, from {{ team }}',
      variables: stringVariables('name', 'team'),
    });
    const made = await flow(request, {
      definition: mailFlow({
        'to.$': '$.input.to',
        templateKey: key,
        variables: { 'name.$': '$.input.name', 'team.$': '$.input.team' },
      }),
    });
    return { key, flowId: made.id };
  }

  test('the email step is a port tool of kn-notify', async ({ request }) => {
    // C1, C2
    const listed = await call(request, admin, 'GET', `/api/flow-tools?filter[key]=${EMAIL_TOOL}`);
    expect(listed.status, show(listed)).toBe(200);
    const [tool] = resourcesOf(listed);
    expect(tool, show(listed)).toBeDefined();
    // Spec p4/07 C20, C30: a module action of kn-notify; the `port` kind and `Port.Unavailable` go.
    const p407 = sliceBuilt('p4/07');
    expect(tool.attributes).toMatchObject({ kind: p407 ? 'module' : 'port', owner: 'module:kn-notify', idempotent: true });
    const input = tool.attributes.inputSchema as { required: string[]; properties: Record<string, unknown> };
    expect([...input.required].sort()).toEqual(['templateKey', 'to']);
    expect(Object.keys(input.properties).sort()).toEqual(['locale', 'record', 'templateKey', 'to', 'variables']);
    const output = tool.attributes.outputSchema as { properties: Record<string, unknown> };
    expect(Object.keys(output.properties).sort()).toEqual(['id', 'locale', 'status']);
    expect(tool.attributes.errors).toEqual(
      expect.arrayContaining(['Notify.UnknownTemplate', 'Notify.Invalid', 'Notify.LimitExceeded', ...(p407 ? [] : ['Port.Unavailable'])]),
    );
    if (p407) {
      expect(tool.attributes.errors).not.toContain('Port.Unavailable');
    }
  });

  test('an email step sends its template to the recipient from the run', async ({ request }) => {
    // R1, R2, R5, C1, C4, C5, C10
    const { flowId } = await greeting(request);
    const to = freshRecipient();
    const runId = await launched(request, admin, flowId, { to, name: 'Grace', team: 'R&D <ops>' });
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const output = mailOutput(run);
    expect(typeof output.id).toBe('string');
    expect(['QUEUED', 'SENDING', 'SENT']).toContain(output.status);
    expect(output.locale).toBe('en');

    const mail = await waitForMail(request, to);
    expect(mail.to).toEqual([to]);
    expect(mail.subject).toBe('Hi Grace');
    expect(mail.html, 'values are HTML-escaped in the HTML part').toContain('Hello Grace, from R&amp;D &lt;ops&gt;');
    expect(mail.text, 'and raw in the text part').toContain('Hello Grace, from R&D <ops>');
    expect(mail.headers['auto-submitted']).toEqual(['auto-generated']);
  });

  test('flow mail is logged with its run and its actor', async ({ request }) => {
    // R4, C12
    const { key, flowId } = await greeting(request);
    const to = freshRecipient();
    const runId = await launched(request, admin, flowId, { to, name: 'Ada', team: 'Ops' });
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const id = String(mailOutput(run).id);

    const logged = await messageIn(request, admin, id, ['SENT']);
    expect(logged.attributes).toMatchObject({ to, templateKey: key, source: 'flow', subject: 'Hi Ada' });
    // The notify log still serves stored UUID linkage (p10/09 status); its filters take wire IDs.
    expect(relatedId(logged, 'flowRun'), 'the run that sent it').toBe(storedId('frn', runId));
    expect(relatedId(logged, 'sentBy'), "the run's actor").toBe(storedId('usr', await ownId(request)));

    const listed = await call(request, admin, 'GET', `${MESSAGES}?filter[flowRun]=${runId}`);
    expect(listed.status, show(listed)).toBe(200);
    expect(resourcesOf(listed).map((item) => item.id)).toEqual([id]);
  });

  test('an explicit record links the mail and null links none', async ({ request }) => {
    // C9
    const target = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }]);
    scratches.push(target);
    const created = await create(request, admin, `/api/${target.name}`, target.name, { title: 'about this' });
    expect(created.status, show(created)).toBe(201);
    const recordId = resourceOf(created).id;

    const key = freshKey();
    await template(request, { key, subject: 'Linked', html: '<p>Linked</p>' });
    const made = await flow(request, {
      definition: {
        startAt: 'Linked',
        states: {
          Linked: {
            type: 'task',
            tool: EMAIL_TOOL,
            parameters: { 'to.$': '$.input.linked', templateKey: key, record: { type: target.name, 'id.$': '$.input.record' } },
            resultPath: '$.linked',
            next: 'Unlinked',
          },
          Unlinked: {
            type: 'task',
            tool: EMAIL_TOOL,
            parameters: { 'to.$': '$.input.unlinked', templateKey: key, record: null },
            resultPath: '$.unlinked',
            end: true,
          },
        },
      },
    });
    const linkedTo = freshRecipient();
    const unlinkedTo = freshRecipient();
    const run = await finishedRun(
      request,
      admin,
      await launched(request, admin, made.id, { linked: linkedTo, unlinked: unlinkedTo, record: recordId }),
    );
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const output = outputOf(run) as { linked: { id: string }; unlinked: { id: string } };

    const linked = await message(request, admin, output.linked.id);
    expect(linked.relationships?.record?.data).toEqual({ type: target.name, id: storedId(recordId.slice(0, 3), recordId) });
    const unlinked = await message(request, admin, output.unlinked.id);
    expect(unlinked.relationships?.record?.data ?? null).toBeNull();

    const listed = await call(
      request,
      admin,
      'GET',
      `${MESSAGES}?filter[record]=${recordId}&filter[recordType]=${target.name}`,
    );
    expect(listed.status, show(listed)).toBe(200);
    expect(resourcesOf(listed).map((item) => item.id)).toEqual([output.linked.id]);
  });

  test.describe('on a record trigger', forSlice('p3/07'), () => {
    test('a record-triggered step links the mail to its record', async ({ request }) => {
      // C9: `record` absent takes the run's record
      const target = await scratchCollection(request, admin, [{ name: 'email', type: 'STRING' }]);
      scratches.push(target);
      const key = freshKey();
      await template(request, { key, subject: 'Opened', html: '<p>Opened</p>' });
      const made = await flow(request, {
        trigger: { type: 'record', config: { collection: target.name, changeTypes: ['CREATED'] } },
        definition: mailFlow({ 'to.$': '$.record.attributes.email', templateKey: key }),
      });
      const to = freshRecipient();
      const created = await create(request, admin, `/api/${target.name}`, target.name, { email: to });
      expect(created.status, show(created)).toBe(201);
      const recordId = resourceOf(created).id;

      const runs = await until(
        async () => {
          const listed = await call(
            request,
            admin,
            'GET',
            `/api/flow-runs?filter[collection]=${target.name}&filter[record]=${recordId}`,
          );
          expect(listed.status, show(listed)).toBe(200);
          return resourcesOf(listed).filter((item) => relatedId(item, 'flow') === made.id);
        },
        (found) => found.length > 0,
        RUN_WAIT_MS,
      );
      expect(runs, `a run of flow ${made.id}`).toHaveLength(1);
      const run = await finishedRun(request, admin, runs[0].id);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');

      const logged = await message(request, admin, String(mailOutput(run).id));
      expect(logged.relationships?.record?.data).toEqual({ type: target.name, id: storedId(recordId.slice(0, 3), recordId) });
      expect((await waitForMail(request, to)).subject).toBe('Opened');
    });
  });

  test("the step's locale picks the template's variant", async ({ request }) => {
    // C6
    const key = freshKey();
    await template(request, { key, locale: 'en', subject: 'Hello {{ name }}', html: '<p>Hello</p>', variables: stringVariables('name') });
    await template(request, { key, locale: 'de', subject: 'Hallo {{ name }}', html: '<p>Hallo</p>', variables: stringVariables('name') });
    const made = await flow(request, {
      definition: mailFlow({ 'to.$': '$.input.to', templateKey: key, 'locale.$': '$.input.locale', variables: { name: 'Ada' } }),
    });

    const german = freshRecipient();
    const de = await finishedRun(request, admin, await launched(request, admin, made.id, { to: german, locale: 'de-CH' }));
    expect(de.attributes.status, JSON.stringify(de.attributes)).toBe('SUCCEEDED');
    expect(mailOutput(de).locale, 'the language of de-CH').toBe('de');
    expect((await waitForMail(request, german)).subject).toBe('Hallo Ada');

    const french = freshRecipient();
    const fr = await finishedRun(request, admin, await launched(request, admin, made.id, { to: french, locale: 'fr' }));
    expect(fr.attributes.status, JSON.stringify(fr.attributes)).toBe('SUCCEEDED');
    expect(mailOutput(fr).locale, 'no French variant: the default').toBe('en');
    expect((await waitForMail(request, french)).subject).toBe('Hello Ada');
  });

  test('an unknown template fails the step with Notify.UnknownTemplate', async ({ request }) => {
    // R7, C11
    const made = await flow(request, {
      definition: {
        startAt: 'Mail',
        states: {
          Mail: {
            type: 'task',
            tool: EMAIL_TOOL,
            parameters: { 'to.$': '$.input.to', 'templateKey.$': '$.input.key' },
            resultPath: '$.mail',
            catch: [{ errorEquals: ['Notify.UnknownTemplate'], resultPath: '$.caught', next: 'Recovered' }],
            end: true,
          },
          Recovered: { type: 'succeed' },
        },
      },
    });
    const to = freshRecipient();
    const runId = await launched(request, admin, made.id, { to, key: freshKey() });
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const step = stepOf(await runSteps(request, admin, runId), 'Mail');
    expect(step.attributes).toMatchObject({ status: 'FAILED', caught: true });
    expect(errorNameOf(step)).toBe('Notify.UnknownTemplate');
    await expectNoMail(request, to);
  });

  test('variables the template refuses fail the step with Notify.Invalid', async ({ request }) => {
    // C5, C11
    const key = freshKey();
    await template(request, {
      key,
      subject: 'Order {{ amount }}',
      html: '<p>{{ amount }}</p>',
      variables: { type: 'object', properties: { amount: { type: 'integer' } }, required: ['amount'] },
    });
    const made = await flow(request, {
      definition: mailFlow({ 'to.$': '$.input.to', templateKey: key, 'variables.$': '$.input.variables' }),
    });
    const to = freshRecipient();
    const marker = `not-a-number-${Date.now().toString(36)}`;
    const run = await finishedRun(request, admin, await launched(request, admin, made.id, { to, variables: { amount: marker } }));
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
    const error = runError(run);
    expect(error.name).toBe('Notify.Invalid');
    expect(String(error.cause), 'the cause names the variable').toContain('/variables/amount');
    expect(String(error.cause), 'and never its value').not.toContain(marker);
    await expectNoMail(request, to);
  });

  test('a literal template is checked on save', async ({ request }) => {
    // C8
    const key = freshKey();
    await template(request, { key, subject: 'Hi {{ name }}', html: '<p>Hi {{ name }}</p>', variables: stringVariables('name') });
    const save = (parameters: Record<string, unknown>) =>
      postFlow(request, admin, { definition: mailFlow({ to: 'nobody@example.com', ...parameters }) });

    expectError(await save({ templateKey: freshKey() }), 422, 'FLOW_PARAMETERS_INVALID', `${MAIL_PARAMETERS}/templateKey`);
    expectError(
      await save({ templateKey: key, variables: { name: 'Ada', bogus: 'x' } }),
      422,
      'FLOW_PARAMETERS_INVALID',
      `${MAIL_PARAMETERS}/variables/bogus`,
    );
    expectError(await save({ templateKey: key, variables: {} }), 422, 'FLOW_PARAMETERS_INVALID', `${MAIL_PARAMETERS}/variables`);

    const dynamic = await save({ templateKey: key, variables: { 'name.$': '$.input.name' } });
    expect(dynamic.status, show(dynamic)).toBe(201);
    flows.push(resourceOf(dynamic).id);
    const dynamicKey = await save({ 'templateKey.$': '$.input.key' });
    expect(dynamicKey.status, show(dynamicKey)).toBe(201);
    flows.push(resourceOf(dynamicKey).id);
  });

  test('a template with a secret variable is refused for a flow', async ({ request }) => {
    // C7
    const key = freshKey();
    await template(request, {
      key,
      subject: 'Your link',
      html: '<p><a href="{{ link }}">open</a></p>',
      variables: { type: 'object', properties: { link: { type: 'string', 'x-kn-secret': true } }, required: ['link'] },
    });
    const literal = await postFlow(request, admin, {
      definition: mailFlow({ to: 'nobody@example.com', templateKey: key, variables: { link: 'https://example.com/x' } }),
    });
    expectError(literal, 422, 'FLOW_PARAMETERS_INVALID', `${MAIL_PARAMETERS}/templateKey`);

    const made = await flow(request, {
      definition: mailFlow({ 'to.$': '$.input.to', 'templateKey.$': '$.input.key', 'variables.$': '$.input.variables' }),
    });
    for (const [templateKey, variables] of [
      [key, { link: 'https://example.com/x' }],
      ['user.invite', { actionUrl: 'https://example.com/claim', expiresAt: '2030-01-01T00:00:00Z' }],
    ] as const) {
      const to = freshRecipient();
      const run = await finishedRun(request, admin, await launched(request, admin, made.id, { to, key: templateKey, variables }));
      expect(run.attributes.status, `${templateKey}: ${JSON.stringify(run.attributes)}`).toBe('FAILED');
      expect(runError(run).name, templateKey).toBe('Notify.Invalid');
      expect(await mailIdsTo(request, to), `no mail of ${templateKey}`).toEqual([]);
    }
  });

  test('an .invalid recipient fails delivery, not the step', async ({ request }) => {
    // R6, C10
    const { flowId } = await greeting(request);
    const to = freshRecipient('mail.invalid');
    const run = await finishedRun(request, admin, await launched(request, admin, flowId, { to, name: 'Ada', team: 'Ops' }));
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const failed = await messageIn(request, admin, String(mailOutput(run).id), ['SENT', 'FAILED']);
    expect(failed.attributes.status).toBe('FAILED');
    expect(String(failed.attributes.lastError)).toContain('RESERVED_RECIPIENT');
    await expectNoMail(request, to, 1000);
  });

  test("flow mail over the tenant's hourly cap fails with Notify.LimitExceeded", async ({ request }) => {
    // C13
    const { flowId } = await greeting(request);
    const written = await writeTenantSetting(request, admin, FLOW_CAP, 0);
    expect([200, 201], show(written)).toContain(written.status);
    try {
      // The cap reaches kn-notify through ConfigChanged: launch until a run sees it.
      let last: Resource | null = null;
      let to = '';
      const deadline = Date.now() + 30_000;
      while (Date.now() < deadline) {
        to = freshRecipient();
        last = await finishedRun(request, admin, await launched(request, admin, flowId, { to, name: 'Ada', team: 'Ops' }));
        if (last.attributes.status === 'FAILED') break;
      }
      expect(last, 'a run').not.toBeNull();
      const run = last as Resource;
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
      expect(runError(run).name).toBe('Notify.LimitExceeded');
      await expectNoMail(request, to);
    } finally {
      await removeTenantSetting(request, admin, FLOW_CAP);
    }
  });
});
