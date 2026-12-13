import test from 'node:test';
import assert from 'node:assert/strict';
import { consumeInvitation, validateRelay, preparePeer } from '../src/transport.mjs';

test('relay policy rejects credentials, query, fragment and insecure transport', () => {
  assert.equal(validateRelay('https://relay.example/'), 'https://relay.example/');
  for (const url of ['http://relay.example','https://u:p@relay.example','https://relay.example/?key=s','https://relay.example/#secret']) assert.throws(() => validateRelay(url));
});
test('fragment is removed synchronously before parsing even when malformed', () => {
  const location={href:'https://local.example/peer.html#invite=bad'};
  let cleaned=false; const history={state:null,replaceState(_state,_title,url){ cleaned=true; assert.equal(url,'https://local.example/peer.html'); }};
  assert.throws(()=>consumeInvitation(location,history)); assert.equal(cleaned,true);
  location.href='https://local.example/peer.html#invite='+'06'.repeat(16);
  assert.deepEqual(consumeInvitation(location,history),new Uint8Array(16).fill(6));
});
test('one owner per page, fresh endpoint on next owner, cleanup before reuse', async () => {
  let id=0, closed=0;
  class Endpoint { constructor(){this.id=++id;} endpoint_id(){return String(this.id);} async close(){closed++;} free(){} }
  const wasm={PeerEndpoint:Endpoint};
  const owner=await preparePeer({wasm,relay:'https://relay.example'});
  assert.equal(owner.endpointID,'1');
  await assert.rejects(preparePeer({wasm,relay:'https://relay.example'}),/owner/);
  await owner.close(); await owner.close(); assert.equal(closed,1);
  await assert.rejects(owner.connectPeer({}),/closed/);
  const next=await preparePeer({wasm,relay:'https://relay.example'});
  assert.equal(next.endpointID,'2'); await next.close();
});
test('pagehide, freeze and hidden visibility release owner and business identity', async () => {
  for(const event of ['pagehide','freeze','visibilitychange']) {
    let closed=0; const listeners=new Map();
    const lifecycle={visibilityState:'visible',addEventListener(n,f){listeners.set(n,f);},removeEventListener(n){listeners.delete(n);}};
    class Endpoint {endpoint_id(){return 'ep';} async close(){closed++;} free(){} }
    const owner=await preparePeer({wasm:{PeerEndpoint:Endpoint},relay:'https://relay.example',lifecycle});
    lifecycle.visibilityState='hidden'; listeners.get(event)(); await owner.close();
    assert.equal(closed,1); assert.equal(listeners.size,0);
    await assert.rejects(owner.connectPeer({}),/closed/);
  }
});

