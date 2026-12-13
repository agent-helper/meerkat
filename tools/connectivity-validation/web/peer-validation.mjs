// Deliberately NO static imports. The browser evaluates dependency modules before
// a module body; keeping this bootstrap dependency-free makes scrubbing precede
// every Wasm/SDK import, asynchronous action, and relay connection.
let invitationSource=location.href,bootClosed=document.visibilityState==='hidden';
const cleanURL=new URL(location.href);
cleanURL.hash='';cleanURL.search='';
history.replaceState(history.state,'',cleanURL.href);
window.peerBootstrapFragmentCleared=true;
const status=value=>{document.querySelector('#peer-status').textContent=value;};
const clearInvitation=()=>{invitationSource=null;};
const bootClose=()=>{bootClosed=true;clearInvitation();};
if(bootClosed)clearInvitation();
window.addEventListener('pagehide',bootClose);
document.addEventListener('freeze',bootClose);
document.addEventListener('visibilitychange',()=>{if(document.visibilityState==='hidden')bootClose();});
try {
 const [wasm,{preparePeer},{consumePairingFragment,parsePairingCode,trustInvitation},{openDesktop}]=await Promise.all([
  import('./pkg/meerkat_browser_probe.js'),import('./src/transport.mjs'),import('./src/pairing.mjs'),import('./src/desktop.mjs')]);
 if(bootClosed)throw new Error('validation page closed');
 await wasm.default();
 if(bootClosed)throw new Error('validation page closed');
 let owner,session,desktop,lastMemory,lastStats;
 window.prepareValidationPeer=async relay=>{
  if(bootClosed)throw new Error('validation page closed');
  owner=await preparePeer({relay,wasm});status('Temporary endpoint ready for explicit relay preauthorization.');
  return {endpointID:owner.endpointID};
 };
 window.pairValidationPeer=async options=>{
  let invitation;
  try {
   let input=options;
   if(options.provenance){
    const source=consumePairingFragment({href:invitationSource},{replaceState(){}},location.origin);
    clearInvitation();
    try {
     const trusted=trustInvitation(await parsePairingCode(source),options.provenance);
     input={...trusted,name:options.name};
    } finally {source.fill(0);}
   }
   invitation=input.invitation;
   if(bootClosed)throw new Error('validation page closed');
   session=await owner.connectPeer(input);
   desktop=await openDesktop(session,{wasm,hostID:session.hostID});
   status('Authenticated DESKTOP service through the private relay.');
   return {deviceID:session.deviceID,endpointID:session.endpointID,maxFrameBytes:session.maxFrameBytes,maxBulkStreams:session.maxBulkStreams,path:session.path,identity:desktop.identity};
  }finally{invitation?.fill(0);clearInvitation();}
 };
 window.readValidationDesktop=operation=>desktop.read(operation);
 window.prepareValidationResource=(options,signal)=>desktop.prepareResource(options,{signal});
 window.validationResourceStats=()=>desktop?.resourceStats()??lastStats;
 window.probeInvalidValidationResource=async()=>{
  let raw;try{raw=await session.openResource([...wasm.validation_invalid_grant(desktop.identity.epoch)],'invalid-request',desktop.identity.epoch,2);await raw.finish_request();await raw.download_chunk();return false;}
  catch{return true;}finally{if(raw){await raw.cancel();raw.free();}}
 };
 window.validationMemory=()=>({js:session?.memoryStats()??lastMemory,wasm:JSON.parse(wasm.resource_memory()),linearMemoryBytes:wasm.wasm_linear_bytes()});
 window.closeValidationPeer=async()=>{clearInvitation();await desktop?.close();await owner?.close();lastMemory=session?.memoryStats();lastStats=desktop?.resourceStats();session=null;desktop=null;owner=null;status('Temporary identity released.');};
 window.peerValidationReady=true;status('Ready: prepare a temporary endpoint before pairing.');
}catch {clearInvitation();status('Validation page unavailable.');}
