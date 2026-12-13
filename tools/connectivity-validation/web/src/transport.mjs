import {reserveBytes,byteStats} from './budget.mjs';
import {createIdentity, verifyPairingBinding, pairTranscript} from './identity.mjs';
import {bytes,same,challengeFromJSON,pairingPinCopy,WEB_FRAME_BYTES} from './protocol.mjs';
let activeOwner=null;
export function validateRelay(value) {
  const url=new URL(value);
  if(url.protocol!=='https:' || url.username || url.password || url.search || url.hash || value.includes('?') || value.includes('#')) throw new Error('explicit HTTPS relay required');
  return url.href;
}
// Validation harness input only, not the product QR/link format. This synchronous
// function must run before init(), fetch(), or any other asynchronous work.
export function consumeInvitation(location=globalThis.location,history=globalThis.history) {
  const url=new URL(location.href), fragment=url.hash;
  url.hash=''; history.replaceState(history.state,'',url.href);
  if(!/^#invite=[a-fA-F0-9]{32}$/.test(fragment)) throw new Error('invalid validation invitation');
  return Uint8Array.from(fragment.slice(8).match(/../g),v=>parseInt(v,16));
}
async function loadWasm() {const wasm=await import('../pkg/meerkat_browser_probe.js'); await wasm.default(); return wasm;}
function timeout(work,ms) {
  let timer; const expiry=new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error('peer deadline exceeded')),ms);});
  return Promise.race([work,expiry]).finally(()=>clearTimeout(timer));
}
export async function preparePeer({relay,wasm,lifecycle=globalThis.document,windowLifecycle=globalThis.window}={}) {
  if(relay!==undefined)relay=validateRelay(relay);
  if(activeOwner) throw new Error('page already has a peer owner');
  const reservation={}; activeOwner=reservation;
  let endpoint,identity,closed=false,closeWork=null,connected=false,connecting=false,observedFrame=0;
  const observe=ep=>{if(ep)observedFrame=Math.max(observedFrame,ep.max_received_frame?.()??0);};
  const inflight=new Set(),listeners=[],closeObservers=new Set();
  const track=work=>{inflight.add(work);work.finally(()=>inflight.delete(work)).catch(()=>{});return work;};
  const close=()=>{
    if(closeWork) return closeWork;
    closed=true; identity=null;
    for(const [surface,name,fn] of listeners)surface.removeEventListener(name,fn);
    listeners.length=0;
    const closingEndpoint=endpoint;observe(closingEndpoint);endpoint=null;
    closeWork=(async()=>{
      try {
        if(closingEndpoint) {
          try {await closingEndpoint.close();}
          finally {observe(closingEndpoint);await Promise.allSettled([...inflight]);observe(closingEndpoint);await Promise.allSettled([...closeObservers].map(f=>f()));closeObservers.clear();closingEndpoint.free();}
        }
      } finally {if(activeOwner===reservation)activeOwner=null;}
    })();
    return closeWork;
  };
  // Install the guard synchronously: lifecycle events during module loading or
  // WebCrypto generation must cancel preparation as well as an active session.
  const on=(surface,name,fn)=>{if(surface){surface.addEventListener(name,fn);listeners.push([surface,name,fn]);}};
  const disconnect=()=>{void close().catch(()=>{});};
  const ensureOpen=()=>{
    if(closed)throw new Error('peer owner closed');
    if(lifecycle?.visibilityState==='hidden'){disconnect();throw new Error('peer owner hidden');}
  };
  try {
    on(windowLifecycle??lifecycle,'pagehide',disconnect);
    on(lifecycle,'freeze',disconnect);
    on(lifecycle,'visibilitychange',()=>{if(lifecycle.visibilityState==='hidden')disconnect();});
    ensureOpen();
    wasm=await (wasm??loadWasm());
    ensureOpen();
    const preparedEndpoint=new wasm.PeerEndpoint();
    // A constructor supplied by the host page may itself dispatch an event.
    // Dispose this uninstalled endpoint rather than repopulating a closed owner.
    if(closed || lifecycle?.visibilityState==='hidden') {
      try {await preparedEndpoint.close();} finally {preparedEndpoint.free();}
      throw new Error('peer owner closed');
    }
    endpoint=preparedEndpoint;
    const preparedIdentity=await createIdentity();
    ensureOpen(); // late CryptoKey references stay local and are released on rejection
    identity=preparedIdentity;
    const endpointID=endpoint.endpoint_id();
    // One page owns one temporary identity. Hidden/frozen pages disconnect and
    // require explicit pairing again; no shared worker, storage, or key reuse.
    const owner=Object.freeze({endpointID,close,async connectPeer({pin,invitation,relays,name='Temporary browser',signal}={}) {
      if(closed)throw new Error('peer owner closed');
      if(connected || connecting)throw new Error('peer owner already used');
      connecting=true;
      let secret,abort;
      try {
        pin=pairingPinCopy(pin);
        secret=bytes(invitation,16).slice();
        const advertised=relays?.includes(relay)?relay:relays?.[0];
        const destination=validateRelay(relays===undefined?relay:advertised);
        if(signal?.aborted)throw new Error('peer cancelled');
        abort=()=>{void close().catch(()=>{});}; signal?.addEventListener('abort',abort,{once:true});
        // Dial by the QR's Iroh key; the full binding arrives in the challenge.
        const remote=hex(pin.endpointID);
        const connection=JSON.parse(await timeout(track(endpoint.dial(remote,destination)),20_000));
        const auth=async()=>{
          await track(endpoint.send_control(wasm.peer_hello()));
          const c=challengeFromJSON(wasm.peer_challenge(await track(endpoint.receive_control())));
          const remoteID=bytes(connection.remoteEndpoint,32),exporter=bytes(connection.exporter,32);
          if(!same(remoteID,pin.endpointID) || !await verifyPairingBinding(c.binding,pin))throw new Error('peer binding rejected');
          const context={version:1,hostEndpoint:remoteID,clientEndpoint:bytes(endpoint.local_id(),32),nonce:c.nonce,exporter,connectionID:c.connectionID,deviceID:'',maxFrameBytes:c.maxFrameBytes,maxBulkStreams:c.maxBulkStreams};
          if(closed || !identity)throw new Error('peer owner closed');
          const signature=await identity.sign(pairTranscript(context,secret,identity.publicKey,name));
          if(closed || !identity)throw new Error('peer owner closed');
          const proof=wasm.peer_pair(secret,identity.publicKey,name,signature);
          try {await track(endpoint.send_control(proof));} finally {proof.fill(0);secret.fill(0);}
          const reply=JSON.parse(wasm.peer_authenticated(await track(endpoint.receive_control())));
          if(!same(bytes(reply.connectionID,32),c.connectionID) || typeof reply.deviceID!=='string' || !reply.deviceID.length || new TextEncoder().encode(reply.deviceID).length>256)throw new Error('peer authentication rejected');
          if(!endpoint.relay_selected())throw new Error('selected relay path not confirmed');
          endpoint.authenticate(c.maxFrameBytes,c.maxBulkStreams); connected=true;
          let sending=Promise.resolve(),receiving=Promise.resolve(),queuedBytes=0,queuedReaders=0,receiveBytes=0,maxReceived=0;const leased=new Map(),receiveReservations=new Set();closeObservers.add(()=>{for(const release of receiveReservations)release();leased.clear();});
          const fail=async error=>{observe(endpoint);void close().catch(()=>{});for(const release of receiveReservations)release();leased.clear();throw error;};
          return Object.freeze({deviceID:reply.deviceID,hostID:c.binding.hostID,endpointID,maxFrameBytes:c.maxFrameBytes,maxBulkStreams:c.maxBulkStreams,path:'relay',close,onClose(fn){closeObservers.add(fn);return ()=>closeObservers.delete(fn);},
            memoryStats:()=>({...byteStats(),sendReservedBytes:queuedBytes,receiveReservedBytes:receiveBytes,maxReceivedFrame:Math.max(maxReceived,observedFrame,endpoint?.max_received_frame?.()??0)}),
            releaseFrame(frame){const release=leased.get(frame);if(release){leased.delete(frame);release();}},
            openResource(grant,request,epoch,direction) {
              if(closed || c.maxBulkStreams<1 || !Array.isArray(grant) || grant.length>8192)return Promise.reject(new Error('resource grant budget exceeded'));
              const release=reserveBytes(4*8192);return track(endpoint.open_resource(Uint8Array.from(grant),request,epoch,direction)).finally(release);
            },
            sendFrame(frame) {
              if(closed)return Promise.reject(new Error('peer owner closed'));
              // Refuse before copying; budget includes callers queued behind a
              // slow writer. Rust chunks the envelope to <=64 KiB writes.
              if(!(frame instanceof Uint8Array))return Promise.reject(new Error('peer frame must be Uint8Array')); if(!frame.length || frame.length>c.maxFrameBytes || queuedBytes+frame.length*4>6*WEB_FRAME_BYTES)return Promise.reject(new Error('peer send budget exceeded'));
              const release=reserveBytes(frame.length*4);const copy=frame.slice();queuedBytes+=copy.length*4;
              const work=sending.then(async()=>{if(closed)throw new Error('peer owner closed');const envelope=wasm.peer_wrap_frame(copy,c.maxFrameBytes);try{await track(endpoint.send_control(envelope));}finally{envelope.fill(0);}});
              sending=work.catch(()=>{});return work.catch(fail).finally(()=>{queuedBytes-=copy.length*4;copy.fill(0);release();});
            },
            receiveFrame() {
              if(closed)return Promise.reject(new Error('peer owner closed'));
              if(queuedReaders>=16 || receiveBytes+4*c.maxFrameBytes>6*WEB_FRAME_BYTES)return Promise.reject(new Error('peer receive queue exceeded'));
              queuedReaders++;receiveBytes+=4*c.maxFrameBytes;const releaseGlobal=reserveBytes(4*c.maxFrameBytes);let reserved=true;const release=()=>{if(reserved){reserved=false;releaseGlobal();receiveBytes-=4*c.maxFrameBytes;receiveReservations.delete(release);}};receiveReservations.add(release);
              const work=receiving.then(async()=>{if(closed)throw new Error('peer owner closed');const envelope=await track(endpoint.receive_control());try{maxReceived=Math.max(maxReceived,envelope.length);const frame=wasm.peer_unwrap_frame(envelope);leased.set(frame,release);return frame;}finally{envelope.fill(0);}});
              receiving=work.catch(()=>{});return work.catch(error=>{release();return fail(error);}).finally(()=>{queuedReaders--;});
            }
          });
        };
        return await timeout(auth(),10_000);
      } catch(error) {await close();throw error;}
      finally {secret?.fill(0);signal?.removeEventListener('abort',abort);}
    }});
    return owner;
  } catch(error) {await close();throw error;}
}
function hex(value){return [...value].map(b=>b.toString(16).padStart(2,'0')).join('');}
export async function connectPeer(options) {const owner=options.owner??await preparePeer(options);return owner.connectPeer(options);}
