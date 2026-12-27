/** Approved15 real configuration/record UI jobs. Actual API and production controls only.
 * No deployed pass is claimed by discovery; selected fixtures must be present and admitted.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { api, expect, isRecord, test, uniqueName, type Collection, type FieldInput } from '../../support/ui';
import { CollectionDetailPage, RecordDetailPage, RecordFormPage, RecordListPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

const choices = [
  {value: 'open', label: 'Available', color: '#008080', active: true},
  {value: 'closed', label: 'Completed', color: '#808080', active: true},
  {value: 'retired', label: 'Historical', active: false},
];
function attributes(body: Record<string, unknown>): Record<string, unknown> {
  return isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};
}
async function fieldRow(request: APIRequestContext, collection: Collection, name: string) {
  const result = await api(request, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&page[size]=100`);
  expect(result.status).toBe(200);
  const rows = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
  const row = rows.find(value => isRecord(value.attributes) && value.attributes.name === name);
  if (!row || typeof row.id !== 'string') throw new Error(`missing actual field ${name}`);
  const relation = isRecord(row.relationships) && isRecord(row.relationships.collectionId) ? row.relationships.collectionId.data : undefined;
  expect(isRecord(relation) && relation.type === 'collections' && relation.id === collection.id, 'field belongs to owned collection').toBe(true);
  return row;
}
async function changeSource(request: APIRequestContext, collection: Collection, name: string, picklist: Record<string, unknown>) {
  const row = await fieldRow(request, collection, name);
  const changed = await api(request, 'PATCH', `/api/fields/${row.id}`, {data:{type:'fields',id:row.id,attributes:{picklist}}});
  expect(changed.status).toBe(200);
}
async function record(request: APIRequestContext, collection: Collection, id: string) {
  const read = await api(request, 'GET', `/api/${collection.name}/${id}`);
  expect(read.status).toBe(200);
  expect(isRecord(read.body.data) && read.body.data.id === id && read.body.data.type === collection.name).toBe(true);
  return attributes(read.body);
}
async function save(page: Page): Promise<string> {
  await page.getByTestId('save-button').click();
  await expect(page.getByTestId('field-values')).toBeVisible();
  const id = new URL(page.url()).pathname.split('/').at(-1);
  if (!id) throw new Error('saved record route has no id');
  return id;
}
async function addOptions(page: Page, name: string, type: string) {
  await page.getByTestId('add-field-button').click();
  const dialog = page.getByTestId('field-dialog');
  await expect(dialog).toBeVisible();
  await dialog.getByTestId('field-dialog-name').fill(name);
  await dialog.getByTestId('field-dialog-display-name').fill(name === 'state' ? 'State' : 'Tags');
  await dialog.getByTestId('field-dialog-type').selectOption(type);
  for (const [index, option] of choices.entries()) {
    await dialog.getByRole('button', {name:'Add option',exact:true}).click();
    await dialog.locator(`#picklist-${index}-value`).fill(option.value);
    await dialog.locator(`#picklist-${index}-label`).fill(option.label);
    if ('color' in option && option.color) await dialog.locator(`#picklist-${index}-color`).fill(option.color);
    await dialog.locator(`#picklist-${index}-active`).uncheck();
    if (option.active) await dialog.locator(`#picklist-${index}-active`).check();
  }
  await dialog.getByTestId('field-dialog-submit').click();
  await expect(dialog.getByText('Field saved.')).toBeVisible();
}
const nameField: FieldInput = {name:'name',displayName:'Name',type:'STRING',required:true};
const access = {canRead:true,canCreate:true,canEdit:true};

test.describe('P2.15 picklist fields', forSlice('p2/15'), () => {
  test('field editor configures labels colors and active order; scalar and multi controls save machine values', async ({page,request,data}) => {
    const collection = await data.defineCollection({displayField:'name',fields:[nameField]}, {recordAccess:access});
    await new CollectionDetailPage(page).goto(collection.id);
    await addOptions(page,'state','PICKLIST');
    await addOptions(page,'tags','MULTI_PICKLIST');
    for (const name of ['state','tags']) {
      const field = await fieldRow(request,collection,name);
      expect(isRecord(field.attributes) ? field.attributes.picklist : null).toMatchObject({values:choices});
    }
    const form = new RecordFormPage(page); await form.gotoNew(collection.name);
    await form.fill('name','Selected values');
    await expect(page.getByTestId('field-state').locator('option:not([value=""])')).toHaveText(['Available','Completed']);
    await expect(page.getByTestId('field-tags').getByRole('checkbox')).toHaveCount(2);
    await expect(page.getByTestId('field-tags')).not.toContainText('Historical');
    await page.getByTestId('field-state').selectOption('closed');
    await page.getByTestId('field-tags').getByRole('checkbox',{name:'Available',exact:true}).check();
    await page.getByTestId('field-tags').getByRole('checkbox',{name:'Completed',exact:true}).check();
    const id=await save(page);
    expect(await record(request,collection,id)).toMatchObject({state:'closed',tags:['open','closed']});
    const detail=new RecordDetailPage(page); await detail.goto(collection.name,id);
    await expect(detail.fieldValues).toContainText('Completed');
    await expect(detail.fieldValues).toContainText('Available');
    await RecordListPage.app(page,collection.name).goto();
    await expect(page.getByTestId('row-0')).toContainText('Completed');
  });

  test('retired historical labels persist and unrestricted unknown values roundtrip through real controls', async ({page,request,data}) => {
    const active = choices.map(option=>({...option,active:true}));
    const collection=await data.defineCollection({displayField:'name',fields:[nameField,
      {name:'state',displayName:'State',type:'PICKLIST',picklist:{values:active,restricted:false}},
      {name:'tags',displayName:'Tags',type:'MULTI_PICKLIST',picklist:{values:active,restricted:false}},
    ]},{recordAccess:access});
    const old=await data.createRecord(collection,{name:'History',state:'retired',tags:['retired']});
    await changeSource(request,collection,'state',{values:choices,restricted:false});
    await changeSource(request,collection,'tags',{values:choices,restricted:false});
    await data.waitForRecordRoute(collection.name);
    const detail=new RecordDetailPage(page); await detail.goto(collection.name,old);
    await expect(detail.fieldValues).toContainText('Historical');
    const form=new RecordFormPage(page); await form.gotoEdit(collection.name,old);
    await form.fill('name','History renamed'); await save(page);
    expect(await record(request,collection,old)).toMatchObject({state:'retired',tags:['retired']});
    await form.gotoNew(collection.name); await form.fill('name','Unknown');
    await page.getByTestId('field-state').fill('自由');
    await page.getByTestId('field-tags').getByRole('textbox',{name:'New value',exact:true}).fill('future');
    await page.getByTestId('field-tags').getByRole('button',{name:'Add',exact:true}).click();
    const id=await save(page);
    expect(await record(request,collection,id)).toMatchObject({state:'自由',tags:['future']});
    await expect(page.getByTestId('field-values')).toContainText('自由');
    await expect(page.getByTestId('field-values')).toContainText('future');
  });

  test('dependent scalar and multi choices follow the controller and save one valid merged edit', async ({page,request,data}) => {
    const values=[{value:'north',label:'North'},{value:'south',label:'South'}];
    const dependent=[{value:'a',label:'Alpha'},{value:'b',label:'Beta'}];
    const source={values:dependent,dependency:{field:'region',mapping:{north:['a'],south:['b']}}};
    const collection=await data.defineCollection({displayField:'name',fields:[nameField,
      {name:'region',displayName:'Region',type:'PICKLIST',picklist:{values}},
      {name:'state',displayName:'State',type:'PICKLIST',picklist:source},
      {name:'tags',displayName:'Tags',type:'MULTI_PICKLIST',picklist:source},
    ]},{recordAccess:access});
    const form=new RecordFormPage(page); await form.gotoNew(collection.name); await form.fill('name','Dependent');
    await page.getByTestId('field-region').selectOption('north');
    await expect(page.getByTestId('field-state').locator('option:not([value=""])')).toHaveText(['Alpha']);
    await expect(page.getByTestId('field-tags').getByRole('checkbox',{name:'Beta',exact:true})).toHaveCount(0);
    await page.getByTestId('field-state').selectOption('a');
    await page.getByTestId('field-tags').getByRole('checkbox',{name:'Alpha',exact:true}).check();
    const id=await save(page);
    await form.gotoEdit(collection.name,id);
    await page.getByTestId('field-tags').getByRole('checkbox',{name:'Alpha',exact:true}).uncheck();
    await page.getByTestId('field-state').selectOption('');
    await page.getByTestId('field-region').selectOption('south');
    await expect(page.getByTestId('field-state').locator('option:not([value=""])')).toHaveText(['Beta']);
    await expect(page.getByTestId('field-tags').getByRole('checkbox',{name:'Alpha',exact:true})).toHaveCount(0);
    await page.getByTestId('field-state').selectOption('b');
    await page.getByTestId('field-tags').getByRole('checkbox',{name:'Beta',exact:true}).check();
    await save(page);
    expect(await record(request,collection,id)).toMatchObject({region:'south',state:'b',tags:['b']});
  });

  test('a global label refresh changes rendered labels without rewriting stored machine values', async ({page,request,data}) => {
    const name=uniqueName('global_choices');
    const made=await api(request,'POST','/api/global-picklists',{data:{type:'global-picklists',attributes:{name,displayName:'Shared choices',values:choices}}});
    expect(made.status).toBe(201);
    const global=isRecord(made.body.data)?made.body.data:{};
    expect(typeof global.id).toBe('string'); data.trackGlobalPicklist(String(global.id));
    const collection=await data.defineCollection({displayField:'name',fields:[nameField,
      {name:'state',displayName:'State',type:'PICKLIST',picklist:{global:name}},
      {name:'tags',displayName:'Tags',type:'MULTI_PICKLIST',picklist:{global:name}},
    ]},{recordAccess:access});
    const id=await data.createRecord(collection,{name:'Shared',state:'open',tags:['open']});
    const detail=new RecordDetailPage(page); await detail.goto(collection.name,id);
    await expect(detail.fieldValues).toContainText('Available');
    const values=choices.map(option=>option.value==='open'?{...option,label:'Ready now'}:option);
    const changed=await api(request,'PATCH',`/api/global-picklists/${global.id}`,{data:{type:'global-picklists',id:global.id,attributes:{values}}});
    expect(changed.status).toBe(200);
    await data.waitForRecordRoute(collection.name);
    await detail.goto(collection.name,id);
    await expect(detail.fieldValues).toContainText('Ready now');
    expect(await record(request,collection,id)).toMatchObject({state:'open',tags:['open']});
    await new RecordFormPage(page).gotoEdit(collection.name,id);
    await expect(page.getByTestId('field-state').locator('option:checked')).toHaveText('Ready now');
    await expect(page.getByTestId('field-tags').getByRole('checkbox',{name:'Ready now',exact:true})).toBeChecked();
  });
});
