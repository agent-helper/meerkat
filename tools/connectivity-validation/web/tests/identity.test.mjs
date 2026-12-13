import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { bindingTranscript, authTranscript, pairTranscript, verifyBinding, verifySignature, createIdentity } from '../src/identity.mjs';
const fixture = name => readFile(new URL(`../../../../proto/fixtures/connectivity/${name}`, import.meta.url));
const bytes = (n, count=32) => new Uint8Array(count).fill(n);
const context = { hostEndpoint: bytes(1), clientEndpoint: bytes(2), nonce: bytes(3), exporter: bytes(4), connectionID: bytes(5), deviceID: 'device-test', maxFrameBytes: 1048576, maxBulkStreams: 2 };
test('canonical signatures match Rust/Swift public fixtures', async () => {
  assert.deepEqual(Buffer.from(bindingTranscript({hostID:'host-test', publicKey:bytes(4,65), endpointID:bytes(1), revision:42n})), await fixture('binding.bin'));
  assert.deepEqual(Buffer.from(authTranscript(context)), await fixture('auth.bin'));
  assert.deepEqual(Buffer.from(pairTranscript({...context, deviceID:''}, bytes(6,16), bytes(4,65), 'device-test')), await fixture('pair.bin'));
});
test('WebCrypto verifies fixed-width signature and rejects changed channel or DER shape', async () => {
  const f=JSON.parse(await fixture('signature.json'));
  const hex=s=>new Uint8Array(Buffer.from(s,'hex'));
  const key=hex(f.public_sec1_hex), proof=hex(f.signature_p1363_hex), message=hex(f.message_hex);
  assert.equal(await verifySignature(key,message,proof),true);
  message[40]^=1;
  assert.equal(await verifySignature(key,message,proof),false);
  assert.equal(await verifySignature(key,message,new Uint8Array(70)),false);
});
test('fresh nonexportable ephemeral keys verify only with explicit trusted binding', async () => {
  const identity=await createIdentity(), other=await createIdentity();
  assert.notDeepEqual(identity.publicKey,other.publicKey);
  const binding={hostID:'test-host',publicKey:identity.publicKey,endpointID:bytes(7),revision:2n};
  binding.signature=await identity.sign(bindingTranscript(binding));
  const trusted={hostID:binding.hostID,publicKey:identity.publicKey,endpointID:bytes(7),revision:2n};
  assert.equal(await verifyBinding(binding,trusted),true);
  assert.equal(await verifyBinding(binding,{...trusted,publicKey:other.publicKey}),false);
  assert.equal(await verifyBinding(binding,{...trusted,endpointID:bytes(8)}),false);
  assert.equal(await verifyBinding(binding,{...trusted,revision:3n}),false);
});
test('invalid shapes cannot produce a signable transcript', () => {
  assert.throws(()=>authTranscript({...context,version:2}));
  assert.throws(()=>authTranscript({...context,maxFrameBytes:134217729}));
  assert.throws(()=>authTranscript({...context,nonce:bytes(3,31)}));
  assert.throws(()=>authTranscript({...context,deviceID:'界'.repeat(86)}));
  assert.throws(()=>pairTranscript(context,bytes(6,16),bytes(4,65),'name'));
  assert.throws(()=>pairTranscript({...context,deviceID:''},bytes(6,16),bytes(4,65),''));
  assert.throws(()=>bindingTranscript({hostID:'host',publicKey:bytes(4,65),endpointID:bytes(7),revision:9007199254740992}));
});
