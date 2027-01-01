/**
 * P11.05 — a report file by mail (kn-dev spec specs/p11/05-paper-and-files.md §6, R20–R26). What only
 * core may do, and how the file is fetched again at each attempt, are kn-notify's own tests.
 *
 * The mail goes to the administrator's own address, so a mail is found by what it holds: the file's
 * name, which has this run's prefix, or the link with the file's id. MAILPIT_URL is required.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, create, dropScratch, resourceOf, resourcesOf, scratchCollection, show, until, type Resource, type Scratch } from '../support/api';
import { attachmentOf, MAIL_TIMEOUT_MS, newestMailsTo, type MailWithFiles } from '../support/mail';
import { removeTenantSetting, writeTenantSetting } from '../support/retention';
import { forSlice } from '../support/slices';

const LARGEST = 'notify.email.max-attachment-bytes';

test.describe('P11.05 a report file by mail', forSlice('p11/05'), () => {
  const prefix = `acc_p1105m_${Date.now().toString(36)}`;
  let jobs: Scratch | null = null;
  let report = '';
  let address = '';

  test.beforeAll(async ({ request }) => {
    test.setTimeout(180_000);
    jobs = await scratchCollection(request, admin, [{ name: 'region', type: 'STRING' }]);
    const definition = {
      schemaVersion: 1,
      datasets: [{ key: 'regions', title: 'Regions', collection: jobs.name, rows: [{ key: 'region', field: 'region' }], values: [{ key: 'n', fn: 'count' }] }],
    };
    const saved = await create(request, admin, '/api/reports', 'reports', { displayName: `${prefix} Große Übersicht`, definition });
    expect(saved.status, show(saved)).toBe(201);
    report = resourceOf(saved).id;
    address = String(resourceOf(await call(request, admin, 'GET', '/api/me')).attributes.email);
  });

  test.afterAll(async ({ request }) => {
    await removeTenantSetting(request, admin, LARGEST);
    if (report !== '') await call(request, admin, 'DELETE', `/api/reports/${report}`);
    await dropScratch(request, admin, jobs);
  });

  /** A PDF of the report that is mailed once it is made; its id and its name. */
  async function mailed(request: APIRequestContext): Promise<Resource> {
    const asked = await call(request, admin, 'POST', '/api/report-files', { data: {
      type: 'report-files', attributes: { format: 'pdf', emailMe: true }, relationships: { report: { data: { type: 'reports', id: report } } },
    } });
    expect(asked.status, show(asked)).toBe(202);
    const path = `/api/report-files/${resourceOf(asked).id}`;
    return until(async () => resourceOf(await call(request, admin, 'GET', path)),
      ({ attributes }) => attributes.mailed === true || attributes.status === 'failed', MAIL_TIMEOUT_MS);
  }

  const mailWith = (request: APIRequestContext, id: string): Promise<MailWithFiles | undefined> =>
    until(async () => (await newestMailsTo(request, address)).find((mail) => `${mail.html}${mail.text}`.includes(id)), (mail) => mail !== undefined, MAIL_TIMEOUT_MS);

  /** The caller's own inbox row about the file. */
  async function inbox(request: APIRequestContext, id: string): Promise<Resource | undefined> {
    const rows = await call(request, admin, 'GET', '/api/notifications?page[size]=50&sort=-createdAt');
    expect(rows.status, show(rows)).toBe(200);
    return resourcesOf(rows).find((row) => JSON.stringify(row.attributes).includes(id));
  }

  test('the mail has the file, the inbox a link, a large one is a link', async ({ request }) => {
    test.setTimeout(180_000);
    const file = await mailed(request);
    expect(file.attributes, JSON.stringify(file.attributes)).toMatchObject({ status: 'completed', emailMe: true, mailed: true });
    const mail = await mailWith(request, file.id);
    expect(mail?.to).toEqual([address]);
    // The title is a figure's neighbor: it is in the mail, not in the line a lock screen shows.
    expect(mail?.subject).not.toContain(prefix);
    expect(mail?.files.map(({ name, type }) => [name, type])).toEqual([[file.attributes.name, 'application/pdf']]);
    const bytes = await attachmentOf(request, mail?.id ?? '', mail?.files[0]?.part ?? '');
    expect(bytes.toString('latin1', 0, 5)).toBe('%PDF-');
    expect(bytes.length).toBe(file.attributes.bytes);
    const row = await until(() => inbox(request, file.id), (found) => found !== undefined, MAIL_TIMEOUT_MS);
    expect(JSON.stringify(row?.attributes)).not.toContain('%PDF');

    // Taken back before it is mailed: nothing goes. Asked for twice: one mail.
    const again = await call(request, admin, 'PATCH', `/api/report-files/${file.id}`, { data: { type: 'report-files', id: file.id, attributes: { emailMe: true } } });
    expect(again.status, show(again)).toBe(200);

    const lowered = await writeTenantSetting(request, admin, LARGEST, 10);
    expect([200, 201], show(lowered)).toContain(lowered.status);
    let linked: Resource | undefined;
    let without: MailWithFiles | undefined;
    await until(async () => {
      linked = await mailed(request);
      without = await mailWith(request, linked.id);
      return without?.files.length;
    }, (count) => count === 0, MAIL_TIMEOUT_MS * 2);
    expect(`${without?.html}`).toContain(`file=${linked?.id}`);
    expect((await newestMailsTo(request, address)).filter(({ html, text }) => `${html}${text}`.includes(file.id))).toHaveLength(1);
  });

  test('nobody attaches a file through the API', async ({ request }) => {
    const reply = await create(request, admin, '/api/notify/notifications', 'notifications-send', {
      templateKey: 'report.file_ready', attachments: [{ kind: 'report-file', id: '0192f1d0-0000-7000-8000-000000000001', name: 'x.pdf' }], // internal
    });
    expect(reply.status, show(reply)).toBe(400);
    expect(show(reply)).toContain('/data/attributes/attachments');
  });
});
