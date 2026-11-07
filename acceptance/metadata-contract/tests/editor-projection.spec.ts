/** Draft19 real HTTP contracts; no runtime result, fake server, or FLS implementation. */
import { randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, isRecord } from '../support/api';
import { forSlice } from '../support/slices';
const root = '/api/admin/config/types/profiles/records';
const ownedNames=new Map<string,string>();
async function http(request: APIRequestContext, method: string, path: string, body?: unknown, headers: Record<string,string> = {}, token = process.env.API_TOKEN) {
  if (!process.env.API_BASE_URL || !token) throw new Error('selected19 requires API_BASE_URL/API_TOKEN or explicit history fixture token');
  const reply = await request.fetch(process.env.API_BASE_URL.replace(/\/+$/, '') + path, { method,
    headers: { Accept: 'application/vnd.api+json', Authorization: `Bearer ${token}`, ...(body === undefined ? {} : {'Content-Type':'application/vnd.api+json'}), ...headers },
    data: body === undefined ? undefined : JSON.stringify(body), failOnStatusCode: false });
  const bodyValue: unknown = reply.status() === 204 ? {} : await reply.json();
  return { status: reply.status(), headers: reply.headers(), body: isRecord(bodyValue) ? bodyValue : {} };
}
async function fixture(request: APIRequestContext, run: (id:string, name:string)=>Promise<void>) {
  const name = `acc-editor-${randomUUID()}`;
  const created = await call(request, 'POST', '/api/profiles', {data:{type:'profiles',attributes:{name,description:'baseline'}}});
  expect(created.status).toBe(201);
  const id = isRecord(created.body.data) ? String(created.body.data.id) : '';
  ownedNames.set(id,name);
  try {
    // Positive owned-record setup only, confirmed201/exact UUID+name, original5s budget.
    await expect.poll(async()=>{
      const got = await http(request,'GET',`${root}/${id}`);
      if ([403,404,503].includes(got.status)) return false;
      expect(got.status).toBe(200);
      const data = isRecord(got.body.data) ? got.body.data : {};
      const attrs = isRecord(data.attributes) ? data.attributes : {};
      return data.id === `profiles/${id}` && isRecord(attrs.content) && attrs.content.name === name;
    },{timeout:5000}).toBe(true);
    await run(id,name);
  } finally { ownedNames.delete(id);expect((await call(request,'DELETE',`/api/profiles/${id}`)).status).toBe(204); }
}
function form(reply: Awaited<ReturnType<typeof http>>) {
  expect(reply.status).toBe(200);
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  const attrs = isRecord(data.attributes) ? data.attributes : {};
  const content = isRecord(attrs.content) ? attrs.content : {};
  if (typeof attrs.schemaHash !== 'string' || !/^[0-9a-f]{64}$/.test(attrs.schemaHash) || !reply.headers.etag) throw new Error('closed current form context missing');
  return {data,attrs,content,headers:{'If-Match':reply.headers.etag,'If-KN-Schema-Match':attrs.schemaHash}};
}
async function afterWrite(request:APIRequestContext,id:string,renamed?:string) {
  if(renamed)ownedNames.set(id,renamed);
  let result: ReturnType<typeof form>|undefined;
  await expect.poll(async()=>{
    const reply=await http(request,'GET',`${root}/${id}`);if([403,404,503].includes(reply.status))return false;
    const got=form(reply);if(got.data.id!==`profiles/${id}`||got.content.name!==ownedNames.get(id))return false;
    result=got;return true;
  },{timeout:5000}).toBe(true);
  if(!result)throw new Error('owned detail did not converge');return result;
}
function patch(id:string, content:Record<string,unknown>) { return {data:{type:'config-records',id:`profiles/${id}`,attributes:{content}}}; }
function error(reply: Awaited<ReturnType<typeof http>>, status:number, code:string) {
  expect(reply.status).toBe(status); expect(Object.hasOwn(reply.body,'data')).toBe(false);
  expect(Array.isArray(reply.body.errors) && reply.body.errors.some(e=>isRecord(e)&&e.code===code&&e.status===String(status))).toBe(true);
}

