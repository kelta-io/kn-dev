import assert from 'node:assert/strict';
import { test } from 'node:test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access.ts';

const collection = { id: '01900000-0000-7000-8000-000000000001', name: 'fixture_records' };
const profile = '01900000-0000-7000-8000-000000000002';
const grant = '01900000-0000-7000-8000-000000000003';
const other = '01900000-0000-7000-8000-000000000004';
const data = (type, id, attributes = {}, relationships = {}) => ({type,id,attributes,relationships});
const relation = (type, id) => ({data: {type,id}});
const me = data('principals', 'caller', {}, {profile: relation('profiles', profile)});
const settle = async (_description, check) => {
  for (let attempt = 0; attempt < 3; attempt++) if (await check()) return;
  throw new Error('bounded fixture metadata admission timed out');
};
function fixture(change = () => {}) {
  const calls = [];
  let row;
  const call = async (method, path, body) => {
    calls.push({method,path,body});
    let answer;
    if (method === 'POST') {
      row = {...body.data,id:grant};
      answer = {status:201,body:{data:structuredClone(row)}};
    } else if (method === 'DELETE') answer = {status:204,body:null};
    else {
      const value = path === '/api/me' ? me : path.startsWith('/api/profiles/') ? data('profiles',profile) :
        path.startsWith('/api/collections/') ? data('collections',collection.id,{name:collection.name}) : row;
      answer = {status:200,body:{data:structuredClone(value)}};
    }
    change(answer,method,path,calls);
    return answer;
  };
  return {call,calls};
}

test('P1 and absent opt-in issue no grant or metadata requests', async () => {
  for (const [built,access] of [[false,{canRead:true}],[true,undefined]]) {
    const f=fixture();
    assert.equal(await grantOwnedRecordAccess(f.call,settle,built,collection,access),undefined);
    assert.deepEqual(f.calls,[]);
  }
});
test('explicit capabilities bind actual current profile and owned collection with other bits false',async () => {
  const f=fixture();
  assert.equal(await grantOwnedRecordAccess(f.call,settle,true,collection,{canRead:true,canCreate:true}),grant);
  const posts=f.calls.filter(call=>call.method==='POST');
  assert.equal(posts.length,1);
  assert.deepEqual(posts[0].body,{data:{type:'profile-object-permissions',attributes:{canRead:true,canCreate:true,canEdit:false,canDelete:false},
    relationships:{profileId:relation('profiles',profile),collectionId:relation('collections',collection.id)}}});
});
for (const fault of ['missing-profile','foreign-profile-type','foreign-profile-row','foreign-collection-row','foreign-collection-name']) {
  test(`refuses ${fault} before creating any permission`,async () => {
    const f=fixture((answer,method,path)=> {
      if (method!=='GET') return;
      if(fault==='missing-profile'&&path==='/api/me') delete answer.body.data.relationships.profile;
      if(fault==='foreign-profile-type'&&path==='/api/me') answer.body.data.relationships.profile.data.type='users';
      if(fault==='foreign-profile-row'&&path.startsWith('/api/profiles/')) answer.body.data.id=other;
      if(fault==='foreign-collection-row'&&path.startsWith('/api/collections/')) answer.body.data.id=other;
      if(fault==='foreign-collection-name'&&path.startsWith('/api/collections/')) answer.body.data.attributes.name='other_records';
    });
    await assert.rejects(grantOwnedRecordAccess(f.call,settle,true,collection,{canRead:true}));
    assert.equal(f.calls.filter(call=>call.method==='POST').length,0);
  });
}
for(const fault of ['create-profile','persisted-collection','broadened-capability']) {
  test(`rejects ${fault} binding and removes only the created grant`,async()=> {
    const f=fixture((answer,method,path)=>{
      if(fault==='create-profile'&&method==='POST') answer.body.data.relationships.profileId.data.id=other;
      if(fault==='persisted-collection'&&path.includes(`/profile-object-permissions/${grant}`)&&method==='GET') answer.body.data.relationships.collectionId.data.id=other;
      if(fault==='broadened-capability'&&method==='POST') answer.body.data.attributes.canDelete=true;
    });
    await assert.rejects(grantOwnedRecordAccess(f.call,settle,true,collection,{canRead:true}),/foreign binding or capability/);
    assert.deepEqual(f.calls.filter(call=>call.method==='DELETE').map(call=>call.path),[`/api/profile-object-permissions/${grant}`]);
  });
}
test('unknown/empty capability requests fail closed before network',async()=>{
  for(const access of [{platformAdmin:true},{canRead:'yes'},{}]) {
    const f=fixture(); await assert.rejects(grantOwnedRecordAccess(f.call,settle,true,collection,access)); assert.deepEqual(f.calls,[]);
  }
});
test('self-invalidation waits only on reads and never repeats the grant create',async()=>{
  let reads=0;
  const f=fixture((answer,method,path)=>{
    if(method==='GET'&&path.includes('/profile-object-permissions/')&&reads++===0) {answer.status=503;answer.body=null;}
  });
  await grantOwnedRecordAccess(f.call,settle,true,collection,{canRead:true});
  assert.equal(reads,2);assert.equal(f.calls.filter(call=>call.method==='POST').length,1);
  await releaseOwnedRecordAccess(f.call,settle,grant);
  assert.deepEqual(f.calls.slice(-2).map(({method,path})=>[method,path]),[['DELETE',`/api/profile-object-permissions/${grant}`],['GET','/api/me']]);
});
test('cleanup errors are retained alongside verification failure',async()=>{
  const f=fixture((answer,method)=>{
    if(method==='POST') answer.body.data.attributes.canDelete=true;
    if(method==='DELETE') answer.status=403;
  });
  await assert.rejects(grantOwnedRecordAccess(f.call,settle,true,collection,{canRead:true}),error=>error instanceof AggregateError&&error.errors.length===2);
});

