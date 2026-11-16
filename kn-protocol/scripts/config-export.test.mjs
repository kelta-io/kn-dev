import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import formats from 'ajv-formats'
const read=p=>JSON.parse(readFileSync(new URL('../'+p,import.meta.url)))
const schema=read('schemas/config/config-export.v1.schema.json')
const ajv=new Ajv({strict:false});formats(ajv)
for(const p of ['schemas/jsonapi/error-document.schema.json','schemas/jsonapi/document.schema.json'])ajv.addSchema(read(p))
ajv.addSchema(schema)
const validate=name=>ajv.getSchema(schema.$id+'#/$defs/'+name)
const attrs=validate('RequestAttributes'),manifest=validate('Manifest'),annotation=validate('Annotation')
const h='a'.repeat(64)
const item={type:'profiles',key:'Example'}
const plan={...item,pointer:'/name',kind:'env',schemaHash:h,resolvedSources:[]}
const empty={formatVersion:1,selection:{environment:'default',closure:'exact',excludeTypes:[],roots:[]},types:{},items:[],externalRequirements:[],files:[],annotations:[]}

test('whole versus explicit empty/root selection and closed request boundary',()=>{
 for(const a of [{},{roots:[]},{roots:[item]},{roots:[item],closure:'dependants-with-dependencies',environment:'stage',excludeTypes:['fields']}])assert.equal(attrs(a),true)
 for(const a of [{closure:'exact'},{closure:'dependencies'},{roots:[item,item]},{roots:[],closure:'both'},{roots:[],environment:'../stage'},{environment:'STAGE'},{tenantId:h},{excludeTypes:['fields','fields']}])assert.equal(attrs(a),false)
 const request=validate('RequestDocument')
 assert.equal(request({data:{type:'config-exports',attributes:{roots:[]}}}),true)
 for(const data of [{type:'config-exports',id:h,attributes:{}},{type:'config-exports',attributes:{},relationships:{}},{type:'wrong',attributes:{}}])assert.equal(request({data}),false)
})
test('manifest and file set shapes are closed and empty export requires a manifest file',()=>{
 assert.equal(manifest(empty),true)
 const whole=structuredClone(empty);delete whole.selection.roots;assert.equal(manifest(whole),true);whole.selection.closure='dependencies';assert.equal(manifest(whole),false)
 for(const k of ['formatVersion','selection','types','items','externalRequirements','files','annotations']){const bad=structuredClone(empty);delete bad[k];assert.equal(manifest(bad),false)}
 for(const extra of [{tenantId:h},{exportedAt:'2026-11-04T00:00:00Z'},{digest:h}])assert.equal(manifest({...empty,...extra}),false)
 const file={path:'config-tree.json',content:'{}\n',bytes:3,sha256:h}
 assert.equal(validate('ExportFile')(file),true)
 for(const path of ['../escape','/absolute','a/../b','a\\b','a/./b'])assert.equal(validate('ExportFile')({...file,path}),false)
 const result={jsonapi:{version:'1.1'},data:{type:'config-exports',id:h,attributes:{formatVersion:1,digest:h,files:[file]}}}
 assert.equal(validate('ExportDocument')(result),true)
 const noFiles=structuredClone(result);noFiles.data.attributes.files=[];assert.equal(validate('ExportDocument')(noFiles),false)
 assert.equal(validate('ExportDocument')({...result,included:[]}),false)
 // Correct hash/count/inventory/path spelling/id==digest need semantic codec tests, not this schema.
})
test('effective plan distinguishes static hash and source closure with exact env/sidecar arms',()=>{
 for(const pointer of ['', '/a~1b/~0', '/日本語/0'])assert.equal(annotation({...plan,pointer}),true)
 assert.equal(annotation({...plan,kind:'sidecar',sidecarPath:'sidecars/s~'+h+'.txt'}),true)
 for(const a of [{...plan,sidecarPath:'sidecars/s~'+h+'.txt'},{...plan,kind:'sidecar'},{...plan,kind:'ENV'},{...plan,pointer:'/~2'},{...plan,schemaHash:'A'.repeat(64)},{...plan,resolvedSources:[{...item,pointer:'',schemaHash:h,contentHash:h,raw:'hidden'}]}])assert.equal(annotation(a),false)
 // Both kinds at one pointer are valid; order, duplicate-kind, source closure and hash recomputation are semantic obligations.
 assert.equal(manifest({...empty,annotations:[plan,{...plan,kind:'sidecar',sidecarPath:'sidecars/s~'+h+'.txt'}]}),true)
})
test('overlay preserves null/root/array position and placeholders remain exact closed file forms',()=>{
 const overlay={entries:[{...item,pointer:'',value:{values:[null,{$knEnv:'/literal'},false]}}]}
 assert.equal(validate('EnvironmentOverlay')(overlay),true)
 assert.equal(validate('EnvPlaceholder')({$knEnv:'/values/1'}),true)
 assert.equal(validate('FilePlaceholder')({$knFile:'sidecars/s~'+h+'.txt'}),true)
 for(const [name,value]of[['EnvPlaceholder',{$knEnv:'',extra:1}],['FilePlaceholder',{$knFile:'../escape'}]])assert.equal(validate(name)(value),false)
})
const u64=n=>{const b=Buffer.alloc(8);b.writeBigUInt64BE(BigInt(n));return b}
test('approved exact aggregate framing vectors retain raw UTF8/CRLF/length/sort semantics',()=>{
 const v=read('schemas/config/20-export-codec-vectors.json').digestFraming
 for(const row of v.vectors){const parts=[Buffer.from(v.domainHex,'hex'),u64(row.files.length)];for(const f of [...row.files].sort((a,b)=>Buffer.compare(Buffer.from(a.path),Buffer.from(b.path)))){const p=Buffer.from(f.path),c=Buffer.from(f.content);parts.push(u64(p.length),p,u64(c.length),c)}const bytes=Buffer.concat(parts);assert.equal(bytes.toString('hex'),row.framedHex);assert.equal(createHash('sha256').update(bytes).digest('hex'),row.sha256)}
 // Hash primitive only; empty bytes framing is NOT a semantic empty export.
})
test('sidecar names bind domain plus length-framed full type/key/pointer and exact content bytes',()=>{
 for(const row of read('schemas/config/20-sidecar-hash-vectors.json').vectors){const hash=createHash('sha256').update(Buffer.from('kn-config-sidecar\0v1\0'));for(const k of ['type','key','pointer']){const bytes=Buffer.from(row[k]);hash.update(u64(bytes.length)).update(bytes)}assert.equal(hash.digest('hex'),row.sha256)}
 for(const row of read('schemas/config/20-export-codec-vectors.json').sidecarContentCases)assert.equal(Buffer.from(row.logical).toString('hex'),row.utf8Hex)
})
test('sidecar metadata vocabulary is bounded and does not change08 logical item validation',()=>{
 const a=read('schemas/metadata/package.v1.schema.json').$defs.SidecarSpec
 const check=new Ajv({strict:true}).compile(a)
 assert.equal(check({extension:'html'}),true)
 for(const x of [{extension:'HTML'},{extension:'../txt'},{extension:'a'.repeat(13)},{extension:'txt',threshold:100},{}])assert.equal(check(x),false)
 const shape=({required,additionalProperties,properties:{extension:{type,pattern,maxLength}}})=>({required,additionalProperties,type,pattern,maxLength})
 assert.deepEqual(shape(a),shape(read('schemas/config/config-type-schema.v1.schema.json').$defs.property.properties['x-kn-sidecar']))
})
test('all eight operator limits are fixed typed platform controls with exact approved bounds',()=>{
 const rows=read('packages/core/platform/setting-definitions.json').records.filter(r=>r.key.startsWith('export.'))
 assert.equal(rows.length,8)
 const expected={'max-items':[10000,100000],'max-files':[40000,400000],'max-content-bytes':[16777216,134217728],'max-response-bytes':[33554432,268435456],'max-graph-edges':[100000,1000000],'max-schema-nodes':[100000,1000000],'max-schema-depth':[64,128],'max-platform-definition-bytes':[4194304,16777216]}
 for(const r of rows){assert.deepEqual([r.default,r.schema.maximum],expected[r.key.slice(7)]);assert.deepEqual(r.allowedScopes,['platform']);assert.equal(r.exposure,'platform');const check=new Ajv().compile(r.schema);assert.equal(check(r.default),true);assert.equal(check(r.schema.maximum+1),false);assert.equal(check(0),false)}
})
