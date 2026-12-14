import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { registerHooks } from 'node:module';
import { test } from 'node:test';
// Only resolve the helper's framework-free sibling. Neither Playwright types nor its
// runtime may depend on another suite's installation.
const hooks = registerHooks({ resolve(specifier, context, next) {
  if (specifier === '../../support/credential-results' && context.parentURL?.endsWith('/auth-secret-capture.ts'))
    return next('../../support/credential-results.ts', context);
  if (specifier === '../identity/support/run-secrets' && context.parentURL?.endsWith('/credential-results.ts'))
    return next('../identity/support/run-secrets.ts', context);
  if (specifier === './run-secrets' && context.parentURL?.endsWith('/auth-secret-capture.ts'))
    return next('./run-secrets.ts', context);
  return next(specifier, context);
} });
const { captureAuthSecrets, captureForm, captureCookies, authValues } = await import('../../identity/support/auth-secret-capture.ts');
hooks.deregister();

class Context extends EventEmitter {
  closed = false;
  handler = null;
  fetched = [];
  fulfilled = [];
  async route(match, handler) { this.match = match; this.handler = handler; }
  async unroute() { this.handler = null; }
  // What the browser does for a request the route matches: the route fetches, then fulfills.
  deliver(reply, sent = { isNavigationRequest: () => false, method: () => 'POST' }) {
    assert(this.match(new URL(reply.url())), 'route must match ' + reply.url());
    return this.handler({
      request: () => sent,
      continue: async () => { this.continued = (this.continued ?? 0) + 1; },
      fetch: async (options) => { this.fetched.push(options); return reply; },
      fulfill: async ({ response }) => { this.fulfilled.push(response); },
      abort: async () => { this.aborted = true; },
    });
  }
  async cookies() { return [{ name: '__Secure-kn_rt', value: 'saved-refresh-canary' }]; }
  async close() { this.closed = true; }
}
function request(body = 'code=code-canary&code_verifier=verifier-canary&refresh_token=refresh-canary&client_secret=client%2Bsecret') {
  return { url: () => 'https://issuer.invalid/tenant/oauth2/token', postData: () => body,
    headers: () => ({ 'content-type': 'application/x-www-form-urlencoded', authorization: 'Basic '+Buffer.from('client:basic-secret-canary').toString('base64'), cookie:'kn_rt=request-cookie-canary' }) };
}
function response(body) {
  return { url: () => 'https://issuer.invalid/tenant/oauth2/token',
    headersArray: () => [{ name:'Content-Type',value:'application/json' },
      { name:'Set-Cookie', value:'kn_rt=rotated-canary; HttpOnly; Path=/' },
      { name:'Set-Cookie', value:'__Secure-kn_rt=secure-rotated-canary; Secure' }],
    body: async () => Buffer.from(await body) };
}
function fixture(run) {
  return async () => {
    const directory = mkdtempSync(path.join(tmpdir(),'kn-auth-capture-'));
    const previous = process.env.KN_GATE_SECRETS;
    process.env.KN_GATE_SECRETS = path.join(directory,'fixtures.env');
    try { await run(directory, process.env.KN_GATE_SECRETS); }
    finally { if(previous === undefined) delete process.env.KN_GATE_SECRETS; else process.env.KN_GATE_SECRETS=previous; rmSync(directory,{recursive:true,force:true}); }
  };
}
test('real event adapter drains delayed rotating responses and inventories request credentials', fixture(async (directory, file) => {
  const context = new Context();
  const capture = await captureAuthSecrets(context);
  context.emit('request', request());
  let release;
  const body = new Promise(resolve => { release = resolve; });
  void context.deliver(response(body));
  const finishing = capture.finish();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(context.closed, false);
  release(JSON.stringify({ access_token:'access-canary',id_token:'id-canary',refresh_token:'body-refresh-canary',client_secret:'response-client-secret' }));
  await finishing;
  assert.equal(context.closed,true);
  const inventory=readFileSync(file+'.minted','utf8').split('\n');
  for (const secret of ['code-canary','verifier-canary','refresh-canary','client+secret','client%2Bsecret','basic-secret-canary','request-cookie-canary','saved-refresh-canary','rotated-canary','secure-rotated-canary','access-canary','id-canary','body-refresh-canary','response-client-secret']) assert(inventory.includes(secret),secret);
  assert(!readdirSync(directory).some(name=>name.includes('.capture-') || name.endsWith('.incomplete')));
}));
test('malformed auth JSON fails closed without exposing response text and leaves scan evidence', fixture(async (directory, file) => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  await context.deliver(response('private-canary-invalid-json'));
  await assert.rejects(capture.finish(),error=>error.message==='authentication secret capture incomplete' && !String(error).includes('private-canary'));
  assert(readdirSync(directory).some(name=>name.includes('.capture-')));
  assert(readFileSync(file+'.minted.incomplete','utf8').includes('incomplete'));
}));
test('oversized auth request and reply fail closed instead of omitting credentials', fixture(async (_directory, file) => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  context.emit('request',request('client_secret='+ 'x'.repeat(65536)));
  await context.deliver(response('x'.repeat(65537)));
  await assert.rejects(capture.finish(),/authentication secret capture incomplete/);
  assert(readFileSync(file+'.minted.incomplete','utf8'));
}));
test('the page still gets its response, unredirected, when the capture fails', fixture(async () => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  const reply=response('private-canary-invalid-json');
  await context.deliver(reply);
  assert.deepEqual(context.fetched,[{maxRedirects:0}]);
  assert.deepEqual(context.fulfilled,[reply]);
  await assert.rejects(capture.finish(),error=>error.reasons.length===1 && /^response-body/.test(error.reasons[0]) && !String(error.reasons).includes('private-canary'));
}));
test('a page load stays on the network, and its redirect and cookies are still captured', fixture(async (_directory, file) => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  const sent={ isNavigationRequest:()=>true, method:()=>'GET' };
  const reply={ url:()=>'https://issuer.invalid/tenant/authorize', request:()=>sent, body:async()=>assert.fail('a page load has no body to read'),
    headersArray:async()=>[{ name:'Location', value:'https://app.invalid/tenant/auth/callback?code=navigation-code-canary' },{ name:'Set-Cookie', value:'kn_rt=navigation-cookie-canary; HttpOnly' }] };
  await context.deliver(reply,sent);
  assert.equal(context.continued,1);
  assert.deepEqual(context.fetched,[]);
  assert.deepEqual(context.fulfilled,[]);
  context.emit('response',reply);
  await capture.finish();
  const names=readdirSync(path.dirname(file)).map(name=>readFileSync(path.join(path.dirname(file),name),'utf8')).join('');
  assert.match(names,/navigation-code-canary/);
  assert.match(names,/navigation-cookie-canary/);
}));
test('a form post is still fetched and scanned by the route', fixture(async () => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  const reply=response('{}');
  await context.deliver(reply,{ isNavigationRequest:()=>true, method:()=>'POST' });
  assert.equal(context.continued,undefined);
  assert.deepEqual(context.fulfilled,[reply]);
  await capture.finish();
}));
test('portable parser canaries preserve repeated form fields, secure cookies and bounded nested secrets', () => {
  const found=[];
  captureForm('code=one&code=two&code_verifier=three',v=>found.push(v));
  captureCookies('__Secure-kn_rt=four; HttpOnly',v=>found.push(v));
  authValues({data:{attributes:{client_secret:'five'}}},v=>found.push(v));
  assert.deepEqual(found,['one','two','three','four','five']);
  assert.throws(()=>authValues({a:{a:{a:{a:{a:{a:{a:{a:{a:{}}}}}}}}}},()=>{}),/capture limit/);
});

