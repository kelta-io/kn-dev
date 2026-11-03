import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, existsSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { test } from 'node:test';
const run = promisify(execFile);
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const wrapper = path.join(root, 'authz/runtime-faults.sh');
// root is acceptance/, so the wrapper and repository project directory stay explicit.
const repo = path.resolve(root, '..');
const core = `sha256:${'a'.repeat(64)}`;
const edge = `sha256:${'b'.repeat(64)}`;
const docker = `#!/usr/bin/env node
const fs=require('node:fs'); const a=process.argv.slice(2);
fs.appendFileSync(process.env.ACTION_LOG,JSON.stringify(a)+'\\n');
const core='${core}',edge='${edge}',last=a.at(-1);
if(a[0]==='compose'){
 if(a.includes('ps')){const names={'kn-core':['core-1','core-2'],'kn':['kn-1','kn-2'],'kn-authz-edge-a':['aux-a'],'kn-authz-edge-b':['aux-b'],'nats':['nats-1']}; process.stdout.write((names[last]||[]).join('\\n')+'\\n');}
 if(a.includes('rm')&&process.env.FAIL_CLEANUP==='1')process.exit(8);
}else if(a[0]==='inspect'){
 if(a.includes('{{.Image}}'))process.stdout.write(last.startsWith('aux-')?(process.env.WRONG_IMAGE?'sha256:wrong':edge):core);
 else process.stdout.write('container-'+last);
}else if(a[0]==='image'&&a[1]==='inspect'){
 const isEdge=last.includes('kn-edge')||last===edge; const id=isEdge?edge:core;
 if(a.includes('{{.Id}}'))process.stdout.write(id);
 else process.stdout.write([JSON.stringify(id),JSON.stringify(['candidate@sha256:'+ 'c'.repeat(64)]),JSON.stringify(process.env.MISSING_LABEL?null:'https://github.com/kelta-io/'+(isEdge?'kn-edge':(process.env.AUTHZ_TOPOLOGY==='all-in-one'?'kn-dev':'kn-core'))),JSON.stringify('d'.repeat(40))].join(' '));
}
`;
async function fixture(body, changes={}) {
 const dir=mkdtempSync(path.join(os.tmpdir(),'kn-authz-wrapper-')); const bin=path.join(dir,'bin');mkdirSync(bin);
 writeFileSync(path.join(bin,'docker'),docker,{mode:0o755});
 const log=path.join(dir,'actions.jsonl'), graph=path.join(dir,'graph.json');
 const env={...process.env,PATH:bin+path.delimiter+process.env.PATH,ACTION_LOG:log,GRAPH_FILE:graph,
  AUTHZ_TOPOLOGY:'split',COMPOSE:`docker compose -p authz-fixture --project-directory ${repo}`,
  AUTHZ_TENANT:'fixture',ALLOW_MUTATION:'1',KN_CORE_IMAGE:'kn-core@sha256:'+ 'c'.repeat(64),
  KN_IMAGE:'kn@sha256:'+ 'c'.repeat(64),KN_EDGE_IMAGE:'kn-edge@sha256:'+ 'e'.repeat(64),...changes};
 try {await body({dir,log,graph,env});} finally {rmSync(dir,{recursive:true,force:true});}
}
const actions=(file)=>existsSync(file)?readFileSync(file,'utf8').trim().split('\n').filter(Boolean).map(JSON.parse):[];

test('fault wrapper list discovery has no image/container side effects or required runtime inputs',async()=>{
 await fixture(async({env,log})=>{
  const {stdout}=await run('bash',[wrapper,'--',process.execPath,'-e',"process.stdout.write('listed')",'--','--list'],{env:{PATH:env.PATH,ACTION_LOG:log}});
  assert.equal(stdout,'listed');assert.deepEqual(actions(log),[]);
 });
});
test('split pairs exact candidate images, retains only public graph metadata, and always cleans up',async()=>{
 await fixture(async({env,log,graph})=>{
  await run('bash',[wrapper,'--',process.execPath,'-e',"require('node:fs').writeFileSync(process.env.GRAPH_FILE,process.env.AUTHZ_RUNTIME_GRAPH)"],{env});
  const value=JSON.parse(readFileSync(graph,'utf8'));
  assert.deepEqual(value.paths,[{edge:'aux-a',core:'core-1'},{edge:'aux-b',core:'core-2'}]);
  assert.equal(value.nodes.length,4);assert.ok(value.nodes.every(n=>n.source&&n.revision.length===40));
  assert.ok(!JSON.stringify(value).includes('Config.Env'));
  const calls=actions(log);assert.ok(calls.some(a=>a.includes('up')&&a.includes('--no-build')));
  assert.ok(calls.some(a=>a[0]==='start'&&a[1]==='nats-1'));
  assert.ok(calls.some(a=>a.includes('rm')&&a.includes('kn-authz-edge-a')&&a.includes('kn-authz-edge-b')));
 });
});
test('all-in-one records two existing paired kn paths without auxiliary services',async()=>{
 await fixture(async({env,log,graph})=>{
  await run('bash',[wrapper,'--',process.execPath,'-e',"require('node:fs').writeFileSync(process.env.GRAPH_FILE,process.env.AUTHZ_RUNTIME_GRAPH)"],{env});
  const value=JSON.parse(readFileSync(graph,'utf8'));
  assert.deepEqual(value.paths,[{edge:'kn-1',core:'kn-1'},{edge:'kn-2',core:'kn-2'}]);
  assert.equal(value.nodes.length,2);assert.ok(!actions(log).some(a=>a.includes('up')||a.includes('rm')));
 },{AUTHZ_TOPOLOGY:'all-in-one'});
});
test('missing candidate source labels refuse auxiliary startup before running any test command',async()=>{
 await fixture(async({env,log,graph})=>{
  await assert.rejects(run('bash',[wrapper,'--',process.execPath,'-e',"require('node:fs').writeFileSync(process.env.GRAPH_FILE,'ran')"],{env}), {stderr:/candidate source\/revision labels missing or mismatched/});
  assert.equal(existsSync(graph),false);assert.ok(!actions(log).some(a=>a.includes('up')));
 },{MISSING_LABEL:'1'});
});
test('runtime image mismatch refuses requests and removes the project-scoped auxiliaries',async()=>{
 await fixture(async({env,log,graph})=>{
  await assert.rejects(run('bash',[wrapper,'--',process.execPath,'-e',"require('node:fs').writeFileSync(process.env.GRAPH_FILE,'ran')"],{env}), {stderr:/auxiliary image differs from candidate/});
  assert.equal(existsSync(graph),false);assert.ok(actions(log).some(a=>a.includes('rm')));
 },{WRONG_IMAGE:'1'});
});
test('command failures preserve their exit code and cleanup failure prevents a passing wrapper',async()=>{
 await fixture(async({env,log})=>{
  await assert.rejects(run('bash',[wrapper,'--',process.execPath,'-e','process.exit(7)'],{env}),{code:7});
  assert.ok(actions(log).some(a=>a.includes('rm')));
 });
 await fixture(async({env})=>{
  await assert.rejects(run('bash',[wrapper,'--',process.execPath,'-e','process.exit(0)'],{env}), {stderr:/cleanup failed; the run cannot pass/});
 },{FAIL_CLEANUP:'1'});
});