test('another actual caller may receive only explicit read/create through the normal admin writer',async()=>{
  const beneficiaryCalls=[];
  const beneficiary=async(method,path)=>{beneficiaryCalls.push([method,path]);return {status:200,body:{data:{...me,relationships:{profile:relation('profiles',other)}}}};};
  const operator=fixture((answer,method,path)=>{if(method==='GET'&&path.startsWith('/api/profiles/'))answer.body.data.id=other;});
  await grantOwnedRecordAccess(operator.call,settle,true,collection,{canRead:true,canCreate:true},beneficiary);
  assert.deepEqual(beneficiaryCalls,[['GET','/api/me']]);
  const posted=operator.calls.find(call=>call.method==='POST').body.data;
  assert.equal(posted.relationships.profileId.data.id,other);
  assert.deepEqual(posted.attributes,{canRead:true,canCreate:true,canEdit:false,canDelete:false});
});
test('a foreign beneficiary that ordinary admin metadata cannot read is refused before writes',async()=>{
  const beneficiary=async()=>({status:200,body:{data:{...me,relationships:{profile:relation('profiles',other)}}}});
  const operator=fixture((answer,method,path)=>{if(method==='GET'&&path.startsWith('/api/profiles/')){answer.status=404;answer.body={errors:[]};}});
  await assert.rejects(grantOwnedRecordAccess(operator.call,settle,true,collection,{canRead:true},beneficiary),/HTTP404|HTTP 404/);
  assert.equal(operator.calls.filter(call=>call.method==='POST').length,0);
});
test('requested capability bits are fixed before asynchronous metadata reads',async()=>{
  const access={canRead:true};
  const f=fixture((_answer,method)=>{if(method==='GET')access.canDelete=true;});
  await grantOwnedRecordAccess(f.call,settle,true,collection,access);
  assert.equal(f.calls.find(call=>call.method==='POST').body.data.attributes.canDelete,false);
});
test('a 503 on the grant write or its cleanup is waited out, as the reads are', async () => {
  const seen = {POST: 0, DELETE: 0};
  const f = fixture((answer, method) => {
    if ((method === 'POST' || method === 'DELETE') && seen[method]++ === 0) { answer.status = 503; answer.body = null; }
  });
  assert.equal(await grantOwnedRecordAccess(f.call, settle, true, collection, {canRead: true}), grant);
  await releaseOwnedRecordAccess(f.call, settle, grant);
  assert.equal(f.calls.filter(call => call.method === 'POST').length, 2);
  assert.equal(f.calls.filter(call => call.method === 'DELETE').length, 2);
});
test('a grant write that stays 503 is not reported as created', async () => {
  const f = fixture((answer, method) => { if (method === 'POST') { answer.status = 503; answer.body = null; } });
  await assert.rejects(grantOwnedRecordAccess(f.call, settle, true, collection, {canRead: true}), /timed out/);
  assert.equal(f.calls.filter(call => call.method === 'DELETE').length, 0);
});
test('a write that settle asks about twice is sent once', async () => {
  const twice = async (_description, check) => { while (!(await check()) || !(await check())) { /* until two in a row */ } };
  const f = fixture();
  assert.equal(await grantOwnedRecordAccess(f.call, twice, true, collection, {canRead: true}), grant);
  await releaseOwnedRecordAccess(f.call, twice, grant);
  assert.equal(f.calls.filter(call => call.method === 'POST').length, 1);
  assert.equal(f.calls.filter(call => call.method === 'DELETE').length, 1);
});
