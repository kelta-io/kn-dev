import assert from 'node:assert/strict';
import {test} from 'node:test';
import {registerHooks} from 'node:module';
import {mkdtempSync,writeFileSync,readFileSync,readdirSync,rmSync,statSync} from 'node:fs';
import {tmpdir} from 'node:os';
import path from 'node:path';
const hooks=registerHooks({resolve(specifier,context,next){
 if(specifier==='../identity/support/run-secrets'&&context.parentURL?.endsWith('/credential-command.ts'))return next('../identity/support/run-secrets.ts',context);
 return next(specifier,context);
}});
const {mintPublicToken}=await import('../../support/credential-command.ts');hooks.deregister();
async function fixture(body,run){
 const directory=mkdtempSync(path.join(tmpdir(),'kn-pkce-capture-'));const before=process.env.KN_GATE_SECRETS;
 const inventory=path.join(directory,'fixtures.env');process.env.KN_GATE_SECRETS=inventory;
 const script=path.join(directory,'command.sh');writeFileSync(script,body);
 try{await run({directory,inventory,input:{issuer:'http://issuer.invalid/t',username:'account@example.test',password:'canary-password',clientId:'canary-client',script}});}
 finally{if(before===undefined)delete process.env.KN_GATE_SECRETS;else process.env.KN_GATE_SECRETS=before;rmSync(directory,{recursive:true,force:true});}
}
const successful=`printf '%s\\n' '{"kind":"verifier","value":"canary-verifier"}' '{"kind":"code","value":"canary-code"}' '{"kind":"refresh_token","value":"canary-refresh"}' '{"kind":"kn_rt","value":"cookie+canary"}' '{"kind":"access_token","value":"canary-access"}' '{"kind":"id_token","value":"canary-id"}' >&3
printf '%s\\n' 'ACCESS_TOKEN=canary-access' 'ID_TOKEN=canary-id'
`;
test('real subprocess secret pipe registers full PKCE/token/cookie inventory before returning tokens',async()=>{
 await fixture(successful,async({directory,inventory,input})=>{
  assert.deepEqual(await mintPublicToken(input),{accessToken:'canary-access',idToken:'canary-id'});
  const values=readFileSync(inventory+'.minted','utf8').split('\n');
  for(const secret of ['canary-password','canary-verifier','canary-code','canary-access','canary-id','canary-refresh','cookie+canary','cookie%2Bcanary'])assert(values.includes(secret));
  assert.equal(statSync(inventory+'.minted').mode&0o777,0o600);
  assert(!readdirSync(directory).some(name=>name.includes('.capture-')||name.endsWith('.incomplete')));
 });
});
test('child error diagnostics are not reflected and leave incomplete scan evidence',async()=>{
 await fixture("printf '%s' 'private-error-canary' >&2; exit 9",async({directory,input})=>{
  await assert.rejects(mintPublicToken(input),error=>error.message==='public credential fixture failed'&&!String(error).includes('private-error-canary'));
  assert(readdirSync(directory).some(name=>name.endsWith('.incomplete')));
  assert(readdirSync(directory).some(name=>name.includes('.capture-')));
 });
});
test('unregistered token output and malformed secret pipe cannot look captured',async()=>{
 for(const body of ["printf '%s\\n' 'ACCESS_TOKEN=uncaptured' 'ID_TOKEN=uncaptured'",successful+"printf '%s\\n' 'malformed-private-canary' >&3"]){
  await fixture(body,async({directory,input})=>{await assert.rejects(mintPublicToken(input),/public credential fixture failed/);assert(readdirSync(directory).some(name=>name.endsWith('.incomplete')));});
 }
});
test('bounded capture kills oversized child output without reflecting its contents',async()=>{
 await fixture("head -c 300000 /dev/zero | tr '\\0' x",async({directory,input})=>{
  await assert.rejects(mintPublicToken(input),/public credential fixture failed/);
  assert(readdirSync(directory).some(name=>name.endsWith('.incomplete')));
 });
});

