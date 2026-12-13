#!/usr/bin/env python3
"""Measure equally optimized arm64 device apps and browser distribution files."""
import argparse,gzip,json,pathlib
p=argparse.ArgumentParser();p.add_argument('--probe',type=pathlib.Path,required=True);p.add_argument('--baseline',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);a=p.parse_args()
r={}
for name,path in [('probe',a.probe),('baseline',a.baseline)]:
 r[name]={'app_bytes':sum(f.stat().st_size for f in path.rglob('*') if f.is_file()),'executable_bytes':(path/'PeerProbe').stat().st_size}
r['delta_bytes']={k:r['probe'][k]-r['baseline'][k] for k in r['probe']}
r['wasm']=[{'name':f.name,'bytes':f.stat().st_size,'gzip_bytes':len(gzip.compress(f.read_bytes(),mtime=0))} for f in pathlib.Path(__file__).resolve().parent.joinpath('web/pkg').iterdir() if f.suffix in ('.wasm','.js')]
r['scope']='arm64 device; Rust release, Swift -O, dead-strip; entire harness versus empty SwiftUI shell; not product or App Store compressed delta'
a.output.write_text(json.dumps(r,indent=2)+'\n');print(json.dumps(r))
