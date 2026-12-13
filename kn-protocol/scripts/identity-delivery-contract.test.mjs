import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
const read = p => JSON.parse(readFileSync(new URL(`../${p}`, import.meta.url), 'utf8'))
const ajv = new Ajv({strict: false}); addFormats(ajv)
const security = read('schemas/internal/identity-security.v1.schema.json'); ajv.addSchema(security, 'security')
const validate = name => ajv.compile({$ref:`security#/$defs/${name}`})
const uuid = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c3003'
test('admission binds action to resource and the caller to its assignment', () => {
 const check=validate('admissionRequest')
 const req={schemaVersion:1,requestId:uuid,actor:{tenantId:uuid,userId:uuid,orgAssignmentId:uuid,credentialKind:'OIDC'},action:'ADMIN_RESET',target:{tenantId:uuid,resource:{kind:'USER',userId:uuid}}}
 assert.equal(check(req),true,JSON.stringify(check.errors))
 // kn-dev spec p9/07 R24: a PAT is judged by its binding; the assignment is required.
 assert.equal(check({...req,actor:{...req.actor,credentialKind:'PAT'}}),true)
 assert.equal(check({...req,action:'FEDERATED_IDENTITY'}),true)
 for(const actor of [{...req.actor,credentialKind:'SERVICE'},{tenantId:uuid,credentialKind:'OIDC'},{tenantId:uuid,userId:uuid,credentialKind:'OIDC'}])assert.equal(check({...req,actor}),false)
 assert.equal(check({...req,action:'VIEW_DELIVERY_WORK'}),false)
 assert.equal(check({...req,action:'VIEW_DELIVERY_WORK',target:{tenantId:uuid,resource:{kind:'DELIVERY_WORK',workId:uuid}}}),true)
 assert.equal(check({...req,action:'VIEW_DELIVERY_WORK',target:{tenantId:uuid,resource:{kind:'DELIVERY_WORK',workId:uuid,userId:uuid}}}),true)
 assert.equal(check({...req,permissions:['MANAGE_USERS']}),false)
})
test('coordination revision is canonical positive PostgreSQL bigint',()=>{
 const check=validate('coordination')
 for(const revision of ['1','9223372036854775807'])assert.equal(check({incarnation:uuid,revision}),true)
 for(const revision of ['0','01','-1','9223372036854775808',1])assert.equal(check({incarnation:uuid,revision}),false)
})
test('automatic policy forbids tier sources while password policy preserves them',()=>{
 const tier={kind:'TIER',scopeId:uuid,id:uuid,etag:'"1"'}
 assert.equal(validate('policySource')(tier),true)
 assert.equal(validate('automaticPolicySource')(tier),false)
 assert.equal(validate('automaticPolicySource')({kind:'FIRST_ADMIN_INDEPENDENT',policyVersion:1,value:true}),true)
 assert.equal(validate('automaticPolicySource')({kind:'FIRST_ADMIN_INDEPENDENT',policyVersion:1,value:false}),false)
 assert.equal(validate('policySource')({kind:'TENANT',id:uuid}),false)
})
test('private identity work events exclude credentials, recipients and mail content',()=>{
 for(const name of ['identity.invitation-requested','identity.delivery-requested']){
  const example=read(`schemas/events/examples/${name}.json`).payload
  const check=ajv.compile(read(`schemas/events/${name.replace('.','-')}.v1.schema.json`))
  assert.equal(check(example),true,JSON.stringify(check.errors))
  for(const field of ['token','email','actionUrl','html','password'])assert.equal(check({...example,[field]:'secret'}),false)
 }
})

test('tenant Identity settings retain user-management write authority', () => {
 const definitions=read('modules/kn-identity/package/platform/setting-definitions.json').records
 for (const definition of definitions.filter(row=>row.allowedScopes.includes('tenant'))) {
  // kn-dev spec p5/08 C25: a connected app's settings are written by whoever manages the apps;
  // kn-dev spec p5/11: so are the headless portal's, which act through a portal app; kn-dev spec
  // p8/07 C17: and the URL clients' (client ID metadata documents) and their resource tokens'.
  const apps=['identity.connected-apps.','identity.portal-signup.','identity.sign-in-links.','identity.bot-challenge.','identity.portal.','identity.client-metadata-documents.','identity.oauth-resources.']
  const expected=apps.some(prefix=>definition.key.startsWith(prefix))?'MANAGE_CONNECTED_APPS':'MANAGE_USERS'
  assert.equal(definition.writePermission,expected,definition.key)
 }
})

test('coarse work admission is closed and cannot bind an issuance action or work ID',()=>{
 const check=validate('admissionRequest')
 const req={schemaVersion:1,requestId:uuid,actor:{tenantId:uuid,userId:uuid,orgAssignmentId:uuid,credentialKind:'OIDC'},action:'VIEW_DELIVERY_WORK',target:{tenantId:uuid,resource:{kind:'DELIVERY_WORK_COLLECTION'}}}
 assert.equal(check(req),true,JSON.stringify(check.errors))
 for(const action of ['ADMIN_RESET','INVITE_FIRST_PASSWORD','CLAIM_FIRST_PASSWORD'])assert.equal(check({...req,action}),false)
 for(const resource of [{kind:'DELIVERY_WORK_COLLECTION',workId:uuid},{kind:'DELIVERY_WORK_COLLECTION',path:'untrusted'},{kind:'DELIVERY_WORK_COLLECTION',userId:uuid}])assert.equal(check({...req,target:{...req.target,resource}}),false)
})

test('quarantine storage is independently bounded and never expires delivery evidence',()=>{
 const definitions=read('modules/kn-identity/package/platform/setting-definitions.json').records
 const row=definitions.find(row=>row.key==='identity.delivery.quarantine-max-bytes')
 assert.deepEqual(row.schema,{type:'integer',minimum:1048576,maximum:268435456})
 assert.equal(row.default,16777216)
 assert.deepEqual(row.allowedScopes,['platform'])
 assert.equal(row.exposure,'platform')
 assert.match(row.description,/No automatic expiry/)
 assert.match(row.description,/unacknowledged for retry/)
})
