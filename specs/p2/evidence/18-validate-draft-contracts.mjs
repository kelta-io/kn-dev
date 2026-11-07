// Draft schema diagnostics only; no runtime admission or implementation claim.
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import assert from 'node:assert/strict';
const require = createRequire(import.meta.url);
const { default: Ajv } = require(resolve(process.argv[2], 'ajv/dist/2020.js'));
const schema = JSON.parse(readFileSync(new URL('../fixtures/18-admission-contract.schema.json', import.meta.url)));
const validate = new Ajv({ strict: true, allErrors: true }).compile(schema);
const id = '11111111-1111-4111-8111-111111111111';
const base = { contextId:id, sequence:1, closedThrough:0, policyRevision:'a'.repeat(64), timeoutMs:250, method:'GET', surface:'app', path:'/api/me' };
const good = [
 {kind:'context-create',incarnationId:id},
 {kind:'context-renew',contextId:id},
 {kind:'context',contextId:id,clockEpoch:id,lifetimeMs:60000,window:4096,renewAfterMs:20000},
 {...base,kind:'preauth',clientIp:'203.0.113.1',loginGet:false,patLookup:false},
 {...base,kind:'postauth',tenantId:id,userId:id},
 {kind:'close-through',contextId:id,realm:{kind:'ip'},closedThrough:10},
 {kind:'close-through',contextId:id,realm:{kind:'tenant',tenantId:id},closedThrough:10},
 {kind:'decision',phase:'postauth',realm:{kind:'tenant',tenantId:id},contextId:id,sequence:1,policyRevision:'a'.repeat(64),decision:'deny',limitingKey:'tenant',burst:1,remaining:0,retryAfterMs:1000},
];
good.push({kind:'recovery-evidence',generation:id,stage:'draining',reason:'unknown-clock-continuity',clockEpoch:id,ledgerGeneration:id,headsScanned:100,scanComplete:true,maxDebtNs:{numerator:'1000000000',denominator:'1'},conservativeElapsedNs:{numerator:'500000000',denominator:'1'},oldDispatchesFenced:true});
good.push({...good[7],decision:'allow',limitingKey:'none',remaining:0,retryAfterMs:null});
good.push({...good[7],burst:0,retryAfterMs:null});
good.push({...good[7],phase:'preauth',realm:{kind:'ip'},limitingKey:'pat-ip'});
good.push({...base,kind:'guest',method:'POST',tenantId:id});
good.push({...good[7],limitingKey:'guest-records'});
const bad = [
 {...good[0], rate:1000000},
 {...good[3], sequence:0},
 {...good[3], sequence:9007199254740992},
 {...good[3],timeoutMs:5001},
 {...good[3],path:'/'+ 'a'.repeat(4096)},
 {...good[3],kind:'postauth'},
 {...good[3],patLookup:undefined},
 {...good[4],patLookup:false},
 {...good[4],clientIp:'203.0.113.1'},
 {...good[5],realm:{kind:'tenant'}},
 {...good[7],retryAfterMs:0},
 {...good[2],window:4097},
 {...good[8],maxDebtNs:{numerator:'1',denominator:'0'}},
 {...good[8],reason:'slow-sql'},
 {...good[7],decision:'allow'},
 {...good[7],limitingKey:'none'},
 {...good[7],remaining:1},
 {...good[7],burst:0},
 {...good[7],burst:null},
 {...good[7],retryAfterMs:null},
 {...good[7],phase:'preauth'},
 {...good[7],realm:{kind:'ip'}},
 {...good[7],phase:'preauth',realm:{kind:'ip'}},
 {...base,kind:'guest',tenantId:id,userId:id},
 {...base,kind:'guest'},
 {...good[7],phase:'preauth',realm:{kind:'ip'},limitingKey:'guest-calls'},
];
for (const [i,v] of good.entries()) assert.equal(validate(v),true,`positive${i}: ${JSON.stringify(validate.errors)}`);
for (const [i,v] of bad.entries()) assert.equal(validate(v),false,`negative${i}`);
console.log(`${good.length} positive + ${bad.length} negative draft shape checks passed; relational/auth/state semantics require implementation tests.`);
