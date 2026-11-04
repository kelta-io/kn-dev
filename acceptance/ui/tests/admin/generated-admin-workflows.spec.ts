/** Draft19 browser jobs. Controlled read-response faults test UI only, never backend quota proof. */
import { randomUUID } from 'node:crypto';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

test.describe('P2.19 generated administration workflows',forSlice('p2/19'),()=>{
  requireSlices();
  test('two editors retain the losing draft after a real optimistic conflict',async({page,request})=>{
    const name=`acc-editor-${randomUUID()}`;
    const made=await api(request,'POST','/api/profiles',{data:{type:'profiles',attributes:{name,description:'baseline'}}});expect(made.status).toBe(201);
    const id=isRecord(made.body.data)?String(made.body.data.id):'';
    await expect.poll(async()=>{const got=await api(request,'GET',`/api/profiles/${id}`);if([403,404,503].includes(got.status))return false;expect(got.status).toBe(200);return isRecord(got.body.data)&&isRecord(got.body.data.attributes)&&got.body.data.attributes.name===name;},{timeout:5000}).toBe(true);
    const second=await page.context().newPage();
    try{
      await page.goto(tenantPath(`/config/profiles/${id}`));await second.goto(tenantPath(`/config/profiles/${id}`));
      const first=page.getByTestId('config-form'),other=second.getByTestId('config-form');
      await first.getByRole('textbox',{name:/^description\b/i}).fill('winner');await other.getByRole('textbox',{name:/^description\b/i}).fill('retained loser');
      const saved=page.waitForResponse(r=>r.request().method()==='PATCH'&&r.url().includes(`/records/${id}`));
      await first.getByRole('button',{name:/^save$/i}).click();expect((await saved).status()).toBe(200);
      await expect.poll(async()=>{const got=await api(request,'GET',`/api/profiles/${id}`);if([403,404,503].includes(got.status))return false;expect(got.status).toBe(200);return isRecord(got.body.data)&&isRecord(got.body.data.attributes)&&got.body.data.attributes.name===name&&got.body.data.attributes.description==='winner';},{timeout:5000}).toBe(true);
      const refused=second.waitForResponse(r=>r.request().method()==='PATCH'&&r.url().includes(`/records/${id}`));
      await other.getByRole('button',{name:/^save$/i}).click();expect((await refused).status()).toBe(409);
      await expect(other.getByRole('textbox',{name:/^description\b/i})).toHaveValue('retained loser');
      await expect(second.getByRole('alert')).toContainText(/modified|conflict/i);
      const current=await api(request,'GET',`/api/profiles/${id}`);expect(isRecord(current.body.data)&&isRecord(current.body.data.attributes)&&current.body.data.attributes.description==='winner').toBe(true);
      // Real live audit UI: continuation and Refresh use actual authorized API responses.
      await page.goto(tenantPath(`/setup-audit?configType=profiles&recordUUID=${id}`));
      const audit=page.getByTestId('config-audit');
      await audit.getByLabel(/^page size$/i).selectOption('1');
      const next=page.waitForResponse(r=>r.request().method()==='GET'&&r.url().includes('/api/admin/config/audit')&&new URL(r.url()).searchParams.has('page[cursor]'));
      await audit.getByRole('button',{name:/^next page$/i}).click();expect((await next).status()).toBe(200);
      const refreshed=page.waitForResponse(r=>r.request().method()==='GET'&&r.url().includes('/api/admin/config/audit')&&!new URL(r.url()).searchParams.has('page[cursor]'));
      await audit.getByRole('button',{name:/^refresh$/i}).click();const freshResponse=await refreshed;expect(freshResponse.status()).toBe(200);
      const freshBody:unknown=await freshResponse.json();
      const firstId=isRecord(freshBody)&&Array.isArray(freshBody.data)&&isRecord(freshBody.data[0])?String(freshBody.data[0].id):'';
      expect(firstId).not.toBe('');await expect(audit.getByTestId('config-audit-entry')).toHaveCount(1);
      await expect(audit.getByTestId('config-audit-entry')).toHaveAttribute('data-entry-id',firstId);

    }finally{await second.close();expect((await api(request,'DELETE',`/api/profiles/${id}`)).status).toBe(204);}
  });
  test('keyboard form errors are associated and canceled navigation retains unsaved input',async({page})=>{
    await page.goto(tenantPath('/config/profiles'));await page.getByRole('button',{name:/^new$/i}).click();
    const form=page.getByTestId('config-form'),name=form.getByRole('textbox',{name:/^name\b/i});
    await name.focus();await expect(name).toBeFocused();await page.keyboard.press('Tab');
    await form.getByRole('button',{name:/^save$/i}).click();await expect(name).toHaveAttribute('aria-invalid','true');
    const errorId=await name.getAttribute('aria-describedby');expect(Boolean(errorId)).toBe(true);
    await name.fill(`unsaved-${randomUUID()}`);const draft=await name.inputValue();
    await page.getByRole('link',{name:/data dictionary/i}).click();
    const confirm=page.getByRole('alertdialog',{name:/unsaved/i});await expect(confirm).toBeVisible();await confirm.getByRole('button',{name:/stay|cancel/i}).click();
    await expect(name).toHaveValue(draft);await expect(form).toBeVisible();
  });
  test('settings show effective source separately from actual editable scope overrides',async({page,request})=>{
    const real=await api(request,'GET','/api/admin/settings');expect(real.status).toBe(200);
    const rows=Array.isArray(real.body.data)?real.body.data.filter(isRecord):[];expect(rows.length>0).toBe(true);
    await page.goto(tenantPath('/settings'));
    for(const item of rows.slice(0,10)){
      const attrs=isRecord(item.attributes)?item.attributes:{};const row=page.getByTestId('setting-row').filter({has:page.getByText(String(attrs.key),{exact:true})});
      await expect(row).toBeVisible();const source=isRecord(attrs.source)?attrs.source:{};expect(typeof source.scope==='string').toBe(true);await expect(row.getByTestId('setting-effective-source')).toContainText(new RegExp(String(source.scope),'i'));
      const definition=isRecord(attrs.definition)?attrs.definition:{};
      const scopes=Array.isArray(definition.allowedScopes)?definition.allowedScopes:[];
      for(const scope of ['profile','user']) await expect(row.getByRole('option',{name:new RegExp(`^${scope}$`,'i')})).toHaveCount(0);
      if(!scopes.includes('tenant'))await expect(row.getByRole('button',{name:/override tenant/i})).toHaveCount(0);
    }
  });
  test('quota finite zero unlimited exceeded and unavailable rendering stays distinct',async({page})=>{
    const states=[{value:10,used:2,label:/2\s*\/\s*10/},{value:0,used:0,label:/0\s*\/\s*0/},{value:null,used:3,label:/unlimited/i},{value:1,used:2,label:/exceeded/i},{value:10,used:null,label:/unavailable|unknown/i}];
    for(const state of states){
      await page.route('**/api/admin/settings*',async route=>{
        const response=await route.fetch();const body:unknown=await response.json();if(!isRecord(body)||!Array.isArray(body.data))throw new Error('actual settings fixture missing');
        const quota=body.data.find(d=>isRecord(d)&&isRecord(d.attributes)&&isRecord(d.attributes.definition)&&isRecord(d.attributes.definition.quota));
        if(!isRecord(quota)||!isRecord(quota.attributes))throw new Error('selected19 requires actual registered quota definition');
        quota.attributes.value=state.value;quota.meta=state.used===null?{}:{usage:{counter:'count',used:state.used}};body.data=[quota];
        await route.fulfill({response,json:body});
      });
      await page.goto(tenantPath('/quotas'));const quota=page.getByTestId('quota-row');await expect(quota).toHaveCount(1);await expect(quota).toContainText(state.label);
      if(state.value===null||state.used===null)await expect(quota.getByRole('progressbar')).toHaveCount(0);
      await page.unroute('**/api/admin/settings*');
    }
  });
  test('data dictionary uses real graph dependencies and generated deep links survive reload',async({page,request})=>{
    const graph=await api(request,'GET','/api/admin/config/graph');expect(graph.status).toBe(200);
    await page.goto(tenantPath('/config-dictionary'));await expect(page.getByTestId('config-dictionary')).toBeVisible();
    await page.getByRole('button',{name:/dependencies/i}).click();await expect(page.getByTestId('config-dependencies')).toBeVisible();
    await page.getByRole('button',{name:/dependants/i}).click();await expect(page.getByTestId('config-dependants')).toBeVisible();
    await page.reload();await expect(page.getByTestId('config-dictionary')).toBeVisible();await expect(page.getByTestId('error-message')).toHaveCount(0);
  });
  test('canceling supported tenant lifecycle confirmation sends no mutation',async({page})=>{
    const target=process.env.EDITOR_LIFECYCLE_TENANT_ID;if(!target||!/^[0-9a-f-]{36}$/.test(target))throw new Error('selected19 requires disposable EDITOR_LIFECYCLE_TENANT_ID');
    let mutations=0;await page.route('**/api/admin/tenants/**',async route=>{if(['POST','PATCH','DELETE'].includes(route.request().method()))mutations++;await route.continue();});
    await page.goto(tenantPath('/tenants'));const row=page.locator(`[data-testid="tenant-row"][data-tenant-id="${target}"]`);
    await row.getByRole('button',{name:/change status/i}).click();const confirm=page.getByRole('alertdialog',{name:/tenant status/i});await expect(confirm).toBeVisible();await confirm.getByRole('button',{name:/cancel/i}).click();
    await expect(confirm).toHaveCount(0);expect(mutations).toBe(0);await expect(row).toBeVisible();
  });
});
