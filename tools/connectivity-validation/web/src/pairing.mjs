import {bindingTranscript,verifySignature} from './identity.mjs';
const encoder=new TextEncoder(), decoder=new TextDecoder('utf-8',{fatal:true});
const pairingPins=new WeakMap(), numberTokens=new WeakSet();
const freeze=value=>{if(value&&typeof value==='object'){for(const item of Object.values(value))freeze(item);Object.freeze(value);}return value;};
const fail=()=>{throw new Error('invalid peer pairing data');};
const size=s=>encoder.encode(s).length;
function text(s,max,empty=false){if(typeof s!=='string'||s.length>max||!s.isWellFormed()||(!empty&&!s.length)||size(s)>max)fail();return s;}
function encode(bytes){let raw='';for(const n of bytes)raw+=String.fromCharCode(n);return btoa(raw).replaceAll('+','-').replaceAll('/','_').replace(/=+$/,'');}
function decode(s,length){if(typeof s!=='string'||!/^[A-Za-z0-9_-]*$/.test(s)||s.length>12288)fail();let raw;try{raw=atob(s.replaceAll('-','+').replaceAll('_','/'));}catch{fail();}const b=Uint8Array.from(raw,c=>c.charCodeAt(0));if(encode(b)!==s||(length!==undefined&&b.length!==length))fail();return b;}
function decimal(s,nonzero=false){if(typeof s!=='string'||!/^(0|[1-9][0-9]*)$/.test(s)||s.length>20)fail();const n=BigInt(s);if(n>0xffffffffffffffffn||(nonzero&&n===0n))fail();return n;}
// JSON.parse discards duplicates and the raw integer spelling. This bounded
// recursive reader retains number tokens until schema validation, rejects all
// duplicate keys (including escaped equivalents), and never builds prototypes.
function strictJSON(source){
  text(source,8192);let p=0,depth=0;
  const ws=()=>{while(/[\x20\t\n\r]/.test(source[p]??'!'))p++;};
  const string=()=>{const start=p++;while(p<source.length){const c=source[p++];if(c==='"'){let s;try{s=JSON.parse(source.slice(start,p));}catch{fail();}if(!s.isWellFormed())fail();return s;}if(c==='\\')p++;}fail();};
  const value=()=>{ws();if(++depth>16)fail();let out;const c=source[p];
    if(c==='"')out=string();
    else if(c==='{'){p++;out=Object.create(null);ws();if(source[p]!=='}')while(true){ws();if(source[p]!=='"')fail();const k=string();if(Object.hasOwn(out,k))fail();ws();if(source[p++]!==':')fail();out[k]=value();ws();if(source[p]!==',')break;p++;}if(source[p++]!=='}')fail();}
    else if(c==='['){p++;out=[];ws();if(source[p]!==']')while(true){if(out.length>=64)fail();out.push(value());ws();if(source[p]!==',')break;p++;}if(source[p++]!==']')fail();}
    else {const m=/^(?:-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null)/.exec(source.slice(p));if(!m)fail();p+=m[0].length;out={rawNumber:m[0]};numberTokens.add(out);}
    depth--;return out;};
  const out=value();ws();if(p!==source.length)fail();return out;
}
function keys(value,names){if(!value||Array.isArray(value)||Object.keys(value).length!==names.length||names.some(n=>!Object.hasOwn(value,n)))fail();}
function integer(n,min,max){if(!numberTokens.has(n)||!/^\d+$/.test(n.rawNumber)||Number(n.rawNumber)<min||Number(n.rawNumber)>max)fail();return Number(n.rawNumber);}
function host(s){text(s,253);if(/[^\x21-\x7e]|[\[\]%/@?#\\]/.test(s))fail();
  if(s.includes(':')){try{const u=new URL('http://['+s+']/');if(!u.hostname.startsWith('['))fail();const ip=u.hostname.slice(1,-1),mapped=/^::ffff:([a-f0-9]+):([a-f0-9]+)$/.exec(ip);if(mapped){const hi=parseInt(mapped[1],16),lo=parseInt(mapped[2],16);return `::ffff:${hi>>>8}.${hi&255}.${lo>>>8}.${lo&255}`;}return ip;}catch{fail();}}
  if(/^[0-9.]+$/.test(s)){const parts=s.split('.');if(parts.length!==4||parts.some(n=>! /^(0|[1-9][0-9]{0,2})$/.test(n)||Number(n)>255))fail();return parts.map(Number).join('.');}
  const normalized=s.toLowerCase().replace(/\.$/,'');if(normalized.split('.').some(label=>label.length>63||! /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label)))fail();return normalized;
}
function routes(o){if(!Array.isArray(o.addresses)||o.addresses.length>8||!Array.isArray(o.relays)||o.relays.length>4)fail();
 const addresses=o.addresses.map(a=>{keys(a,['host','port']);return {host:host(a.host),port:integer(a.port,1,65535)};});
 const relays=o.relays.map(s=>{text(s,512);if(/[\x00-\x20\x7f@\\?#]/.test(s)||!/^https:\/\/[^/]+\/?$/i.test(s))fail();let u;try{u=new URL(s);}catch{fail();}if(u.protocol!=='https:'||!u.hostname||u.port==='0'||u.username||u.password||u.pathname!=='/'||size(u.href)>512)fail();return u.href;});
 if(new Set(addresses.map(a=>a.host+'|'+a.port)).size!==addresses.length||new Set(relays).size!==relays.length)fail();return {addresses,relays};
}
let endpointModule;
async function validEndpoint(bytes){
 endpointModule??=(async()=>{const wasm=await import('../pkg/meerkat_browser_probe.js');await wasm.default();return wasm;})();
 return (await endpointModule).peer_valid_endpoint(bytes);
}
async function binding(o){keys(o,['hostId','publicKey','endpointId','revision','signature']);text(o.hostId,1024);const b={hostID:o.hostId,publicKey:decode(o.publicKey,65),endpointID:decode(o.endpointId,32),revision:decimal(o.revision,true),signature:decode(o.signature,64)};
 if(!await validEndpoint(b.endpointID)||b.publicKey[0]!==4||!await verifySignature(b.publicKey,bindingTranscript(b),b.signature))fail();return {...o};
}
// The JSON invitation shape remains a validation fixture, separate from link parsing.
export async function parseInvitationJSON(json){const o=strictJSON(json);keys(o,['binding','addresses','relays','invitation','hostName','role','expiresUnixMs']);await binding(o.binding);text(o.hostName,256,true);if(!['owner','controller'].includes(o.role))fail();decode(o.invitation,32);decimal(o.expiresUnixMs);return freeze({...o,...routes(o)});}
export async function parsePublicRecord(json){const o=strictJSON(json);keys(o,['v','binding','minimumRevision','addresses','relays']);integer(o.v,2,2);await binding(o.binding);if(decimal(o.minimumRevision,true)!==decimal(o.binding.revision,true))fail();const out={...o,v:2,...routes(o)};if(size(JSON.stringify(out))>8192)fail();return out;}
function boundedJSON(value){
 let nodes=0,budget=0;
 const visit=(v,depth)=>{if(++nodes>128||depth>8)fail();
  if(typeof v==='string'){text(v,8192,true);budget+=size(v);}
  else if(v&&typeof v==='object'){const entries=Object.entries(v);if(entries.length>16)fail();for(const [k,item] of entries){text(k,64,true);budget+=size(k);visit(item,depth+1);}}
  else if(typeof v!=='number'||!Number.isSafeInteger(v))fail();
  if(budget>8192)fail();
 };visit(value,0);return JSON.stringify(value);
}
export async function updateBinding(current,candidate){const before=await parsePublicRecord(boundedJSON(current));await binding(candidate);candidate={...candidate};const b=before.binding;
 if(candidate.hostId!==b.hostId||candidate.publicKey!==b.publicKey||decimal(candidate.revision,true)<decimal(before.minimumRevision,true)||(candidate.revision===before.minimumRevision&&candidate.endpointId!==b.endpointId))fail();
 return parsePublicRecord(JSON.stringify({...before,binding:candidate,minimumRevision:candidate.revision}));
}
const pairingPrefix='meerkat://pair#';
const base32Alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
function decodePairingBase32(value) {
  if(!value||/[^A-Z2-7]/.test(value))fail();
  const length=Math.floor(value.length*5/8);
  if(length>8192||Math.ceil(length*8/5)!==value.length)fail();
  const out=new Uint8Array(length);
  let pending=0,bits=0,offset=0;
  for(const digit of value) {
    pending=(pending<<5)|base32Alphabet.indexOf(digit);
    bits+=5;
    if(bits>=8) {bits-=8;out[offset++]=pending>>>bits;pending&=(1<<bits)-1;}
  }
  if(pending!==0)fail();
  return out;
}
function relayAuthority(authority) {
  if(/[^!-~]|[/?#@\\%]/.test(authority))fail();
  let url;
  try {url=new URL('https://'+authority+'/');} catch {fail();}
  if(url.host!==authority||url.port==='0'||size(url.href)>512)fail();
  return url.href;
}
function directAuthority(authority) {
  const match=/^(\[[^\]]+\]|[^:]+):([1-9][0-9]{0,4})$/.exec(authority);
  if(!match)fail();
  const raw=match[1],name=host(raw.startsWith('[')?raw.slice(1,-1):raw),port=Number(match[2]);
  const canonicalHost=name.includes(':')?'['+name+']':name;
  if(port>65535||canonicalHost+':'+port!==authority)fail();
  return {host:name,port};
}
export async function parsePairingCode(bytes) {
  if(!(bytes instanceof Uint8Array)||bytes.length<=80||bytes.length>8192)fail();
  const endpointID=new Uint8Array(bytes.subarray(0,32));
  const bindingDigest=new Uint8Array(bytes.subarray(32,64));
  const addresses=[],relays=[];
  for(let offset=80;offset<bytes.length;) {
    let value=0,shift=0,byte;
    do {
      if(offset===bytes.length||shift>14)fail();
      byte=bytes[offset++];
      value|=(byte&127)<<shift;
      shift+=7;
    } while(byte&128);
    if(shift>7&&byte===0)fail(); // canonical LEB128
    const length=value>>>1;
    if(!length||offset+length>bytes.length)fail();
    let authority;
    try {authority=decoder.decode(bytes.subarray(offset,offset+length));} catch {fail();}
    if(size(authority)!==length)fail(); // reject an initial UTF-8 BOM
    offset+=length;
    if(value&1) {
      const address=directAuthority(authority);
      if(addresses.length===8||addresses.some(a=>a.host===address.host&&a.port===address.port))fail();
      addresses.push(address);
    } else {
      const relay=relayAuthority(authority);
      if(relays.length===4||relays.includes(relay))fail();
      relays.push(relay);
    }
  }
  const invitation=new Uint8Array(bytes.subarray(64,80));
  try {
    if(!await validEndpoint(endpointID))fail();
  } catch(error) {
    invitation.fill(0);
    throw error;
  }
  const parsed=freeze({addresses,relays});
  pairingPins.set(parsed,{endpointID,bindingDigest,invitation});
  return parsed;
}
export async function parsePairingLink(link) {
  if(typeof link!=='string'||size(link)>12288||!link.startsWith(pairingPrefix))fail();
  const bytes=decodePairingBase32(link.slice(pairingPrefix.length));
  try {return await parsePairingCode(bytes);} finally {bytes.fill(0);}
}
// Parsing only checks shape. The digest becomes a pin after the caller attests
// to the QR or authenticated export provenance.
export function trustInvitation(parsed,origin) {
  const fields=pairingPins.get(parsed);
  if(!fields||!['qr','authenticated-export'].includes(origin))fail();
  pairingPins.delete(parsed);
  const {invitation,...pin}=fields;
  return {pin,invitation,relays:[...parsed.relays]};
}
export function consumePairingFragment(location=globalThis.location,history=globalThis.history,expectedOrigin=globalThis.location.origin){
  const source=location.href,u=new URL(source),fragment=u.hash,hasQuery=Boolean(u.search);
  // Scrub synchronously, even for invalid input, before decoding/import/await.
  u.hash='';u.search='';history.replaceState(history.state,'',u.href);
  if(size(source)>12288||u.protocol!=='https:'||u.origin!==expectedOrigin||hasQuery||fragment.length<2)fail();
  return decodePairingBase32(fragment.slice(1));
}
