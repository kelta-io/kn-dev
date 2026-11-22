// The echo API (spec p6/10 C20), as acceptance/automation/support/apis.ts drives it: `/echo/**` on
// the hosts api.stand-in.test and api-private.stand-in.test, and the admin route that reads what it got.

import assert from 'node:assert/strict';
import https from 'node:https';
import { after, before, describe, test } from 'node:test';

import { CA, makeRepo, start } from './helpers.mjs';

let stand;
before(async () => {
  stand = await start();
});
after(async () => {
  await stand.close();
});

const loopback = (_host, options, callback) =>
  options?.all ? callback(null, [{ address: '127.0.0.1', family: 4 }]) : callback(null, '127.0.0.1', 4);

let counter = 0;
const newTag = () => {
  counter += 1;
  return `acc-tag-${process.pid}-${counter}`;
};

/**
 * Calls the HTTPS listener as `host` with the raw `path`; resolves `{status, headers, bytes, text,
 * json}` (`json` null when the answer does not parse).
 */
function echo(method, path, { host = 'api.stand-in.test', tag, body, headers = {} } = {}) {
  return new Promise((resolve, reject) => {
    const all = { ...headers };
    if (tag !== undefined) all['x-acc-tag'] = tag;
    if (body !== undefined) all['content-length'] = Buffer.byteLength(body);
    const req = https.request(
      { hostname: host, port: stand.ports.httpsPort, path, method, headers: all, ca: CA, lookup: loopback, agent: false },
      (res) => {
        const chunks = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => {
          const bytes = Buffer.concat(chunks);
          const text = bytes.toString('utf8');
          let json = null;
          try {
            json = JSON.parse(text);
          } catch {
            json = null;
          }
          resolve({ status: res.statusCode, headers: res.headers, bytes, text, json });
        });
      },
    );
    req.on('error', reject);
    req.end(body);
  });
}

const sentWith = async (tag) => {
  const read = await stand.admin('GET', `/_admin/echo/requests?tag=${encodeURIComponent(tag)}`);
  assert.equal(read.status, 200);
  assert.ok(Array.isArray(read.body.requests), '{requests: [...]}');
  return read.body.requests;
};

describe('the echo answer', () => {
  test('answers the method, the raw path, the parsed query, the headers and the body', async () => {
    const tag = newTag();
    const got = await echo('POST', '/echo/items/a%2Fb%3Fc%23d?tags=a&tags=b&one=1', {
      tag,
      body: JSON.stringify({ name: 'x' }),
      headers: { 'content-type': 'application/json', 'X-Custom': 'Value' },
    });
    assert.equal(got.status, 200);
    assert.equal(got.headers['content-type'], 'application/json; charset=utf-8');
    assert.equal(got.json.method, 'POST');
    assert.equal(got.json.path, '/echo/items/a%2Fb%3Fc%23d', 'as received, not decoded');
    assert.deepEqual(got.json.query, { tags: ['a', 'b'], one: '1' });
    assert.equal(got.json.headers['x-custom'], 'Value', 'header names in lower case');
    assert.equal(got.json.headers['x-acc-tag'], tag);
    assert.deepEqual(got.json.body, { name: 'x' });
    assert.equal(Object.hasOwn(got.json, 'rawQuery'), false);
  });

  test('a body that is not JSON is text; no body is null', async () => {
    assert.equal((await echo('PUT', '/echo/x', { body: 'plain words' })).json.body, 'plain words');
    assert.equal((await echo('GET', '/echo/x')).json.body, null);
  });

  test('every method the API tool sends is answered', async () => {
    for (const method of ['GET', 'POST', 'PUT', 'PATCH', 'DELETE']) {
      const got = await echo(method, '/echo/m');
      assert.equal(got.status, 200, method);
      assert.equal(got.json.method, method);
    }
    const head = await echo('HEAD', '/echo/m');
    assert.equal(head.status, 200);
    assert.equal(head.bytes.length, 0, 'HEAD has no body');
    assert.ok(Number(head.headers['content-length']) > 0);
  });

  test('both echo names serve it; another path on them is 404', async () => {
    assert.equal((await echo('GET', '/echo', { host: 'api-private.stand-in.test' })).json.path, '/echo');
    assert.equal((await echo('GET', '/repos/acme/x')).status, 404);
    assert.equal((await echo('GET', '/echoes')).status, 404);
  });

  test('the GitHub API keeps its host: /echo there is not the echo API', async () => {
    const repo = await makeRepo(stand.admin);
    assert.equal((await stand.api('GET', `/repos/${repo.full}`, { token: repo.token })).status, 200);
    const github = await echo('GET', '/echo/x', { host: 'github-stand-in' });
    assert.equal(github.status, 404);
    assert.equal(github.json.documentation_url, 'https://docs.github.com/rest');
  });

  test('echoQuery also answers the raw query string', async () => {
    const got = await echo('GET', '/echo/q?api_key=a%2F%2B%22&echoQuery=true');
    assert.equal(got.json.rawQuery, 'api_key=a%2F%2B%22&echoQuery=true');
    assert.equal(got.json.query.api_key, 'a/+"');
    assert.equal(Object.hasOwn((await echo('GET', '/echo/q?echoQuery=false')).json, 'rawQuery'), false);
  });
});

