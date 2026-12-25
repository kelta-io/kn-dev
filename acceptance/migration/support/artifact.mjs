import assert from 'node:assert/strict';
import { createDecipheriv } from 'node:crypto';

export function independentFrames(bytes, key) {
  assert.equal(bytes.subarray(0, 7).toString('hex'), '4b4e4d49470001');
  const publicHeader = bytes.subarray(0, 23);
  const frames = [];
  let offset = publicHeader.length;
  while (offset < bytes.length) {
    const length = bytes.readUInt32BE(offset);
    offset += 4;
    const nonce = bytes.subarray(offset, offset + 12);
    offset += 12;
    const protectedFrame = bytes.subarray(offset, offset + length);
    assert.equal(protectedFrame.length, length);
    offset += length;
    const ordinal = Buffer.alloc(8);
    ordinal.writeBigUInt64BE(BigInt(frames.length));
    const decipher = createDecipheriv('aes-256-gcm', key, nonce);
    decipher.setAAD(Buffer.concat([publicHeader, ordinal]));
    decipher.setAuthTag(protectedFrame.subarray(-16));
    const encoded = Buffer.concat([decipher.update(protectedFrame.subarray(0, -16)), decipher.final()]);
    const frame = JSON.parse(encoded.toString('utf8'));
    Object.defineProperty(frame, 'encoded', { value: encoded });
    frames.push(frame);
  }
  assert.equal(offset, bytes.length);
  return frames;
}
