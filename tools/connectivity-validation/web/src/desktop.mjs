// A DESKTOP profile on the already paired control stream. Only this reader may
// consume business frames; resources use its bounded request demultiplexer.
import {ResourceSlots,resourceHandle} from './resources.mjs';
const usedSessions=new WeakSet();
export async function openDesktop(session,{wasm,hostID,role}={}) {
 if(usedSessions.has(session))throw new Error('DESKTOP session already used');
 usedSessions.add(session);
 const pending=new Map(),slots=new ResourceSlots(),resources=new Set();let closed=false,identity,sequence=0;
 const invalid=()=>new Error('DESKTOP protocol rejected');
 const stop=async(error=invalid(),closeSession=true)=>{if(closed)return;closed=true;slots.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(error);}pending.clear();if(closeSession)await session.close();await Promise.allSettled([...resources].map(h=>h.cancel()));};
 session.onClose?.(()=>stop(new Error('DESKTOP disconnected'),false));
 const wait=id=>new Promise((resolve,reject)=>{const timer=setTimeout(()=>{void stop(new Error('DESKTOP deadline exceeded'));},10_000);pending.set(id,{resolve,reject,timer});});
 const deliver=(id,event)=>{const p=pending.get(id);if(!p)throw invalid();if(p.operation&&event.result!==p.operation&&event.result!=='failure')throw invalid();pending.delete(id);clearTimeout(p.timer);p.resolve(event);};
 const check=i=>{if(!i||i.hostID!==hostID||i.protocolRevision!==3||typeof i.epoch!=='string'||!i.epoch.length||i.epoch.length>256||(identity&&i.epoch!==identity.epoch))throw invalid();};
 const welcomed=wait('web-hello');
 const reader=(async()=>{try{while(!closed){let frame,event;try{frame=await session.receiveFrame();event=JSON.parse(wasm.desktop_event(frame));}finally{if(frame){frame.fill(0);session.releaseFrame?.(frame);}}if(closed)return;check(event.identity);
  if(!identity){if(event.kind!=='welcome'||event.id!=='web-hello'||event.profile!==2||![1,2].includes(event.role)||(role!==undefined&&event.role!==({controller:1,owner:2})[role])||!event.desktop)throw invalid();identity=Object.freeze({...event.identity});deliver('web-hello',event);}
  else {if(event.kind!=='reply')throw invalid();deliver(event.id,event);}
 }}catch(error){await stop(error instanceof Error?error:invalid());}})();
 try{await Promise.all([session.sendFrame(wasm.desktop_hello('web-hello')),welcomed]);}
 catch(error){await stop(error);throw error;}
 void reader;
 const request=async(operation,encode,onAdmitted)=>{
  if(closed)throw invalid();if(pending.size>=16)throw new Error('DESKTOP request budget exceeded');
  const id=`web-${++sequence}`,reply=wait(id);pending.get(id).operation=operation;let frame;
  try{frame=encode(id);onAdmitted?.();await Promise.all([session.sendFrame(frame),reply.then(()=>{})]);return await reply;}
  catch(error){await stop(error);throw error;}finally{frame?.fill(0);}
 };
 const resourceRequest=(options,operation,onAdmitted)=>request(operation,id=>wasm.desktop_resource_request(id,identity.epoch,JSON.stringify(options)),onAdmitted);
 return Object.freeze({identity,
  async read(operation){if(!['snapshot','projects','models','settings','attachment-capabilities'].includes(operation))throw new Error('read-only operation required');return request(operation,id=>wasm.desktop_request(id,operation));},
  async prepareResource(options,{signal}={}){
   if(!options||typeof options.transferID!=='string'||options.transferID.length>128||![1,2].includes(options.direction))throw invalid();
   const input={direction:options.direction};for(const key of ['transferID','totalBytes','offset','length','uploadID','mediaType','sha256','sessionID','imageID']){const value=options[key];if(value===undefined)continue;if(typeof value!=='string'||value.length>1024)throw invalid();input[key]=value;}if(options.provider!==undefined){if(![1,2].includes(options.provider))throw invalid();input.provider=options.provider;}
   options=Object.freeze(input);const release=await slots.acquire(signal);let raw,handle,cancelling,admitted=false;
   const cancelControl=()=>cancelling??=(!admitted||closed?Promise.resolve():resourceRequest({transferID:options.transferID,cancel:true},'acknowledged').then(()=>{}));
   const abort=()=>{void cancelControl().catch(()=>{});};signal?.addEventListener('abort',abort,{once:true});
   try{
    if(signal?.aborted||closed)throw new Error('resource cancelled');
    const event=await resourceRequest(options,'resource-prepared',()=>{admitted=true;});
    if(event.result==='failure')throw new Error('resource request refused: '+event.code);
    const g=event.grant;
    if(!g||g.epoch!==identity.epoch||g.transferID!==options.transferID||g.direction!==options.direction||g.offset!==(options.offset??'0')||g.length!==(options.length??options.totalBytes)||g.totalBytes!==options.totalBytes)throw invalid();
    if(signal?.aborted||closed)throw new Error('resource cancelled');
    raw=await session.openResource(event.grantWire,g.requestID,identity.epoch,g.direction);
    if(signal?.aborted||closed)throw new Error('resource cancelled');
    if(g.direction===2)await raw.finish_request();
    handle=resourceHandle(raw,{grant:Object.freeze({...g}),cancelControl,release,signal,onDone:()=>resources.delete(handle)});resources.add(handle);return handle;
   }catch(error){
    // Cleanup failures must neither replace the originating failure nor retain a
    // slot not yet owned by a resourceHandle. Every cleanup is independent.
    try{if(raw){try{await raw.cancel();}catch{}try{raw.free();}catch{}}try{await cancelControl();}catch{}}
    finally{release();}
    throw error;
   }
   finally{signal?.removeEventListener('abort',abort);}
  },resourceStats:()=>slots.stats(),close:()=>stop(new Error('DESKTOP closed'))
 });
}
