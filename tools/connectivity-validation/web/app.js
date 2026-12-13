import init,{probe,cancel_probe,active_count,bytes_transferred,network_id} from './pkg/meerkat_browser_probe.js';
const wasm = await init();
window.probeMemoryBytes = () => wasm.memory.buffer.byteLength;
window.runProbe=async(bytes=1048576,slot=1,wrongPeer=false,timeout=600000)=>{
 const c=await(await fetch('/web-config?slot='+slot)).json();
 const id=wrongPeer?'a'.repeat(64):c.id;
 const result=await probe(id,c.relay,bytes,Uint8Array.from(atob(c.secretKey),x=>x.charCodeAt(0)),timeout);
 document.querySelector('#result').textContent=result;return result;
};
document.querySelector('#run').onclick=()=>window.runProbe().catch(e=>document.querySelector('#result').textContent='FAIL '+e);
window.cancelProbe=cancel_probe; window.activeProbeCount=active_count; window.probeReady=true;
window.probeBytes=bytes_transferred;
window.denialProbe=async(kind,slot=1)=>{
 const c=await(await fetch('/web-config?slot='+slot)).json();
 const key=kind==='identity'?crypto.getRandomValues(new Uint8Array(32)):Uint8Array.from(atob(c.secretKey),x=>x.charCodeAt(0));
 const endpoint_id=network_id(key);
 try {return {endpoint_id,unexpected:await probe(c.id,c.relay,1048576,key,4000)}}
 catch(e){return {endpoint_id,error:String(e),active:active_count(),bytes:bytes_transferred()}}
};
window.checkCancellation=async(slot=1)=>{
 const work=window.runProbe(134217728,slot).then(v=>({unexpected:v}),e=>({error:String(e)}));
 const readyDeadline=performance.now()+15000;
 while(bytes_transferred()===0 || active_count()===0){
  if(performance.now()>readyDeadline)throw Error('no active transfer progress before cancel');
  await new Promise(r=>setTimeout(r,20));
 }
 const before=bytes_transferred(),start=performance.now();
 const deadline=new Promise((_,reject)=>setTimeout(()=>reject(Error('cancel exceeded 1s')),1000));
 const result=await Promise.race([(async()=>{await cancel_probe();return await work})(),deadline]);
 const elapsed_ms=performance.now()-start;
 if(!result.error || result.error.includes('deadline') || active_count()!==0 || elapsed_ms>=1000)throw Error('invalid cancellation result '+JSON.stringify(result));
 return {bytes_before_cancel:before,elapsed_ms,result,active:active_count()};
};

window.checkBinding=async()=>{
 const f=await(await fetch('/binding-fixture')).json();
 const hex=s=>Uint8Array.from(s.match(/../g),b=>parseInt(b,16));
 const key=await crypto.subtle.importKey('raw',hex(f.public_sec1_hex),{name:'ECDSA',namedCurve:'P-256'},false,['verify']);
 const algorithm={name:'ECDSA',hash:'SHA-256'};
 const good=await crypto.subtle.verify(algorithm,key,hex(f.signature_p1363_hex),hex(f.message_hex));
 const bad=await crypto.subtle.verify(algorithm,key,hex(f.signature_p1363_hex),hex(f.wrong_message_hex));
 if(!good||bad)throw new Error('P256 binding fixture failed');
 return 'PASS P256/SHA256 Rust signature; modified exporter rejected';
};