test('actual HTTP capture preserves each rotating Set-Cookie even without a curl jar',async()=>{
 const source=readFileSync(new URL('../../platform/identity-token.sh',import.meta.url),'utf8');
 const http=source.match(/^http\(\) \{[\s\S]*?^\}/m)?.[0];
 const capture=source.match(/^capture_secret\(\) \{[\s\S]*?^\}/m)?.[0];
 assert(http&&capture);
 const body=`set -euo pipefail
source "${new URL('../../platform/secret-inventory.sh',import.meta.url).pathname}"
${capture}
reach() { printf '%s' "$1"; }
curl() {
  local headers='' cookie='login-cookie-canary' url="${'${!#}'}"
  while (($#)); do if [[ "$1" == -D ]]; then headers="$2"; shift; fi; shift; done
  [[ "$url" != *token ]] || cookie='rotated-token-cookie-canary'
  printf 'HTTP/1.1 200 OK\\r\\nSeT-CoOkIe: kn_rt=%s; HttpOnly; Path=/\\r\\n\\r\\n' "$cookie" > "$headers"
  printf 200
}
${http}
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT; HTTP_TIMEOUT=30
capture_secret verifier canary-verifier; capture_secret code canary-code
http "$WORK/login" GET http://issuer.invalid/login >/dev/null
http "$WORK/token" POST http://issuer.invalid/token >/dev/null
capture_secret access_token canary-access; capture_secret id_token canary-id
printf '%s\\n' 'ACCESS_TOKEN=canary-access' 'ID_TOKEN=canary-id'
`;
 await fixture(body,async({inventory,input})=>{
  await mintPublicToken(input);
  const values=readFileSync(inventory+'.minted','utf8').split('\n');
  assert(values.includes('login-cookie-canary'));
  assert(values.includes('rotated-token-cookie-canary'));
 });
});

test('native non-fd fixture path captures PKCE and all intermediate issuer cookies',async()=>{
 const {spawnSync}=await import('node:child_process');
 const {fileURLToPath}=await import('node:url');
 const source=readFileSync(new URL('../../platform/identity-token.sh',import.meta.url),'utf8');
 const http=source.match(/^http\(\) \{[\s\S]*?^\}/m)?.[0];
 const capture=source.match(/^capture_secret\(\) \{[\s\S]*?^\}/m)?.[0];assert(http&&capture);
 const body=`set -euo pipefail
unset KN_GATE_CAPTURE_FD
source "${fileURLToPath(new URL('../../platform/secret-inventory.sh',import.meta.url))}"
${capture}
reach() { printf '%s' "$1"; }
curl() {
 local headers=''
 while (($#)); do if [[ "$1" == -D ]]; then headers="$2"; shift; fi; shift; done
 printf 'HTTP/1.1 200 OK\\r\\nSet-Cookie: kn_rt=native-refresh; HttpOnly\\r\\nSet-Cookie: session-12345678-1234-1234-1234-123456789abc=native-session; HttpOnly\\r\\n\\r\\n' > "$headers"
 printf 200
}
${http}
WORK="$(mktemp -d)";trap 'rm -rf "$WORK"' EXIT;HTTP_TIMEOUT=30
capture_secret verifier native-verifier;capture_secret code native-code
http "$WORK/login" GET http://issuer.invalid/login >/dev/null
`;
 await fixture(body,async({directory,inventory,input})=>{
 const result=spawnSync(process.execPath,[fileURLToPath(new URL('../register-secret.mjs',import.meta.url)),'supervise','bash',input.script],{env:process.env,encoding:'utf8',timeout:5000});
 assert.equal(result.status,0,result.stderr);assert.equal(result.stdout,'');
 const values=readFileSync(inventory+'.minted','utf8').split('\n');for(const value of ['native-verifier','native-code','native-refresh','native-session'])assert(values.includes(value),value);
 assert(!readdirSync(directory).some(n=>n.includes('.capture-')||n.endsWith('.incomplete')));
 });
});
