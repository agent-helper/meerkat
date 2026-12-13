// Conservative reservations include JS/Wasm bridge copies. Runtime/QUIC heap
// and buffers deliberately retained by the caller are reported separately.
let retained=0,peak=0;
export function reserveBytes(n){
 if(!Number.isSafeInteger(n)||n<0||retained+n>128*1024*1024)throw new Error('global byte budget exceeded');
 retained+=n;peak=Math.max(peak,retained);let released=false;
 return ()=>{if(!released){released=true;retained-=n;}};
}
export function byteStats(){return {retainedBytes:retained,peakReservedBytes:peak,partitionLimit:128*1024*1024,combinedApplicationLimit:256*1024*1024};}