const utf8=new TextEncoder(), decode=new TextDecoder();
const encode=v=>utf8.encode(JSON.stringify(v));
const parse=v=>JSON.parse(decode.decode(v));
const fixed=(n,length=32)=>new Uint8Array(length).fill(n);
async function handshakeHarness(change={}) {
  const {createIdentity,bindingTranscript,pairTranscript,verifySignature}=await import('../src/identity.mjs');
  const host=await createIdentity(),hostEndpoint=fixed(7),clientEndpoint=fixed(8),exporter=fixed(9),nonce=fixed(3),connectionID=fixed(5);
  const binding={hostID:'host-test',publicKey:host.publicKey,endpointID:hostEndpoint,revision:1n};
  binding.signature=await host.sign(bindingTranscript(binding));
  const jsonBinding={...binding,revision:'1',publicKey:[...binding.publicKey],endpointID:[...hostEndpoint],signature:[...binding.signature].map((v,i)=>change.badSignature&&i===0?v^1:v)};
  const challenge={version:1,maxFrameBytes:1048576,maxBulkStreams:0,nonce:[...nonce],connectionID:[...connectionID],binding:jsonBinding,...change.challenge};
  let phase=0,closes=0,proofValid=false,events=[],pendingRead=null,pairBytes=null,pairSecret=null,observed=0,freed=false;
  class Endpoint {
    endpoint_id(){return '08'.repeat(32);} local_id(){return clientEndpoint;}
    async dial(remote,relay){events.push('dial');assert.equal(remote,'07'.repeat(32));assert.equal(relay,'https://relay.example/');return JSON.stringify({remoteEndpoint:[...hostEndpoint],exporter:[...exporter]});}
    async send_control(value){events.push('send'); if(phase>=2)return; const v=parse(value); if(v.kind==='pair') {
      const context={version:1,hostEndpoint,clientEndpoint,nonce,exporter,connectionID,deviceID:'',maxFrameBytes:1048576,maxBulkStreams:0};
      proofValid=await verifySignature(Uint8Array.from(v.publicKey),pairTranscript(context,fixed(6,16),Uint8Array.from(v.publicKey),v.name),Uint8Array.from(v.signature));
    }}
    async receive_control(){events.push('receive');if(phase++===0)return encode(challenge);if(phase===2)return encode({deviceID:'temporary-1',connectionID:[...connectionID],...change.reply});if(change.observedPrefix){observed=change.observedPrefix;throw new Error('oversized prefix');}return new Promise((_resolve,reject)=>{pendingRead=reject;});}
    max_received_frame(){if(freed)throw new Error('getter after free');return observed;}
    authenticate(limit){assert.equal(limit,1048576);} relay_selected(){return change.relay!==false;}
    async close(){closes++;if(change.afterCloseObserved)observed=change.afterCloseObserved;pendingRead?.(new Error('closed'));}free(){freed=true;}
  }
  const wasm={PeerEndpoint:Endpoint,peer_hello:()=>encode({kind:'hello'}),peer_challenge:v=>decode.decode(v),peer_pair:(invitation,publicKey,name,signature)=>{pairSecret=invitation;return pairBytes=encode({kind:'pair',invitation:[...invitation],publicKey:[...publicKey],name,signature:[...signature]});},peer_authenticated:v=>decode.decode(v),peer_wrap_frame:v=>v,peer_unwrap_frame:v=>v};
  const owner=await preparePeer({wasm,relay:'https://other.example'});
  const bindingDigest=new Uint8Array(await crypto.subtle.digest('SHA-256',bindingTranscript(binding)));
  return {owner,options:{pin:{endpointID:hostEndpoint,bindingDigest},invitation:fixed(6,16),relays:['https://relay.example/'],name:'browser'},get proofValid(){return proofValid;},get pairBytes(){return pairBytes;},get pairSecret(){return pairSecret;},get closes(){return closes;},events};
}
test('auth verifies pinned host binding, channel context and proof before full-duplex session',async()=>{
  const h=await handshakeHarness();
  const session=await h.owner.connectPeer(h.options);
  assert.equal(h.proofValid,true);assert.equal(session.hostID,'host-test');assert.ok(h.pairSecret.every(n=>n===0));assert.ok(h.pairBytes.every(n=>n===0));assert.equal(session.path,'relay');assert.equal(session.maxBulkStreams,0);
  const read=session.receiveFrame();
  const rejection=assert.rejects(read,/closed/);
  await session.sendFrame(new Uint8Array([1,2,3])); // writer remains usable while reader waits
  await session.close();await rejection;assert.equal(h.closes,1);
  assert.deepEqual(h.options.invitation,fixed(6,16)); // caller still controls imported input
});
test('wrong binding, capability or connection echo rejects and closes owner',async()=>{
  for(const change of [{challenge:{maxBulkStreams:5}},{challenge:{version:2}},{reply:{connectionID:[...fixed(99)]}},{relay:false}]) {
    const h=await handshakeHarness(change);
    await assert.rejects(h.owner.connectPeer(h.options)); assert.equal(h.closes,1);
  }
  for(const change of [{badSignature:true},{wrongDigest:true}]) {
    const h=await handshakeHarness(change);
    if(change.wrongDigest)h.options.pin.bindingDigest[0]^=1;
    await assert.rejects(h.owner.connectPeer(h.options),/binding/);
    assert.equal(h.pairSecret,null);
    assert.equal(h.closes,1);
  }
});
test('rejected raw prefix maximum survives failed receive and endpoint close/free',async()=>{
 for(const afterCloseObserved of [0,1048578]){
  const h=await handshakeHarness({observedPrefix:1048577,afterCloseObserved});const session=await h.owner.connectPeer(h.options);
  await assert.rejects(session.receiveFrame(),/oversized prefix/);await session.close();
  assert.equal(session.memoryStats().maxReceivedFrame,afterCloseObserved||1048577);
  assert.equal(session.memoryStats().retainedBytes,0);
 }
});