test.describe('P2.19 current config projection', forSlice('p2/19'),()=>{
  test('editor type capabilities are separate from unchanged08 natural key identities',async({request})=>{
    const editor = await http(request,'GET','/api/admin/config/editor-types'); expect(editor.status).toBe(200);
    expect(Array.isArray(editor.body.data) && editor.body.data.some(d=>isRecord(d)&&d.type==='config-editor-types'&&d.id==='profiles')).toBe(true);
    await fixture(request,async(id,name)=>{
      const got=form(await http(request,'GET',`${root}/${id}`)); expect(got.data.type).toBe('config-records');expect(got.data.id===`profiles/${id}`).toBe(true);
      const old=await call(request,'GET',`/api/admin/config/types/profiles/items?filter[key][eq]=${encodeURIComponent(name)}`);
      expect(old.status).toBe(200);expect(Array.isArray(old.body.data)&&old.body.data.some(d=>isRecord(d)&&d.id===`profiles/${name}`)).toBe(true);
      const readOnlyToken=process.env.EDITOR_READ_ONLY_TOKEN;
      if(!readOnlyToken)throw new Error('selected19 requires VIEW_SETUP + profiles READ, no UPDATE EDITOR_READ_ONLY_TOKEN');
      const readOnly=form(await http(request,'GET',`${root}/${id}`,undefined,{},readOnlyToken));
      expect(readOnly.content).toEqual({});
      expect(isRecord(readOnly.attrs.readOnlyContent)&&readOnly.attrs.readOnlyContent.name===name&&readOnly.attrs.readOnlyContent.description==='baseline').toBe(true);
      error(await http(request,'PATCH',`${root}/${id}`,patch(id,{name}),readOnly.headers,readOnlyToken),403,'FORBIDDEN');
      expect(form(await http(request,'GET',`${root}/${id}`)).content.name).toBe(name);

    });
  });
  test('natural key rename retains type qualified record identity',async({request})=>fixture(request,async(id,name)=>{
    const got=form(await http(request,'GET',`${root}/${id}`));const changed=await http(request,'PATCH',`${root}/${id}`,patch(id,{...got.content,name:name+'-renamed'}),got.headers);
    expect(changed.status).toBe(200);expect(isRecord(changed.body.data)&&changed.body.data.id===got.data.id).toBe(true);
    const current=await afterWrite(request,id,name+'-renamed');expect(current.content.name===name+'-renamed').toBe(true);
  }));
  test('stale row and stale effective schema fail independently without overwriting',async({request})=>fixture(request,async(id)=>{
    const one=form(await http(request,'GET',`${root}/${id}`));
    expect((await http(request,'PATCH',`${root}/${id}`,patch(id,{...one.content,description:'first'}),one.headers)).status).toBe(200);
    error(await http(request,'PATCH',`${root}/${id}`,patch(id,{...one.content,description:'second'}),one.headers),409,'STALE_WRITE');
    const fresh=await afterWrite(request,id);
    const wrong=(fresh.attrs.schemaHash as string).startsWith('0')?'1'.repeat(64):'0'.repeat(64);
    error(await http(request,'PATCH',`${root}/${id}`,patch(id,{...fresh.content,description:'third'}),{...fresh.headers,'If-KN-Schema-Match':wrong}),409,'STALE_SCHEMA');
    expect(form(await http(request,'GET',`${root}/${id}`)).content.description==='first').toBe(true);
  }));
  test('projection refuses missing wildcard and body identity preconditions',async({request})=>fixture(request,async(id)=>{
    const got=form(await http(request,'GET',`${root}/${id}`));
    error(await http(request,'PATCH',`${root}/${id}`,patch(id,got.content),{'If-KN-Schema-Match':String(got.attrs.schemaHash)}),428,'PRECONDITION_REQUIRED');
    error(await http(request,'DELETE',`${root}/${id}`,undefined,{...got.headers,'If-Match':'*'}),428,'PRECONDITION_REQUIRED');
    error(await http(request,'PATCH',`${root}/${id}`,{data:{type:'config-records',id:`fields/${id}`,attributes:{content:got.content}}},got.headers),409,'ID_CONFLICT');
    expect(form(await http(request,'GET',`${root}/${id}`)).headers['If-Match']===got.headers['If-Match']).toBe(true);
  }));
  test('optional editable omission clears and read only guesses never become writes',async({request})=>fixture(request,async(id)=>{
    const got=form(await http(request,'GET',`${root}/${id}`));const {description:unused,...content}=got.content;void unused;
    expect((await http(request,'PATCH',`${root}/${id}`,patch(id,content),got.headers)).status).toBe(200);
    const fresh=await afterWrite(request,id);expect(Object.hasOwn(fresh.content,'description')).toBe(false);
    error(await http(request,'PATCH',`${root}/${id}`,patch(id,{...fresh.content,isSystem:false}),fresh.headers),400,'systemMaintained');
    expect(form(await http(request,'GET',`${root}/${id}`)).headers['If-Match']===fresh.headers['If-Match']).toBe(true);
  }));
  test('history revert creates a new version and old versions stay immutable',async({request})=>fixture(request,async(id)=>{
    const token=process.env.EDITOR_HISTORY_TOKEN;if(!token)throw new Error('selected19 requires approved history-entitled EDITOR_HISTORY_TOKEN, no policy assumed');
    const history=()=>http(request,'GET',`${root}/${id}/history`,undefined,{},token);
    const before=await history();expect(before.status).toBe(200);const oldRows=Array.isArray(before.body.data)?before.body.data:[];
    const immutableFacts=(row:unknown)=>{const attrs=isRecord(row)&&isRecord(row.attributes)?row.attributes:{};return JSON.stringify({version:attrs.version,content:attrs.content});};
    const old=oldRows.map(immutableFacts);
    const got=form(await http(request,'GET',`${root}/${id}`));expect((await http(request,'PATCH',`${root}/${id}`,patch(id,{...got.content,description:'changed'}),got.headers)).status).toBe(200);
    const fresh=await afterWrite(request,id);
    const reverted=await http(request,'POST',`${root}/${id}/revert`,{data:{type:'config-reverts',attributes:{version:'1'}}},fresh.headers,token);expect(reverted.status).toBe(200);
    await afterWrite(request,id);const after=await history();expect(after.status).toBe(200);expect(Array.isArray(after.body.data)&&Array.isArray(before.body.data)&&after.body.data.length===before.body.data.length+2).toBe(true);
    expect((Array.isArray(after.body.data)?after.body.data.slice(-old.length):[]).map(immutableFacts)).toEqual(old);
  }));
  test('ordinary and foreign callers cannot recover config history through legacy routes',async({request})=>fixture(request,async(id)=>{
    const member=process.env.MEMBER_TOKEN,foreign=process.env.EDITOR_FOREIGN_PROFILE_ID,foreignBase=process.env.EDITOR_FOREIGN_API_BASE_URL,foreignToken=process.env.EDITOR_FOREIGN_TOKEN;
    if(!member||!foreign||!foreignBase||!foreignToken||!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(foreign)||foreign==='00000000-0000-0000-0000-000000000000'||foreign===id)throw new Error('selected19 requires a distinct real foreign profile and its authenticated fixture');
    const own=new URL(process.env.API_BASE_URL as string),other=new URL(foreignBase);
    if(other.origin!==own.origin||other.pathname===own.pathname||other.username||other.password||other.search||other.hash)throw new Error('foreign fixture must use a distinct tenant path on the same trusted Edge origin');
    const proof=await request.get(foreignBase.replace(/\/+$/,'')+`/api/profiles/${foreign}`,{headers:{Accept:'application/vnd.api+json',Authorization:`Bearer ${foreignToken}`},failOnStatusCode:false});
    expect(proof.status(),'real foreign fixture exists before testing local absence').toBe(200);
    const proofBody:unknown=await proof.json();expect(isRecord(proofBody)&&isRecord(proofBody.data)&&proofBody.data.type==='profiles'&&proofBody.data.id===foreign).toBe(true);
    for(const path of [`${root}/${id}/history`,`/api/profiles/${id}/_history`,`/api/profiles/${id}/_diff?from=1&to=current`]){
      const denied=await http(request,'GET',path,undefined,{},member);expect(denied.status).toBe(403);expect(Object.hasOwn(denied.body,'data')).toBe(false);
      const absent=await http(request,'GET',path.replace(id,foreign));expect(absent.status).toBe(404);expect(Object.hasOwn(absent.body,'data')).toBe(false);
    }
  }));
  test('committed changes appear in the same filtered audit and refused writes add nothing',async({request})=>fixture(request,async(id)=>{
    const token=process.env.EDITOR_HISTORY_TOKEN;if(!token)throw new Error('selected19 requires history-entitled token');
    const path=`/api/admin/config/audit?filter[configType][eq]=profiles&filter[recordUUID][eq]=${id}`;
    const before=await http(request,'GET',path,undefined,{},token);expect(before.status).toBe(200);
    const got=form(await http(request,'GET',`${root}/${id}`));
    error(await http(request,'PATCH',`${root}/${id}`,patch(id,{...got.content,isSystem:false}),got.headers),400,'systemMaintained');
    const unchanged=await http(request,'GET',path,undefined,{},token);expect(unchanged.status).toBe(200);
    expect(JSON.stringify(unchanged.body.data)===JSON.stringify(before.body.data)).toBe(true);
    expect((await http(request,'PATCH',`${root}/${id}`,patch(id,{...got.content,description:'audit committed'}),got.headers)).status).toBe(200);
    await afterWrite(request,id);const after=await http(request,'GET',path,undefined,{},token);expect(after.status).toBe(200);
    expect(Array.isArray(after.body.data)&&Array.isArray(before.body.data)&&after.body.data.length===before.body.data.length+1).toBe(true);
  }));
  test('deleting a stored scope override reveals inheritance instead of copying it',async({request})=>{
    const key=process.env.EDITOR_SETTING_KEY,raw=process.env.EDITOR_SETTING_VALUE_JSON;
    if(!key||!raw||!/^[a-z][a-z0-9.-]{1,127}$/.test(key))throw new Error('selected19 requires disposable registered EDITOR_SETTING_KEY/VALUE_JSON fixture');
    const value:unknown=JSON.parse(raw);
    const before=await http(request,'GET',`/api/admin/settings/${encodeURIComponent(key)}`);expect(before.status).toBe(200);
    const initial=isRecord(before.body.data)&&isRecord(before.body.data.attributes)?before.body.data.attributes:{};
    expect(isRecord(initial.source)&&initial.source.scope!=='tenant','fixture must have no preexisting tenant override').toBe(true);
    const created=await http(request,'POST','/api/admin/setting-values',{data:{type:'setting-values',attributes:{scope:'tenant',key,value}}});expect(created.status).toBe(201);
    const id=isRecord(created.body.data)?String(created.body.data.id):'';
    try{
      const effective=await http(request,'GET',`/api/admin/settings/${encodeURIComponent(key)}`);expect(effective.status).toBe(200);
      const attrs=isRecord(effective.body.data)&&isRecord(effective.body.data.attributes)?effective.body.data.attributes:{};
      expect(isRecord(attrs.source)&&attrs.source.scope==='tenant'&&JSON.stringify(attrs.value)===JSON.stringify(value)).toBe(true);
    }finally{expect((await http(request,'DELETE',`/api/admin/setting-values/${id}`)).status).toBe(204);}
    const inherited=await http(request,'GET',`/api/admin/settings/${encodeURIComponent(key)}`);expect(inherited.status).toBe(200);
    const attrs=isRecord(inherited.body.data)&&isRecord(inherited.body.data.attributes)?inherited.body.data.attributes:{};
    expect(JSON.stringify(attrs.source)===JSON.stringify(initial.source)&&JSON.stringify(attrs.value)===JSON.stringify(initial.value)).toBe(true);
  });
  test('audit rejects unbounded or unsupported filters rather than empty success',async({request})=>{
    for(const query of ['filter[since]=2000-01-01T00%3A00%3A00Z&filter[until]=2026-01-01T00%3A00%3A00Z','filter[unknown]=x','page[size]=1001']){
      error(await http(request,'GET',`/api/admin/config/audit?${query}`),400,'INVALID_QUERY');
    }
  });
});
