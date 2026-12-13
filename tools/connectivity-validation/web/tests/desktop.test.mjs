import test from 'node:test';
import assert from 'node:assert/strict';
import {openDesktop} from '../src/desktop.mjs';
// The fake is only the authenticated byte transport boundary; no mock Host is
// counted as interoperability. Actual prost codecs have Rust and browser tests.
function fixture(overrides={}) {
 let reader,closed=false;const sent=[];
 const identity={hostID:'host',epoch:'epoch',protocolRevision:3};
 const session={maxBulkStreams:0,maxFrameBytes:1048576,async sendFrame(b){sent.push(JSON.parse(new TextDecoder().decode(b)));},receiveFrame(){return new Promise(resolve=>{reader=resolve;});},async close(){closed=true;}};
 const wasm={desktop_hello:id=>new TextEncoder().encode(JSON.stringify({kind:'hello',id})),desktop_request:(id,operation)=>new TextEncoder().encode(JSON.stringify({id,operation})),desktop_event:raw=>new TextDecoder().decode(raw)};
 const emit=e=>reader(new TextEncoder().encode(JSON.stringify(e)));
 return {session,wasm,sent,emit,identity,get closed(){return closed;},welcome(){emit({kind:'welcome',id:'web-hello',identity,profile:2,role:1,desktop:true,...overrides});}};
}
test('one DESKTOP handshake and one reader demultiplex concurrent read-only replies',async()=>{
 const f=fixture(),opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();const desktop=await opening;
 assert.deepEqual(f.sent,[{kind:'hello',id:'web-hello'}]);
 const snapshot=desktop.read('snapshot'),projects=desktop.read('projects');await Promise.resolve();
 f.emit({kind:'reply',id:'web-2',identity:f.identity,result:'projects',count:1});await Promise.resolve();await Promise.resolve();
 f.emit({kind:'reply',id:'web-1',identity:f.identity,result:'snapshot',count:2});
 assert.equal((await projects).count,1);assert.equal((await snapshot).count,2);
 await assert.rejects(desktop.read('submitInput'),/read-only/);await desktop.close();
});
test('handshake refuses wrong Host/profile/revision/epoch/role before business',async()=>{
 for(const bad of [{profile:1},{role:2},{identity:{hostID:'other',epoch:'epoch',protocolRevision:3}},{identity:{hostID:'host',epoch:'',protocolRevision:3}},{identity:{hostID:'host',epoch:'epoch',protocolRevision:4}}]) {
 const f=fixture(bad),opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();await assert.rejects(opening,/DESKTOP/);assert.equal(f.closed,true);assert.equal(f.sent.length,1);
 }
});
test('changed epoch, duplicate welcome and unknown request id fail all pending reads',async()=>{
 for(const invalid of [{kind:'welcome'},{kind:'reply',id:'unknown',result:'snapshot'},{kind:'reply',id:'web-1',result:'snapshot',identity:{hostID:'host',epoch:'new',protocolRevision:3}}]){
 const f=fixture(),opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();const d=await opening;const read=d.read('snapshot');await Promise.resolve();f.emit({identity:f.identity,...invalid});await assert.rejects(read,/DESKTOP/);assert.equal(f.closed,true);
 }
});
test('a session cannot create a second handshake or reader',async()=>{
 const f=fixture(),opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();const d=await opening;
 const second=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});
 // The duplicate must reject immediately, before waiting for another Welcome.
 const winner=await Promise.race([second.then(()=>false,()=>true),new Promise(resolve=>setImmediate(()=>resolve('pending')))]);
 assert.equal(winner,true);
 assert.equal(f.sent.length,1);await d.close();
});
test('resource grants share the DESKTOP reader and cancellation preserves read-only control',async()=>{
 const f=fixture();f.wasm.desktop_resource_request=(id,epoch,json)=>new TextEncoder().encode(JSON.stringify({id,epoch,...JSON.parse(json)}));
 let opened=0,cancelled=0;
 f.session.openResource=async()=>{opened++;return {async finish_request(){},async cancel(){cancelled++;},free(){}};};
 const opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();const d=await opening;
 const preparing=d.prepareResource({transferID:'t',direction:2,totalBytes:'3',provider:1,sessionID:'s',imageID:'i'});await new Promise(setImmediate);
 const id=f.sent.at(-1).id;
 f.emit({kind:'reply',id,identity:f.identity,result:'resource-prepared',grant:{requestID:id,epoch:'epoch',transferID:'t',direction:2,length:'3',totalBytes:'3',offset:'0'},grantWire:[1]});
 const handle=await preparing;assert.equal(opened,1);
 const cancel=handle.cancel();await new Promise(setImmediate);
 f.emit({kind:'reply',id:f.sent.at(-1).id,identity:f.identity,result:'acknowledged'});await cancel;assert.equal(cancelled,1);
 const read=d.read('snapshot');await Promise.resolve();f.emit({kind:'reply',id:f.sent.at(-1).id,identity:f.identity,result:'snapshot'});assert.equal((await read).result,'snapshot');await d.close();
});
test('control admission pressure never consumes preparation slots and resources recover after reads drain',async()=>{
 const f=fixture();f.wasm.desktop_resource_request=(id,epoch,json)=>new TextEncoder().encode(JSON.stringify({id,epoch,...JSON.parse(json)}));
 f.session.openResource=async()=>({async finish_request(){},async cancel(){},free(){}});
 const opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();const d=await opening;
 const reads=Array.from({length:16},()=>d.read('snapshot'));await Promise.resolve();
 const options={transferID:'t',direction:2,totalBytes:'3',provider:1,sessionID:'s',imageID:'i'};
 try{for(let i=0;i<6;i++){await assert.rejects(d.prepareResource(options),/budget/);assert.deepEqual(d.resourceStats(),{active:0,waiters:0});}}
 finally{for(const sent of f.sent.slice(1)){f.emit({kind:'reply',id:sent.id,identity:f.identity,result:'snapshot'});await new Promise(setImmediate);}await Promise.all(reads);}
 const preparing=d.prepareResource(options);await new Promise(setImmediate);const id=f.sent.at(-1).id;
 f.emit({kind:'reply',id,identity:f.identity,result:'resource-prepared',grant:{requestID:id,epoch:'epoch',transferID:'t',direction:2,length:'3',totalBytes:'3',offset:'0'},grantWire:[1]});
 const h=await preparing;const cancel=h.cancel();await new Promise(setImmediate);f.emit({kind:'reply',id:f.sent.at(-1).id,identity:f.identity,result:'acknowledged'});await cancel;await d.close();
});
test('pre-handle cancel and free failures still attempt every cleanup and preserve originating error',async()=>{
 const f=fixture();f.wasm.desktop_resource_request=(id,epoch,json)=>new TextEncoder().encode(JSON.stringify({id,epoch,...JSON.parse(json)}));
 let d,reads=[],cancelled=false,freed=false;
 f.session.openResource=async()=>({async finish_request(){reads=Array.from({length:16},()=>d.read('snapshot'));throw new Error('originating finish error');},async cancel(){cancelled=true;throw new Error('cancel error');},free(){freed=true;throw new Error('free error');}});
 const opening=openDesktop(f.session,{wasm:f.wasm,hostID:'host',role:'controller'});await Promise.resolve();f.welcome();d=await opening;
 const preparing=d.prepareResource({transferID:'t',direction:2,totalBytes:'3',provider:1,sessionID:'s',imageID:'i'});await new Promise(setImmediate);const id=f.sent.at(-1).id;
 f.emit({kind:'reply',id,identity:f.identity,result:'resource-prepared',grant:{requestID:id,epoch:'epoch',transferID:'t',direction:2,length:'3',totalBytes:'3',offset:'0'},grantWire:[1]});
 try{await assert.rejects(preparing,/originating finish error/);assert.equal(cancelled,true);assert.equal(freed,true);assert.deepEqual(d.resourceStats(),{active:0,waiters:0});}
 finally{const rejected=reads.map(p=>assert.rejects(p,/closed/));await d.close();await Promise.all(rejected);}
});
