/**
 * What an assistant's draft of a report schedule does, in words (kn-dev spec p11/06 R31): when, what,
 * to whom, and whether it is a copy of the person's own figures. Built from the request `kelta approve`
 * sends, never from the agent's note.
 */

const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
const NICKNAMES: Record<string, string> = {
  '@hourly': '0 * * * *',
  '@daily': '0 0 * * *',
  '@weekly': '0 0 * * 0',
  '@monthly': '0 0 1 * *',
  '@yearly': '0 0 1 1 *',
};
const CHANNELS: Record<string, string> = { email: 'mail', 'in-app': 'inbox', push: 'push' };

type Members = Record<string, unknown>;
/** The name of a record as the person reads it, or its id. */
export type NameOf = (collection: string, id: string) => Promise<string>;

const members = (value: unknown): Members =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Members) : {};
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);
/** An agent's text on one line of its own, so that it cannot pass for one of Kelta's. */
const quoted = (value: unknown): string => JSON.stringify(String(value));

/** A cron in words; one that is none of the usual ones is shown as it is written. */
export function cronWords(raw: string): string {
  const written = `at the times of the cron expression ${quoted(raw)}`;
  const [minute, hour, day, month, weekday, more] = (NICKNAMES[raw.trim()] ?? raw.trim()).split(/\s+/);
  const number = (text: string | undefined, most: number): number | null =>
    text !== undefined && /^\d{1,2}$/.test(text) && Number(text) <= most ? Number(text) : null;
  const at = number(minute, 59);
  if (more !== undefined || weekday === undefined || at === null) return written;
  const pad = (n: number) => String(n).padStart(2, '0');
  if (hour === '*' && day === '*' && month === '*' && weekday === '*') return `every hour, at ${pad(at)} past`;
  const h = number(hour, 23);
  if (h === null) return written;
  const time = `at ${pad(h)}:${pad(at)}`;
  if (day === '*' && month === '*') {
    if (weekday === '*') return `every day ${time}`;
    if (/^(1-5|MON-FRI)$/i.test(weekday)) return `every weekday (Monday to Friday) ${time}`;
    const on = number(weekday, 7);
    return on === null ? written : `every ${DAYS[on]} ${time}`;
  }
  const date = number(day, 31);
  if (date === null || date === 0 || weekday !== '*') return written;
  if (month === '*') return `on day ${date} of every month ${time}`;
  return month === '1,4,7,10' ? `on day ${date} of January, April, July and October ${time}` : written;
}

async function recipientWords(raw: unknown, nameOf: NameOf): Promise<string> {
  const to = members(raw);
  const id = String(to.id ?? '');
  if (to.kind === 'user') return nameOf('users', id);
  if (to.kind === 'profile') return `everyone with the profile ${await nameOf('profiles', id)}`;
  if (to.kind === 'node') {
    return `everyone at ${await nameOf('org-nodes', id)}${to.includeBelow === true ? ' and below' : ''}`;
  }
  if (to.kind === 'address') return `the outside address ${quoted(to.address)}`;
  if (to.kind === 'chat') return `the chat channel ${quoted(to.target)}`;
  return quoted(JSON.stringify(raw));
}

/** A condition in words; its amounts and names are the draft's. */
function conditionWords(raw: unknown): string {
  const condition = members(raw);
  const dataset = quoted(condition.dataset);
  if (condition.is === 'notEmpty') return `Only when ${dataset} holds anything.`;
  const is: Record<string, string> = {
    above: 'is above',
    below: 'is below',
    risesBy: 'rises by at least (a share of the period before)',
    fallsBy: 'falls by at least (a share of the period before)',
  };
  const of = condition.of === 'anyGroup' ? 'any one group' : 'the total';
  return `Only when ${of} of ${quoted(condition.value)} in ${dataset} ${is[String(condition.is)] ?? quoted(condition.is)} ${quoted(condition.amount)}.`;
}

/** The lines of a `createReportSchedule` body, or null when the body is not one. */
export async function scheduleWords(body: unknown, nameOf: NameOf): Promise<string[] | null> {
  const data = members(members(body).data);
  const schedule = members(data.attributes);
  const report = members(members(members(data.relationships).report).data).id;
  if (typeof schedule.cron !== 'string' || typeof report !== 'string') return null;
  const lines = [
    `Sends the report ${await nameOf('reports', report)} ${cronWords(schedule.cron)}, in the time zone ${quoted(schedule.timeZone)}.`,
  ];
  const recipients = list(schedule.recipients);
  if (recipients.length === 0) lines.push('To you alone.');
  else {
    lines.push('To:');
    for (const to of recipients) lines.push(`  ${await recipientWords(to, nameOf)}`);
  }
  lines.push(
    schedule.data === 'copy'
      ? "A COPY OF YOURS: it shows figures from YOUR records to everyone named here, also to those who can't open them."
      : 'Everyone gets their own figures, from the records they can open.',
  );
  const channels = list(schedule.channels).map((c) => CHANNELS[String(c)] ?? quoted(c));
  const files = list(schedule.attach).map((a) => String(members(a).format).toUpperCase());
  if (channels.length > 0) lines.push(`By ${channels.join(', ')}.`);
  if (files.length > 0) lines.push(`With files: ${files.join(', ')}.`);
  if (schedule.condition !== undefined && schedule.condition !== null) {
    lines.push(conditionWords(schedule.condition));
  }
  lines.push(schedule.active === false ? 'It is saved paused.' : 'It starts as soon as you approve it.');
  return lines;
}