describe('the controls', () => {
  test('status sets the answer status', async () => {
    for (const status of [201, 404, 429, 500, 503]) {
      const got = await echo('GET', `/echo/s?status=${status}`);
      assert.equal(got.status, status);
      assert.equal(got.json.path, '/echo/s');
    }
    const none = await echo('DELETE', '/echo/s?status=204');
    assert.equal(none.status, 204);
    assert.equal(none.bytes.length, 0);
  });

  test('an invalid control is 400', async () => {
    for (const query of ['status=99', 'status=abc', 'delayMs=60001', 'type=xml', 'size=-1', 'failTimes=x', 'redirect=']) {
      assert.equal((await echo('GET', `/echo/bad?${query}`)).status, 400, query);
    }
  });

  test('failTimes: only the first n requests of a tag answer the status', async () => {
    const tag = newTag();
    const statuses = [];
    for (let i = 0; i < 4; i += 1) statuses.push((await echo('GET', '/echo/f?status=503&failTimes=2', { tag })).status);
    assert.deepEqual(statuses, [503, 503, 200, 200]);
    // Another tag counts on its own.
    assert.equal((await echo('GET', '/echo/f?status=503&failTimes=1', { tag: newTag() })).status, 503);
  });

  test('delayMs waits before answering', async () => {
    const started = Date.now();
    const got = await echo('GET', '/echo/d?delayMs=300');
    assert.equal(got.status, 200);
    assert.ok(Date.now() - started >= 290, `answered after ${Date.now() - started} ms`);
  });

  test('type sets the content type', async () => {
    const text = await echo('GET', '/echo/t?type=text');
    assert.equal(text.headers['content-type'], 'text/plain; charset=utf-8');
    assert.equal(text.json, null, 'not JSON');
    assert.match(text.text, /^GET \/echo\/t\n/);
    const binary = await echo('GET', '/echo/t?type=binary');
    assert.equal(binary.headers['content-type'], 'application/octet-stream');
    const json = await echo('GET', '/echo/t?type=json');
    assert.equal(json.headers['content-type'], 'application/json; charset=utf-8');
  });

  test('size pads the answer by that many bytes', async () => {
    const plain = await echo('GET', '/echo/p');
    const padded = await echo('GET', '/echo/p?size=2097152');
    assert.ok(padded.bytes.length >= 2 * 1024 * 1024, `${padded.bytes.length} bytes`);
    assert.equal(padded.json.padding.length, 2097152);
    assert.ok(plain.bytes.length < 4096);
    for (const type of ['text', 'binary']) {
      const other = await echo('GET', `/echo/p?type=${type}&size=1000`);
      assert.ok(other.bytes.length >= 1000, type);
    }
  });

  test('redirect answers 302 with the location', async () => {
    const tag = newTag();
    const got = await echo('GET', '/echo/items/1?redirect=%2Fecho%2Fitems%2F2', { tag });
    assert.equal(got.status, 302);
    assert.equal(got.headers.location, '/echo/items/2');
    assert.deepEqual((await sentWith(tag)).map((r) => r.path), ['/echo/items/1'], 'nothing follows it');
  });
});

describe('the record', () => {
  test('keeps each tagged request, query and headers included, oldest first', async () => {
    const tag = newTag();
    await echo('GET', '/echo/r/1?tags=a&tags=b', { tag, headers: { authorization: 'Bearer t' } });
    await echo('POST', '/echo/r/2', { tag, body: '{"n":2}' });
    await echo('GET', '/echo/r/other', { tag: newTag() });
    await echo('GET', '/echo/r/untagged');
    const sent = await sentWith(tag);
    assert.deepEqual(
      sent.map((r) => [r.method, r.path]),
      [
        ['GET', '/echo/r/1'],
        ['POST', '/echo/r/2'],
      ],
    );
    assert.deepEqual(Object.keys(sent[0]).sort(), ['body', 'headers', 'method', 'path', 'query']);
    assert.deepEqual(sent[0].query.tags, ['a', 'b']);
    assert.equal(sent[0].headers.authorization, 'Bearer t');
    assert.equal(sent[0].body, null);
    assert.deepEqual(sent[1].body, { n: 2 });
  });

  test('a request is recorded even when its answer is delayed or fails', async () => {
    const tag = newTag();
    await echo('GET', '/echo/r?status=500', { tag });
    await echo('GET', '/echo/r?status=99', { tag });
    assert.equal((await sentWith(tag)).length, 2);
  });

  test('an unknown tag has no requests; the tag is required', async () => {
    assert.deepEqual(await sentWith(newTag()), []);
    assert.equal((await stand.admin('GET', '/_admin/echo/requests')).status, 400);
    assert.equal((await echo('GET', '/_admin/echo/requests?tag=x')).status, 404, 'not on the HTTPS listener');
  });

  test('reset forgets the record and the failTimes counts', async () => {
    const local = await start();
    try {
      const tag = newTag();
      const call = (path) =>
        new Promise((resolve, reject) => {
          const req = https.request(
            {
              hostname: 'api.stand-in.test',
              port: local.ports.httpsPort,
              path,
              headers: { 'x-acc-tag': tag },
              ca: CA,
              lookup: loopback,
              agent: false,
            },
            (res) => {
              res.resume();
              res.on('end', () => resolve(res.statusCode));
            },
          );
          req.on('error', reject);
          req.end();
        });
      assert.equal(await call('/echo/x?status=503&failTimes=1'), 503);
      assert.equal((await local.admin('POST', '/_admin/reset')).status, 204);
      const read = await local.admin('GET', `/_admin/echo/requests?tag=${tag}`);
      assert.deepEqual(read.body, { requests: [] });
      assert.equal(await call('/echo/x?status=503&failTimes=1'), 503, 'counted afresh');
    } finally {
      await local.close();
    }
  });
});
