import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { request as https } from 'node:https';
import { after, before, test } from 'node:test';
import { createStandIn } from '../server.mjs';

const ca = readFileSync(new URL('../certs/ca.test-only.pem', import.meta.url));
let fixture, admin;
const listen = (server) => new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));

before(async () => {
  fixture = createStandIn();
  await Promise.all([listen(fixture.admin), listen(fixture.provider)]);
  admin = `http://127.0.0.1:${fixture.admin.address().port}/_admin/cases`;
});
after(() => {
  fixture.admin.close();
  fixture.provider.close();
});

async function configure(tag, controls) {
  const response = await fetch(`${admin}/${tag}`, { method: 'PUT', body: JSON.stringify(controls) });
  assert.equal(response.status, 200);
}

function provider(path, messages, headers = {}, query = '') {
  return new Promise((resolve, reject) => {
    const req = https({
      hostname: '127.0.0.1', port: fixture.provider.address().port,
      servername: 'llm.stand-in.test', ca, path: path + query, method: 'POST',
      headers: { 'content-type': 'application/json', ...headers },
    }, (response) => {
      const chunks = [];
      response.on('data', (chunk) => chunks.push(chunk));
      response.on('end', () => resolve({ status: response.statusCode, body: JSON.parse(Buffer.concat(chunks)) }));
      response.on('error', reject);
    });
    req.on('error', reject);
    req.end(JSON.stringify({ messages }));
  });
}
const prompt = (tag) => [{ role: 'user', content: `[acc:${tag}]` }];

test('both protocols return scripted JSON and their own usage fields', async () => {
  await configure('chat', { output: { answer: 'x' }, usage: { input: 7, output: 8 } });
  const chat = await provider('/v1/chat/completions', prompt('chat'));
  assert.deepEqual(chat.body.usage, { prompt_tokens: 7, completion_tokens: 8 });
  assert.deepEqual(JSON.parse(chat.body.choices[0].message.content), { answer: 'x' });
  await configure('messages', { finishReason: 'max_tokens', output: { answer: 'y' } });
  const messages = await provider('/v1/messages', [], { 'x-acc-tag': 'messages' });
  assert.equal(messages.body.stop_reason, 'max_tokens');
  assert.deepEqual(JSON.parse(messages.body.content[0].text), { answer: 'y' });
});

test('a per-tag failure budget is consumed before a successful response', async () => {
  await configure('fail', { status: 429, failTimes: 2, output: { answer: 'ok' } });
  assert.equal((await provider('/v1/messages', prompt('fail'))).status, 429);
  assert.equal((await provider('/v1/messages', prompt('fail'))).status, 429);
  assert.equal((await provider('/v1/messages', prompt('fail'))).status, 200);
});

test('a list of outputs answers one call each, and the last one stays', async () => {
  await configure('list', { status: 429, failTimes: 1, outputs: [{ answer: 'first' }, { answer: 'second' }] });
  const answers = [];
  assert.equal((await provider('/v1/chat/completions', prompt('list'))).status, 429);
  for (let n = 0; n < 3; n += 1) {
    const { body } = await provider('/v1/chat/completions', prompt('list'));
    answers.push(JSON.parse(body.choices[0].message.content).answer);
  }
  assert.deepEqual(answers, ['first', 'second', 'second']);
  const refused = await fetch(`${admin}/list`, { method: 'PUT', body: JSON.stringify({ outputs: [] }) });
  assert.equal(refused.status, 400);
});

test('a call aside has its own answer and leaves the list as it is', async () => {
  await configure('aside', { aside: { system: 'You choose', output: { names: ['a'] } }, outputs: [{ answer: 'first' }, { answer: 'second' }] });
  const ask = async (system) => {
    const { body } = await provider('/v1/chat/completions', [{ role: 'system', content: system }, ...prompt('aside')]);
    return JSON.parse(body.choices[0].message.content);
  };
  assert.deepEqual(await ask('You choose. Say which.'), { names: ['a'] });
  assert.deepEqual(await ask('You write.'), { answer: 'first' });
  assert.deepEqual(await ask('You choose. Say which.'), { names: ['a'] });
  assert.deepEqual(await ask('You write.'), { answer: 'second' });
  const recorded = await (await fetch(`${admin}/aside`)).json();
  assert.equal(recorded.requests.length, 2);
  assert.equal(recorded.asides.length, 2);
  const refused = await fetch(`${admin}/aside`, { method: 'PUT', body: JSON.stringify({ aside: {} }) });
  assert.equal(refused.status, 400);
});

test('delay, query and credential echo are observable only through the test fixture', async () => {
  await configure('echo', { delayMs: 30, echoAuthorization: true });
  const before = performance.now();
  const answer = await provider('/v1/chat/completions', prompt('echo'), { authorization: 'Bearer fixture-only' }, '?sample=1');
  assert.ok(performance.now() - before >= 25);
  assert.equal(JSON.parse(answer.body.choices[0].message.content).answer, 'Bearer fixture-only');
  const recorded = await (await fetch(`${admin}/echo`)).json();
  assert.equal(recorded.requests[0].query, '?sample=1');
  assert.equal(recorded.requests[0].headers.authorization, 'Bearer fixture-only');
  await fetch(`${admin}/echo`, { method: 'DELETE' });
  assert.equal((await provider('/v1/chat/completions', prompt('echo'))).status, 404);
});
