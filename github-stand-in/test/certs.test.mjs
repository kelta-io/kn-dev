// The test-only CA (spec p3/15 C17, p6/10 C20): name-constrained to the stand-in's three names
// (DNS:github-stand-in, DNS:api.stand-in.test, DNS:api-private.stand-in.test), its key never committed; the
// leaf for those three names only, verified against it.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { X509Certificate, createPrivateKey } from 'node:crypto';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { after, before, describe, test } from 'node:test';
import tls from 'node:tls';
import { fileURLToPath } from 'node:url';

import { CA_FILE, CERT_FILE, KEY_FILE } from '../server.mjs';
import { CA, start } from './helpers.mjs';

const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const ca = new X509Certificate(readFileSync(CA_FILE));
const leaf = new X509Certificate(readFileSync(CERT_FILE));
const NAMES = ['github-stand-in', 'api.stand-in.test', 'api-private.stand-in.test'];

// A minimal DER reader: enough to find a certificate's extensions.
function tlv(buf, offset) {
  const tag = buf[offset];
  let length = buf[offset + 1];
  let header = 2;
  if (length & 0x80) {
    const count = length & 0x7f;
    length = 0;
    for (let i = 0; i < count; i += 1) length = length * 256 + buf[offset + 2 + i];
    header += count;
  }
  return { tag, start: offset + header, end: offset + header + length, bytes: buf.subarray(offset + header, offset + header + length) };
}

function children(buf, parent) {
  const out = [];
  for (let at = parent.start; at < parent.end; ) {
    const child = tlv(buf, at);
    out.push(child);
    at = child.end;
  }
  return out;
}

const OIDS = {
  basicConstraints: '551d13',
  keyUsage: '551d0f',
  nameConstraints: '551d1e',
  extendedKeyUsage: '551d25',
  subjectAltName: '551d11',
};

/** The certificate's extensions by OID (hex): `{critical, value}` with `value` the inner DER. */
function extensionsOf(cert) {
  const der = cert.raw;
  const [tbs] = children(der, tlv(der, 0));
  const wrapper = children(der, tbs).find((child) => child.tag === 0xa3);
  assert.ok(wrapper, 'the certificate has extensions');
  const [list] = children(der, wrapper);
  const found = new Map();
  for (const extension of children(der, list)) {
    const parts = children(der, extension);
    const oid = parts[0].bytes.toString('hex');
    const critical = parts.length === 3 && parts[1].tag === 0x01 && parts[1].bytes[0] === 0xff;
    const octets = parts[parts.length - 1];
    assert.equal(octets.tag, 0x04);
    found.set(oid, { critical, value: Buffer.from(octets.bytes) });
  }
  return found;
}

describe('the CA certificate', () => {
  const extensions = extensionsOf(ca);

  test('is a CA with pathlen 0, critical', () => {
    const basic = extensions.get(OIDS.basicConstraints);
    assert.equal(basic.critical, true);
    const seq = tlv(basic.value, 0);
    const [isCa, pathLen] = children(basic.value, seq);
    assert.deepEqual([isCa.tag, isCa.bytes[0]], [0x01, 0xff]);
    assert.deepEqual([pathLen.tag, pathLen.bytes.length, pathLen.bytes[0]], [0x02, 1, 0]);
    assert.equal(ca.ca, true);
  });

  test('may sign certificates and CRLs only, critical', () => {
    const usage = extensions.get(OIDS.keyUsage);
    assert.equal(usage.critical, true);
    const bits = tlv(usage.value, 0);
    assert.equal(bits.tag, 0x03);
    assert.equal(bits.bytes[1], 0x06, 'keyCertSign and cRLSign');
  });

  test("has a critical name constraint permitting only the stand-in's three names", () => {
    const constraint = extensions.get(OIDS.nameConstraints);
    assert.ok(constraint, 'nameConstraints is present');
    assert.equal(constraint.critical, true);
    const subtrees = children(constraint.value, tlv(constraint.value, 0));
    assert.deepEqual(
      subtrees.map((child) => child.tag),
      [0xa0],
      'permittedSubtrees only, no excludedSubtrees',
    );
    const permitted = children(constraint.value, subtrees[0]);
    assert.equal(permitted.length, NAMES.length, 'one permitted subtree per name');
    const names = permitted.map((subtree) => {
      const [base, ...rest] = children(constraint.value, subtree);
      assert.deepEqual(rest, [], 'no minimum or maximum');
      assert.equal(base.tag, 0x82, 'a dNSName');
      return base.bytes.toString('ascii');
    });
    assert.deepEqual(names, NAMES);
  });

  test('is ECDSA P-256 and valid for at least ten more years', () => {
    assert.equal(ca.publicKey.asymmetricKeyType, 'ec');
    assert.equal(ca.publicKey.asymmetricKeyDetails.namedCurve, 'prime256v1');
    assert.ok(new Date(ca.validTo).getTime() > Date.now() + 10 * 365 * 24 * 3600 * 1000);
    assert.ok(new Date(ca.validFrom).getTime() <= Date.now());
    assert.equal(ca.verify(ca.publicKey), true, 'self-signed');
  });
});

