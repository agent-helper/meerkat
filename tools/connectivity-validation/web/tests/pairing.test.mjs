import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import * as pairing from '../src/pairing.mjs';
// Node runs the real generated Wasm export; it does not mock Ed25519 validation.
const wasm=await import('../pkg/meerkat_browser_probe.js');
await wasm.default({module_or_path:await readFile(new URL('../pkg/meerkat_browser_probe_bg.wasm',import.meta.url))});
const fixture=JSON.parse(await readFile(new URL('../../../../proto/fixtures/connectivity/pairing.json',import.meta.url)));
for(const [group,method] of [['cases','parseInvitationJSON'],['recordCases','parsePublicRecord']]) {
  test(`shared ${group}`,async()=>{
    for(const c of fixture[group]) {
      let accepted=false;try{await pairing[method](c.json);accepted=true;}catch{}
      assert.equal(accepted,c.accept,c.name);
    }
  });
}
test('shared binding updates preserve trust',async()=>{
  for(const c of fixture.bindingUpdates) {
    const current=await pairing.parsePublicRecord(JSON.stringify(c.currentRecord));
    let accepted=false;try{await pairing.updateBinding(current,c.candidateBinding);accepted=true;}catch{}
    assert.equal(accepted,c.accept,c.name);
  }
});
function base32(bytes) {
  const alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  let bits=0, pending=0, text='';
  for(const byte of bytes) {
    pending=(pending<<8)|byte;bits+=8;
    while(bits>=5) {bits-=5;text+=alphabet[(pending>>>bits)&31];}
  }
  if(bits)text+=alphabet[(pending<<(5-bits))&31];
  return text;
}
test('landing fragment clears before decoding and requires explicit trust origin',async()=>{
  const endpoint=Buffer.from(fixture.publicRecord.binding.endpointId,'base64url');
  const payload=Buffer.concat([endpoint,Buffer.alloc(32,6),Buffer.alloc(16,7),Buffer.from([34]),Buffer.from('relay.example.com')]);
  const encoded=base32(payload),events=[],location={href:`https://localhost:19052/peer-validation.html#${encoded}`};
  const history={replaceState(...args){events.push(args[2]);}};
  const bytes=pairing.consumePairingFragment(location,history,'https://localhost:19052');
  assert.deepEqual(events,['https://localhost:19052/peer-validation.html']);
  const parsed=await pairing.parsePairingCode(bytes);
  assert.throws(()=>pairing.trustInvitation(parsed,'discovery'));
  const trusted=pairing.trustInvitation(parsed,'authenticated-export');
  assert.deepEqual(Buffer.from(trusted.pin.endpointID),endpoint);
  assert.deepEqual(Buffer.from(trusted.pin.bindingDigest),Buffer.alloc(32,6));
  assert.deepEqual(Buffer.from(trusted.invitation),Buffer.alloc(16,7));
  assert.deepEqual(trusted.relays,['https://relay.example.com/']);
  const old=Buffer.from(fixture.cases[0].json).toString('base64url');
  for(const suffix of ['?invite=secret#'+encoded,'#!!!','#'+encoded+'=','#v2='+encoded,'#'+old]) {
    const replaced=[];
    assert.throws(()=>pairing.consumePairingFragment({href:'https://localhost:19052/peer-validation.html'+suffix},{replaceState(...args){replaced.push(args[2]);}},'https://localhost:19052'));
    assert.equal(replaced.length,1);
  }
});
test('shared compact links retain the pinned digest, invitation and routes',async()=>{
  const {bindingTranscript}=await import('../src/identity.mjs');
  const vectors=JSON.parse(await readFile(new URL('../../../../proto/fixtures/connectivity/compact-pairing.json',import.meta.url)));
  for(const vector of vectors.cases) {
    const b=vector.binding;
    const binding={hostID:b.hostId,publicKey:Buffer.from(b.publicKey,'base64url'),endpointID:Buffer.from(b.endpointId,'base64url'),revision:BigInt(b.revision)};
    const expectedDigest=new Uint8Array(await crypto.subtle.digest('SHA-256',bindingTranscript(binding)));
    const parsed=await pairing.parsePairingLink(vector.link);
    assert.deepEqual(parsed.addresses,vector.addresses,vector.name);
    assert.deepEqual(parsed.relays,vector.relays,vector.name);
    const trusted=pairing.trustInvitation(parsed,'qr');
    assert.deepEqual(Buffer.from(trusted.pin.endpointID),binding.endpointID,vector.name);
    assert.deepEqual(trusted.pin.bindingDigest,expectedDigest,vector.name);
    assert.deepEqual(Buffer.from(trusted.invitation),Buffer.from(vector.invitation,'base64url'),vector.name);
    assert.throws(()=>pairing.trustInvitation(parsed,'qr'));
  }
});
test('compact routes reject duplicate, truncated and noncanonical encodings',async()=>{
  const prefix=Buffer.concat([Buffer.from(fixture.publicRecord.binding.endpointId,'base64url'),Buffer.alloc(48)]);
  const authority=Buffer.from('relay.example.com'),route=Buffer.concat([Buffer.from([34]),authority]);
  const invalid=[
    Buffer.alloc(0),
    Buffer.concat([Buffer.from([0xa2,0x00]),authority]), // overlong route header
    Buffer.concat([Buffer.from([36]),authority]),
    Buffer.concat([route,route]),
    Buffer.concat([Buffer.from([42]),Buffer.from('relay.example.com:443')]),
    Buffer.concat([Buffer.from([34]),Buffer.from('Relay.example.com')]),
    Buffer.concat([Buffer.from([13]),Buffer.from('a:443\n')]),
  ];
  for(const routeBytes of invalid) {
    await assert.rejects(pairing.parsePairingLink('meerkat://pair#'+base32(Buffer.concat([prefix,routeBytes]))));
  }
});
test('whole mutated public records are revalidated before update',async()=>{
  const current=await pairing.parsePublicRecord(JSON.stringify(fixture.publicRecord));
  const candidate=fixture.bindingUpdates.find(c=>c.accept).candidateBinding;
  current.relays=Array(5).fill('https://relay.example/');
  await assert.rejects(pairing.updateBinding(current,candidate));
});

