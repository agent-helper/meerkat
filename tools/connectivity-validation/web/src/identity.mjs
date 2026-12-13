// Peer-v1 canonical signature inputs. No persistence or key discovery: callers
// must supply trust imported from the explicit invitation/management channel.
const utf8 = new TextEncoder();
const domain = name => utf8.encode(`meerkat/1/${name}\0`);
const algorithm = {name:'ECDSA',hash:'SHA-256'};
function fixed(value, length) {
  if (!(value instanceof Uint8Array) || value.length !== length) throw new Error('invalid identity field');
  return value;
}
function key(value) {
  fixed(value,65);
  if (value[0] !== 4) throw new Error('invalid public key');
  return value;
}
function text(value, maximum, empty=false) {
  if (typeof value !== 'string') throw new Error('invalid identity text');
  // Reject lone surrogates: TextEncoder would silently substitute U+FFFD.
  if (!value.isWellFormed()) throw new Error('invalid identity text');
  const result=utf8.encode(value);
  if ((!empty && !result.length) || result.length>maximum) throw new Error('invalid identity text');
  return result;
}
function u32(value) {
  if (!Number.isInteger(value) || value<0 || value>0xffffffff) throw new Error('invalid integer');
  const out=new Uint8Array(4); new DataView(out.buffer).setUint32(0,value); return out;
}
function revision(value) {
  if (typeof value==='number' && Number.isSafeInteger(value)) value=BigInt(value);
  if (typeof value!=='bigint' || value<=0n || value>0xffffffffffffffffn) throw new Error('invalid revision');
  return value;
}
function concat(...parts) {
  const out=new Uint8Array(parts.reduce((n,v)=>n+v.length,0)); let offset=0;
  for (const part of parts) { out.set(part,offset); offset+=part.length; } return out;
}
function field(value) { return concat(u32(value.length),value); }
function equal(a,b) { return a.length===b.length && a.every((byte,i)=>byte===b[i]); }
export function bindingTranscript(binding) {
  const rev=new Uint8Array(8); new DataView(rev.buffer).setBigUint64(0,revision(binding.revision));
  return concat(domain('identity-binding'),field(text(binding.hostID,1024)),field(key(binding.publicKey)),fixed(binding.endpointID,32),rev);
}
export function authTranscript(context) {
  const {version=1,maxFrameBytes,maxBulkStreams}=context;
  if (version!==1) throw new Error('incompatible peer version');
  if (!Number.isInteger(maxFrameBytes) || maxFrameBytes<1 || maxFrameBytes>128*1024*1024 || !Number.isInteger(maxBulkStreams) || maxBulkStreams<0 || maxBulkStreams>4) throw new Error('invalid capabilities');
  return concat(domain('device-auth'),u32(version),
    ...['hostEndpoint','clientEndpoint','nonce','exporter','connectionID'].map(name=>fixed(context[name],32)),
    field(text(context.deviceID,256,true)),u32(maxFrameBytes),u32(maxBulkStreams));
}
export function pairTranscript(context,invitation,publicKey,name) {
  if (context.deviceID!=='') throw new Error('pair context must have empty device ID');
  return concat(domain('device-pair'),field(authTranscript(context)),fixed(invitation,16),key(publicKey),field(text(name,256)));
}
export async function verifySignature(publicKey,message,signature) {
  try {
    key(publicKey); fixed(signature,64);
    const imported=await crypto.subtle.importKey('raw',publicKey,{name:'ECDSA',namedCurve:'P-256'},false,['verify']);
    return await crypto.subtle.verify(algorithm,imported,signature,message);
  } catch { return false; }
}
export async function verifyBinding(binding,trusted) {
  try {
    if (binding.hostID!==trusted.hostID || !equal(key(binding.publicKey),key(trusted.publicKey)) ||
        !equal(fixed(binding.endpointID,32),fixed(trusted.endpointID,32)) || revision(binding.revision)<revision(trusted.revision)) return false;
    return await verifySignature(binding.publicKey,bindingTranscript(binding),binding.signature);
  } catch { return false; }
}
export async function verifyPairingBinding(binding,pin) {
  try {
    const transcript=bindingTranscript(binding);
    const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',transcript));
    return equal(binding.endpointID,fixed(pin.endpointID,32)) &&
      equal(digest,fixed(pin.bindingDigest,32)) &&
      await verifySignature(binding.publicKey,transcript,binding.signature);
  } catch { return false; }
}
// Each invocation creates a distinct temporary device. The private CryptoKey is
// nonexportable and closure-held; refreshing the page requires explicit re-pairing.
export async function createIdentity() {
  const pair=await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},false,['sign','verify']);
  const publicKey=new Uint8Array(await crypto.subtle.exportKey('raw',pair.publicKey));
  return Object.freeze({publicKey,async sign(message) {
    if (!(message instanceof Uint8Array) || message.length>65536) throw new Error('invalid signature message');
    return fixed(new Uint8Array(await crypto.subtle.sign(algorithm,pair.privateKey,message)),64);
  }});
}
