// Shape conversion only. Protobuf encoding/decoding is generated Rust prost.
export const WEB_FRAME_BYTES=1024*1024;
export function bytes(value,length) {
  if(length!==undefined&&value?.length!==length)throw new Error('invalid peer field');
  const out=value instanceof Uint8Array ? value : Array.isArray(value) && value.every(n=>Number.isInteger(n)&&n>=0&&n<=255) ? Uint8Array.from(value) : null;
  if(!out || (length!==undefined && out.length!==length)) throw new Error('invalid peer field');
  return out;
}
export function same(a,b) {return a.length===b.length && a.every((n,i)=>n===b[i]);}
export function challengeFromJSON(value) {
  const c=JSON.parse(value), b=c.binding;
  if(c.version!==1 || !Number.isInteger(c.maxFrameBytes) || c.maxFrameBytes<1 || c.maxFrameBytes>WEB_FRAME_BYTES || (!Number.isInteger(c.maxBulkStreams)||c.maxBulkStreams<0||c.maxBulkStreams>4)) throw new Error('invalid peer capabilities');
  return {...c,nonce:bytes(c.nonce,32),connectionID:bytes(c.connectionID,32),binding:{...b,publicKey:bytes(b.publicKey,65),endpointID:bytes(b.endpointID,32),signature:bytes(b.signature,64),revision:BigInt(b.revision)}};
}
export function pairingPinCopy(pin) {
  if(!pin)throw new Error('explicit pairing pin required');
  return Object.freeze({endpointID:bytes(pin.endpointID,32).slice(),bindingDigest:bytes(pin.bindingDigest,32).slice()});
}