test('JSON objects cannot impersonate raw number tokens',async()=>{
 const valid=fixture.cases.find(c=>c.accept).json;
 await assert.rejects(pairing.parseInvitationJSON(valid.replace('"port":443','"port":{"rawNumber":"443"}')));
});
test('IPv4-mapped IPv6 normalization agrees with Rust canonical text',async()=>{
 const record={...fixture.publicRecord,addresses:[{host:'0:0:0:0:0:ffff:c000:0201',port:443}]};
 const parsed=await pairing.parsePublicRecord(JSON.stringify(record));
 assert.equal(parsed.addresses[0].host,'::ffff:192.0.2.1');
});
test('relay normalization cannot expand beyond the shared 512-byte bound',async()=>{
 const record={...fixture.publicRecord,relays:['https://'+'é.'.repeat(64)+'com/']};
 assert.ok(new TextEncoder().encode(record.relays[0]).length<512);
 assert.ok(new URL(record.relays[0]).href.length>512);
 await assert.rejects(pairing.parsePublicRecord(JSON.stringify(record)));
});
test('valid business signatures cannot authorize an invalid iroh point in invite, record or update',async()=>{
 const invalid=JSON.parse(await readFile(new URL('../../../../proto/fixtures/connectivity/invalid-endpoint.json',import.meta.url)));
 const {verifySignature}=await import('../src/identity.mjs');
 const decode=s=>new Uint8Array(Buffer.from(s,'base64url'));
 assert.equal(await verifySignature(decode(invalid.candidateBinding.publicKey),new Uint8Array(Buffer.from(invalid.messageHex,'hex')),decode(invalid.candidateBinding.signature)),true);
 await assert.rejects(pairing.parseInvitationJSON(JSON.stringify(invalid.invitation)));
 await assert.rejects(pairing.parsePublicRecord(JSON.stringify(invalid.record)));
 const current=await pairing.parsePublicRecord(JSON.stringify(invalid.currentRecord));
 await assert.rejects(pairing.updateBinding(current,invalid.candidateBinding));
});
