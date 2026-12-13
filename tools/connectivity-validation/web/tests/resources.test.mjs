import test from 'node:test';
import assert from 'node:assert/strict';
import {ResourceSlots,resourceHandle} from '../src/resources.mjs';
import {byteStats} from '../src/budget.mjs';
test('four active resources and sixteen cancellable waiters preserve slots after abort',async()=>{
 const slots=new ResourceSlots(),held=await Promise.all(Array.from({length:4},()=>slots.acquire()));
 const controllers=Array.from({length:16},()=>new AbortController());
 const waiting=controllers.map(c=>slots.acquire(c.signal));
 await assert.rejects(slots.acquire(),/budget/);
 const aborted=assert.rejects(waiting[0],/cancel/);controllers[0].abort();await aborted;
 const replacement=slots.acquire();held.pop()();const next=await waiting[1];
 slots.close();await Promise.all(waiting.slice(2).map(p=>assert.rejects(p,/closed/)));await assert.rejects(replacement,/closed/);
 for(const release of held)release();next();assert.deepEqual(slots.stats(),{active:0,waiters:0});
});
test('cancel retains bridge reservation until pending Wasm write settles and always frees slot',async()=>{
 let reject,freed=false,released=false;
 const raw={upload_chunk:()=>new Promise((_,r)=>{reject=r;}),async cancel(){reject(new Error('cancelled'));},free(){freed=true;}};
 const handle=resourceHandle(raw,{grant:{},cancelControl:async()=>{},release:()=>{released=true;},onDone(){}});
 const write=handle.uploadChunk(new Uint8Array(65536));
 assert.ok(byteStats().retainedBytes>=65536);
 const failed=assert.rejects(write,/cancel/);await handle.cancel();await failed;
 assert.equal(freed,true);assert.equal(released,true);assert.equal(byteStats().retainedBytes,0);
});
test('a resource free exception cannot strand its slot or suppress ownership cleanup',async()=>{
 let released=false,done=false;
 const h=resourceHandle({async cancel(){},free(){throw new Error('free failed');}},{grant:{},cancelControl:async()=>{},release:()=>{released=true;},onDone:()=>{done=true;}});
 await assert.rejects(h.cancel(),/free failed/);assert.equal(released,true);assert.equal(done,true);
});