test('unresolved response teardown is bounded and its unfinished marker blocks artifact release', fixture(async (directory) => {
  const context=new Context(); const capture=await captureAuthSecrets(context);
  void context.deliver(response(new Promise(()=>{})));
  const start=Date.now();
  await assert.rejects(capture.finish(),/authentication secret capture incomplete/);
  // The teardown gives up after 15 s (auth-secret-capture.ts); 20 s bounds it with slack.
  assert(Date.now()-start<20000);
  assert(readdirSync(directory).some(name=>name.includes('.capture-')));
}));


test('every UI test uses the captured fixture and manual context factory', () => {
  const directory = new URL('../../ui/tests/', import.meta.url);
  const inspect = (root) => {
    for (const entry of readdirSync(root, { withFileTypes: true })) {
      const file = new URL(entry.name, root);
      if (entry.isDirectory()) { inspect(new URL(entry.name+'/', root)); continue; }
      if (!entry.name.endsWith('.ts')) continue;
      const source = readFileSync(file, 'utf8');
      assert(!/import\s*\{[^}]*\btest\b[^}]*\}\s*from\s*['"]@playwright\/test['"]/s.test(source), `uncaptured UI test fixture: ${file.pathname}`);
      assert(!/\.\s*newContext\s*\(/.test(source), `uncaptured manual UI context: ${file.pathname}`);
      assert(!/\bbrowser\.\s*newPage\s*\(/.test(source), `uncaptured implicit UI context: ${file.pathname}`);
    }
  };
  inspect(directory);
});

// Setup issues the saved credentials before ordinary UI tests begin. A captured test
// fixture only in test bodies would miss this boundary.
test('UI auth setup uses the shared issuance capture fixture before saving state', () => {
  const source = readFileSync(new URL('../../ui/tests/auth.setup.ts', import.meta.url), 'utf8');
  assert.match(source, /import\s*\{\s*test\s+as\s+setup\s*\}\s*from\s*['"]\.\.\/support\/ui['"]/);
  assert.doesNotMatch(source, /from\s*['"]@playwright\/test['"]/);
  assert.equal((source.match(/await signInThroughForm\(page,/g) ?? []).length, 2);
  assert.equal((source.match(/await page\.context\(\)\.storageState\(/g) ?? []).length, 2);
});
test('PAT claim and issuer-session responses join the private browser inventory', fixture(async (directory,file)=>{
 const context=new Context();const capture=await captureAuthSecrets(context);
 await context.deliver({url:()=> 'https://api.invalid/api/me/tokens',headersArray:()=>[{name:'Content-Type',value:'application/vnd.api+json'}],body:async()=>Buffer.from(JSON.stringify({data:{type:'personal-access-tokens',attributes:{token:'browser-pat-canary'}}}))});
 await context.deliver({url:()=> 'https://issuer.invalid/tenant/claim-links',headersArray:()=>[{name:'Content-Type',value:'application/vnd.api+json'},{name:'Set-Cookie',value:'session-12345678-1234-1234-1234-123456789abc=issuer-session-canary; Path=/'}],body:async()=>Buffer.from(JSON.stringify({data:{type:'claim-links',attributes:{url:'https://issuer.invalid/claim#browser%2Bclaim'}}}))});
 await capture.finish();const inventory=readFileSync(file+'.minted','utf8').split('\n');
 for(const value of ['browser-pat-canary','issuer-session-canary','https://issuer.invalid/claim#browser%2Bclaim','browser+claim'])assert(inventory.includes(value),value);
}));
