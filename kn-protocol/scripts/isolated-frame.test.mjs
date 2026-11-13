// kn-dev spec p4/14 C5, Annex A: every frame document of schemas/ui/isolated-frame-vectors.json is
// the reference generator's output, byte for byte, for its documented inputs. kn-core's
// `core_modules::isolated_ui::frame::tests::document_is_the_template` checks its own template
// against the same file.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import { frameDocument, isAssetPath } from './isolated-frame.mjs'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const { vectors } = read('schemas/ui/isolated-frame-vectors.json')
const validateManifest = new Ajv2020({ strict: false }).compile(read('schemas/ui/ui-bundle-manifest.v1.schema.json'))
const sha256 = (text, encoding) => createHash('sha256').update(text, 'utf8').digest(encoding)

test('each vector documents its inputs, and uiSha256 is the digest of the stored manifest bytes', () => {
  assert.ok(vectors.length >= 3)
  for (const v of vectors) {
    assert.match(v.slug, /^[a-z][a-z0-9-]{1,61}[a-z0-9]$/, v.name)
    assert.match(v.moduleId, /^[a-z][a-z0-9-]{1,62}$/, v.name)
    assert.equal(v.uiSha256, sha256(v.manifestText, 'hex'), v.name)
    const manifest = JSON.parse(v.manifestText)
    assert.equal(validateManifest(manifest), true, `${v.name}: ${JSON.stringify(validateManifest.errors)}`)
    assert.equal(manifest.name, v.moduleId, v.name)
    assert.deepEqual(manifest.shared, {}, `${v.name}: an isolated bundle shares nothing (I4)`)
    const blocks = Object.keys(manifest.exposes).filter((key) => manifest.exposes[key].kind === 'block').sort()
    assert.deepEqual(v.frames.map((f) => f.key), blocks, `${v.name}: one frame per block key, in key order`)
  }
})

test('every frame document regenerates byte for byte', () => {
  for (const v of vectors) {
    const manifest = JSON.parse(v.manifestText)
    for (const frame of v.frames) {
      const got = frameDocument({ slug: v.slug, moduleId: v.moduleId, uiSha256: v.uiSha256, key: frame.key, manifest })
      assert.deepEqual(got, { path: frame.path, document: frame.document, importMap: frame.importMap, scriptHashes: frame.scriptHashes, etag: frame.etag }, `${v.name} ${frame.key}`)
    }
  }
})

test('the documented derivations hold: path, import map, script hash, ETag', () => {
  for (const v of vectors) {
    const manifest = JSON.parse(v.manifestText)
    const base = `/${v.slug}/module-ui/${v.moduleId}/${v.uiSha256}/`
    for (const frame of v.frames) {
      assert.equal(frame.path, `${base}frames/${frame.key}.html`)
      const map = JSON.parse(frame.importMap)
      assert.deepEqual(Object.keys(map), ['integrity'])
      const paths = Object.keys(manifest.files).sort()
      assert.deepEqual(Object.keys(map.integrity), paths.map((p) => `${base}${p}`), 'every asset is pinned, in path order')
      for (const p of paths) assert.equal(map.integrity[`${base}${p}`], manifest.files[p])
      assert.equal(frame.scriptHashes, `'sha256-${sha256(frame.importMap, 'base64')}'`)
      assert.equal(frame.etag, `"${sha256(frame.document, 'hex')}"`)
      const lines = frame.document.split('\n')
      assert.equal(lines.at(-1), '', 'the document ends with one line break')
      assert.equal(lines.length, 13)
      assert.ok(!frame.document.includes('\r'))
      assert.equal(lines[7], `<script type="importmap">${frame.importMap}</script>`)
      const entry = manifest.exposes[frame.key].file
      assert.equal(lines[8], `<script type="module" src="${base}${entry}" integrity="${manifest.files[entry]}"></script>`)
      // Nothing a module wrote beyond its paths, digests and key: no version, no base, no handler.
      assert.ok(!frame.document.includes(manifest.version))
      assert.ok(!/<base|http-equiv|\son[a-z]+=/i.test(frame.document))
    }
  }
})

test('the generator refuses every value off its grammar', () => {
  const v = vectors[0]
  const manifest = JSON.parse(v.manifestText)
  const ok = { slug: v.slug, moduleId: v.moduleId, uiSha256: v.uiSha256, key: v.frames[0].key, manifest }
  assert.doesNotThrow(() => frameDocument(ok))
  for (const bad of [
    { slug: 'Acme' },
    { slug: 'a"b' },
    { moduleId: 'acc_example' },
    { uiSha256: v.uiSha256.toUpperCase() },
    { key: 'other.chart' },
    { key: 'acc-example.chart"><script>' },
    { key: 'acc-example.missing' },
    { manifest: { ...manifest, files: { ...manifest.files, 'assets/../x.js': manifest.files[Object.keys(manifest.files)[0]] } } },
    { manifest: { ...manifest, files: { ...manifest.files, 'assets/a".js': manifest.files[Object.keys(manifest.files)[0]] } } },
    { manifest: { ...manifest, files: { 'assets/other.js': manifest.files[Object.keys(manifest.files)[0]] } } },
    { manifest: { ...manifest, files: Object.fromEntries(Object.keys(manifest.files).map((p) => [p, 'sha384-x'])) } },
    { manifest: { ...manifest, exposes: { 'acc-example.chart': { ...manifest.exposes['acc-example.chart'], kind: 'action' } } } },
  ]) {
    assert.throws(() => frameDocument({ ...ok, ...bad }), undefined, JSON.stringify(bad).slice(0, 120))
  }
})

test('the asset grammar is Annex A\'s: assets/, segments that are never . or .., ending .js', () => {
  for (const p of ['assets/a.js', 'assets/a/b.js', 'assets/..x.js', 'assets/A_b-9.c.js']) assert.ok(isAssetPath(p), p)
  for (const p of ['assets/.js/..', 'assets/../a.js', 'assets/./a.js', 'assets//a.js', 'assets/a%2e.js', 'assets/a.css', 'ui-manifest.json', 'index.html', 'assets/a b.js', '/assets/a.js']) assert.ok(!isAssetPath(p), p)
})