describe('the leaf certificate', () => {
  const extensions = extensionsOf(leaf);

  test('is issued and signed by the CA', () => {
    assert.equal(leaf.checkIssued(ca), true);
    assert.equal(leaf.verify(ca.publicKey), true);
    assert.equal(leaf.ca, false);
  });

  test("names the stand-in's three names only, for server authentication", () => {
    assert.equal(leaf.subjectAltName, NAMES.map((name) => `DNS:${name}`).join(', '));
    for (const name of NAMES) assert.equal(leaf.checkHost(name), name);
    assert.equal(leaf.checkHost('api.stand-in.test.example'), undefined);
    assert.equal(leaf.checkHost('sub.api.stand-in.test'), undefined);
    assert.equal(leaf.checkHost('api.github.com'), undefined);
    assert.equal(leaf.checkHost('evil.github-stand-in'), undefined);
    assert.deepEqual(leaf.keyUsage, ['1.3.6.1.5.5.7.3.1']);
    assert.equal(extensions.get(OIDS.basicConstraints).critical, true);
    const usage = extensions.get(OIDS.keyUsage);
    assert.equal(usage.critical, true);
    assert.equal(tlv(usage.value, 0).bytes[1], 0x80, 'digitalSignature only');
  });

  test('matches the committed key, ECDSA P-256, and outlives ten years', () => {
    const key = createPrivateKey(readFileSync(KEY_FILE));
    assert.equal(leaf.checkPrivateKey(key), true);
    assert.equal(key.asymmetricKeyDetails.namedCurve, 'prime256v1');
    assert.ok(new Date(leaf.validTo).getTime() > Date.now() + 10 * 365 * 24 * 3600 * 1000);
  });

  test('openssl verifies it against the CA alone, name constraint included', (t) => {
    let output;
    try {
      output = execFileSync('openssl', ['verify', '-x509_strict', '-CAfile', CA_FILE, CERT_FILE], { encoding: 'utf8' });
    } catch (error) {
      if (error.code === 'ENOENT') {
        t.skip('openssl is not installed');
        return;
      }
      throw error;
    }
    assert.match(output, /: OK$/m);
  });
});

describe('the committed files', () => {
  test('certs/ holds the CA certificate, the leaf and its key, and no other key', () => {
    assert.deepEqual(readdirSync(join(ROOT, 'certs')).sort(), [
      'ca.test-only.pem',
      'github-stand-in-key.test-only.pem',
      'github-stand-in.test-only.pem',
    ]);
    const walk = (dir) =>
      readdirSync(dir).flatMap((name) => {
        const path = join(dir, name);
        return statSync(path).isDirectory() ? (name === 'node_modules' ? [] : walk(path)) : [path];
      });
    const keys = walk(ROOT).filter((path) => /-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----/.test(readFileSync(path, 'utf8')));
    assert.deepEqual(keys.map((path) => relative(ROOT, path)), ['certs/github-stand-in-key.test-only.pem']);
    const caText = readFileSync(CA_FILE, 'utf8');
    assert.equal(caText.match(/BEGIN CERTIFICATE/g).length, 1);
    assert.equal(caText.includes('PRIVATE'), false);
  });
});

describe('TLS', () => {
  let stand;
  before(async () => {
    stand = await start();
  });
  after(async () => {
    await stand.close();
  });

  const handshake = (servername) =>
    new Promise((resolve) => {
      const socket = tls.connect({ host: '127.0.0.1', port: stand.ports.httpsPort, servername, ca: CA }, () => {
        socket.end();
        resolve('ok');
      });
      socket.on('error', (error) => resolve(error.code));
    });

  test("a client that trusts only the CA connects to each of the stand-in's names", async () => {
    for (const name of NAMES) assert.equal(await handshake(name), 'ok', name);
  });

  test('the same certificate is refused for any other name', async () => {
    assert.equal(await handshake('api.github.com'), 'ERR_TLS_CERT_ALTNAME_INVALID');
  });

  test('a client without the CA refuses the server', async () => {
    const code = await new Promise((resolve) => {
      const socket = tls.connect({ host: '127.0.0.1', port: stand.ports.httpsPort, servername: 'github-stand-in' }, () => {
        socket.end();
        resolve('ok');
      });
      socket.on('error', (error) => resolve(error.code));
    });
    assert.notEqual(code, 'ok');
  });
});
