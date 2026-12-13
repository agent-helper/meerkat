// Only four transfers may own QUIC streams. Waiting callers retain metadata,
// never chunks. The caller owns source/sink buffers; upload clones <=64 KiB.
import {reserveBytes} from './budget.mjs';
export class ResourceSlots {
 #active=0;#waiters=[];#closed=false;
 stats(){return {active:this.#active,waiters:this.#waiters.length};}
 acquire(signal){
  if(this.#closed)return Promise.reject(new Error('resources closed'));
  if(signal?.aborted)return Promise.reject(new Error('resource cancelled'));
  if(this.#active<4){this.#active++;return Promise.resolve(this.#release());}
  if(this.#waiters.length>=16)return Promise.reject(new Error('resource waiter budget exceeded'));
  return new Promise((resolve,reject)=>{
   const entry={resolve,reject,signal};entry.abort=()=>{this.#waiters=this.#waiters.filter(w=>w!==entry);reject(new Error('resource cancelled'));};
   this.#waiters.push(entry);signal?.addEventListener('abort',entry.abort,{once:true});
  });
 }
 #release(){let released=false;return ()=>{if(released)return;released=true;this.#active--;const entry=this.#waiters.shift();if(entry){entry.signal?.removeEventListener('abort',entry.abort);this.#active++;entry.resolve(this.#release());}};}
 close(){this.#closed=true;for(const w of this.#waiters){w.signal?.removeEventListener('abort',w.abort);w.reject(new Error('resources closed'));}this.#waiters=[];}
}

export function resourceHandle(raw,{grant,cancelControl,release,signal,onDone}) {
 let closed=false,busy=false,complete=false,rawWork,closing;
 const cancel=()=>closing??=(async()=>{closed=true;signal?.removeEventListener('abort',abort);try{try{await raw.cancel();}finally{await Promise.allSettled(rawWork?[rawWork]:[]);}await cancelControl();}finally{try{raw.free();}finally{release();onDone();}}})();
 const abort=()=>{void cancel().catch(()=>{});};signal?.addEventListener('abort',abort,{once:true});
 const run=async work=>{if(closed||signal?.aborted)throw new Error('resource cancelled');if(busy)throw new Error('resource operation already pending');busy=true;try{return await work();}catch(e){await cancel();throw e;}finally{busy=false;}};
 const call=async(method,...args)=>{const reservation=reserveBytes(4*66560);try{rawWork=raw[method](...args);return await rawWork;}finally{rawWork=null;reservation();}};
 const finish=async method=>{const result=await run(async()=>JSON.parse(await call(method)));complete=true;await cancel();return result;};
 const handle=Object.freeze({grant,
  uploadChunk(chunk){if(!(chunk instanceof Uint8Array)||chunk.length===0||chunk.length>65536)return Promise.reject(new Error('resource chunk budget exceeded'));return run(async()=>{const release=reserveBytes(chunk.length);const copy=chunk.slice();try{await call('upload_chunk',copy);}finally{copy.fill(0);release();}});},
  finishUpload:()=>finish('finish_upload'),
  downloadChunk:()=>run(()=>call('download_chunk')),
  finishDownload:()=>finish('finish_download'),
  cancel,get complete(){return complete;}
 });
 if(signal?.aborted)abort();return handle;
}