function deferred() {let resolve;const promise=new Promise(r=>{resolve=r;});return {promise,resolve};}
function lifecycleHarness(visibilityState='visible') {
  const listeners=new Map();
  return {visibilityState,listeners,addEventListener(name,fn){listeners.set(name,fn);},removeEventListener(name){listeners.delete(name);},emit(name){listeners.get(name)?.();}};
}
test('initially hidden page rejects preparation before creating any endpoint',async()=>{
  let created=0,owner;
  class Endpoint {constructor(){created++;}endpoint_id(){return 'ep';}async close(){}free(){}}
  const lifecycle=lifecycleHarness('hidden');
  try {
    const result=await preparePeer({relay:'https://relay.example',wasm:{PeerEndpoint:Endpoint},lifecycle}).then(value=>({owner:value}),error=>({error}));
    owner=result.owner;
    assert.match(String(result.error),/hidden/);
    assert.equal(created,0);assert.equal(lifecycle.listeners.size,0);
  } finally {await owner?.close();}
});
test('hide or freeze while Wasm is deferred prevents late endpoint construction',async()=>{
  for(const event of ['visibilitychange','freeze','pagehide']) {
    const module=deferred(),lifecycle=lifecycleHarness();let created=0,owner;
    class Endpoint {constructor(){created++;}endpoint_id(){return 'ep';}async close(){}free(){}}
    const preparation=preparePeer({relay:'https://relay.example',wasm:module.promise,lifecycle});
    if(event==='visibilitychange')lifecycle.visibilityState='hidden';
    lifecycle.emit(event);module.resolve({PeerEndpoint:Endpoint});
    try {
      const result=await preparation.then(value=>({owner:value}),error=>({error}));owner=result.owner;
      assert.match(String(result.error),/closed/);assert.equal(created,0);assert.equal(lifecycle.listeners.size,0);
    } finally {await owner?.close();}
  }
});
test('hide or freeze during key generation disposes endpoint and never returns a late owner',async()=>{
  const original=crypto.subtle.generateKey;
  for(const event of ['visibilitychange','freeze','pagehide']) {
    const started=deferred(),key=deferred(),disposed=deferred(),lifecycle=lifecycleHarness();
    let closed=0,freed=0,owner;
    class Endpoint {endpoint_id(){return 'ep';}async close(){closed++;}free(){freed++;disposed.resolve();}}
    const pair=await original.call(crypto.subtle,{name:'ECDSA',namedCurve:'P-256'},false,['sign','verify']);
    crypto.subtle.generateKey=function(){started.resolve();return key.promise;};
    try {
      const preparation=preparePeer({relay:'https://relay.example',wasm:{PeerEndpoint:Endpoint},lifecycle});
      await started.promise;
      if(event==='visibilitychange')lifecycle.visibilityState='hidden';
      lifecycle.emit(event);key.resolve(pair);
      const result=await preparation.then(value=>({owner:value}),error=>({error}));owner=result.owner;
      assert.match(String(result.error),/closed/);
      await disposed.promise;assert.equal(closed,1);assert.equal(freed,1);assert.equal(lifecycle.listeners.size,0);
    } finally {crypto.subtle.generateKey=original;key.resolve(pair);await owner?.close();}
  }
  // A cancelled preparer cannot retain the reservation or replace a fresh owner.
  class Endpoint {endpoint_id(){return 'fresh';}async close(){}free(){}}
  const fresh=await preparePeer({relay:'https://relay.example',wasm:{PeerEndpoint:Endpoint}});
  assert.equal(fresh.endpointID,'fresh');await fresh.close();
});
