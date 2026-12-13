// Landmark-guided piecewise affine animation; no generative intermediate frames.
const fs = require('node:fs');
const {spawnSync} = require('node:child_process');
process.chdir(__dirname);
fs.mkdirSync('keys',{recursive:true});
fs.mkdirSync('turn',{recursive:true});
for(let i=0;i<8;i++){const r=spawnSync('ffmpeg',['-v','error','-y','-i','source-anatomy-v2.png','-vf',`crop=iw/4:ih/2:iw/4*${i%4}:ih/2*${Math.floor(i/4)},scale=384:384:flags=lanczos`,'-frames:v','1',`keys/key-${String(i).padStart(2,'0')}.png`]);if(r.status!==0)throw Error(r.stderr.toString());}
for(let i=1;i<8;i++){const name=`keys/key-${String(i).padStart(2,'0')}.png`;const r=spawnSync('ffmpeg',['-v','error','-y','-i',name,'-i','keys/key-00.png','-filter_complex',"[0:v][1:v]blend=all_expr='A*clip((190-Y)/45,0,1)+B*(1-clip((190-Y)/45,0,1))',format=rgba",'-frames:v','1','keys/fixed.png']);if(r.status!==0)throw Error(r.stderr.toString());fs.renameSync('keys/fixed.png',name);}
const size=384;
const poses=[
  {id:0,left:[164,61],right:[216,61],nose:[191,82],jaw:[192,122]},
  {id:2,left:[181,61],right:[230,59],nose:[215,79],jaw:[205,126]},
  {id:3,left:[190,60],right:[237,59],nose:[231,76],jaw:[213,126]},
  {id:5,left:[201,60],right:[244,54],nose:[248,73],jaw:[216,123]},
];
function points(p){
  const fixed=[[0,0],[383,0],[383,190],[0,190],[190,19],[132,66],[150,111],[155,160],[230,160],[190,190]];
  const eye=(c)=>[[c[0]-10,c[1]],[c[0],c[1]-10],[c[0]+10,c[1]],[c[0],c[1]+10],c];
  return [...fixed,...eye(p.left),...eye(p.right),p.nose,[p.nose[0]-10,p.nose[1]+10],[p.nose[0]+8,p.nose[1]+7],p.jaw];
}
function circle(a,b,c){
  const d=2*(a[0]*(b[1]-c[1])+b[0]*(c[1]-a[1])+c[0]*(a[1]-b[1]));
  if(Math.abs(d)<1e-8)return null;
  const aa=a[0]**2+a[1]**2,bb=b[0]**2+b[1]**2,cc=c[0]**2+c[1]**2;
  const x=(aa*(b[1]-c[1])+bb*(c[1]-a[1])+cc*(a[1]-b[1]))/d;
  const y=(aa*(c[0]-b[0])+bb*(a[0]-c[0])+cc*(b[0]-a[0]))/d;
  return [x,y,(x-a[0])**2+(y-a[1])**2];
}
function triangulate(input){
  const n=input.length,ps=[...input,[-2000,-2000],[2000,-2000],[0,3000]];
  let ts=[[n,n+1,n+2]];
  for(let k=0;k<n;k++){
    const bad=ts.filter(t=>{const c=circle(...t.map(i=>ps[i]));return c&&(ps[k][0]-c[0])**2+(ps[k][1]-c[1])**2<=c[2]+1e-6;});
    const edges=new Map();
    for(const t of bad)for(let j=0;j<3;j++){const e=[t[j],t[(j+1)%3]].sort((a,b)=>a-b),key=e.join(',');edges.set(key,(edges.get(key)||0)+1);}
    ts=ts.filter(t=>!bad.includes(t));
    for(const [key,count]of edges)if(count===1)ts.push([...key.split(',').map(Number),k]);
  }
  return ts.filter(t=>t.every(i=>i<n));
}
function run(args,options={}){
  const r=spawnSync('ffmpeg',['-v','error',...args],{maxBuffer:16*1024*1024,...options});
  if(r.status!==0)throw Error(r.stderr.toString());return r.stdout;
}
const images=poses.map(p=>run(['-i',`keys/key-${String(p.id).padStart(2,'0')}.png`,'-f','rawvideo','-pix_fmt','rgba','-']));
for(const image of images)for(let i=0;i<image.length;i+=4)for(let c=0;c<3;c++)image[i+c]=Math.round(image[i+c]*image[i+3]/255);
const landmarks=poses.map(points);
function sample(image,x,y,ch){
  x=Math.max(0,Math.min(size-1,x));y=Math.max(0,Math.min(size-1,y));
  const xx=Math.floor(x),yy=Math.floor(y),fx=x-xx,fy=y-yy,x1=Math.min(xx+1,size-1),y1=Math.min(yy+1,size-1);
  return image[(yy*size+xx)*4+ch]*(1-fx)*(1-fy)+image[(yy*size+x1)*4+ch]*fx*(1-fy)+image[(y1*size+xx)*4+ch]*(1-fx)*fy+image[(y1*size+x1)*4+ch]*fx*fy;
}
for(let f=0;f<45;f++){
  // Smooth start and finish, while preserving the original pose order.
  const t=f/44,phase=(t*t*(3-2*t))*3,k=Math.min(2,Math.floor(phase)),u=phase-k;
  const a=landmarks[k],b=landmarks[k+1],middle=a.map((p,i)=>p.map((v,j)=>v*(1-u)+b[i][j]*u));
  const triangles=triangulate(a.map((p,i)=>p.map((v,j)=>(v+b[i][j])/2)));
  const out=Buffer.from(images[0]);
  for(const tri of triangles){
    const [p,q,r]=tri.map(i=>middle[i]);
    const d=(q[1]-r[1])*(p[0]-r[0])+(r[0]-q[0])*(p[1]-r[1]);if(Math.abs(d)<1e-7)continue;
    const minx=Math.max(0,Math.floor(Math.min(p[0],q[0],r[0]))),maxx=Math.min(383,Math.ceil(Math.max(p[0],q[0],r[0])));
    const miny=Math.max(0,Math.floor(Math.min(p[1],q[1],r[1]))),maxy=Math.min(189,Math.ceil(Math.max(p[1],q[1],r[1])));
    for(let y=miny;y<=maxy;y++)for(let x=minx;x<=maxx;x++){
      const w1=((q[1]-r[1])*(x-r[0])+(r[0]-q[0])*(y-r[1]))/d;
      const w2=((r[1]-p[1])*(x-r[0])+(p[0]-r[0])*(y-r[1]))/d,w3=1-w1-w2;
      if(Math.min(w1,w2,w3)<-1e-6)continue;
      const weights=[w1,w2,w3];
      const xy=(ps,axis)=>tri.reduce((sum,i,j)=>sum+ps[i][axis]*weights[j],0);
      const ax=xy(a,0),ay=xy(a,1),bx=xy(b,0),by=xy(b,1);
      for(let c=0;c<4;c++)out[(y*size+x)*4+c]=Math.round(sample(images[k],ax,ay,c)*(1-u)+sample(images[k+1],bx,by,c)*u);
    }
  }
  for(let i=0;i<out.length;i+=4)if(out[i+3]>0)for(let c=0;c<3;c++)out[i+c]=Math.min(255,Math.round(out[i+c]*255/out[i+3]));
  run(['-y','-f','rawvideo','-pix_fmt','rgba','-s','384x384','-i','-','-frames:v','1',`turn/frame-${String(f+1).padStart(3,'0')}.png`],{input:out});
}
// Ensure transition endpoints exactly match the hold poses.
fs.copyFileSync('keys/key-00.png','turn/frame-001.png');
fs.copyFileSync('keys/key-05.png','turn/frame-045.png');

fs.mkdirSync('frames',{recursive:true});
const decoded=[];
const eyePositions=[];
for(let pose=0;pose<=12;pose++){
  const f=1+Math.round(pose*44/12);
  const image=run(['-i',`turn/frame-${String(f).padStart(3,'0')}.png`,'-f','rawvideo','-pix_fmt','rgba','-']);
  decoded.push(image);
  const t=pose/12,phase=t*t*(3-2*t)*3,k=Math.min(2,Math.floor(phase)),u=phase-k;
  eyePositions.push(['left','right'].map(name=>poses[k][name].map((v,j)=>v*(1-u)+poses[k+1][name][j]*u)));
}
for(let pose=1;pose<=12;pose++){
  const out=Buffer.from(decoded[0]),turned=decoded[pose];
  for(let y=0;y<190;y++)for(let x=0;x<384;x++){
    const w=Math.min(1,pose/2)*Math.max(0,Math.min(1,(190-y)/45));
    for(let c=0;c<4;c++)out[(y*384+x)*4+c]=Math.round(turned[(y*384+383-x)*4+c]*w+out[(y*384+x)*4+c]*(1-w));
  }
  decoded.push(out);
  eyePositions.push(eyePositions[pose].map(([x,y])=>[383-x,y]));
}
for(let pose=0;pose<25;pose++){
  const name=`frames/frame-${String(pose).padStart(3,'0')}.png`;
  run(['-y','-f','rawvideo','-pix_fmt','rgba','-s','384x384','-i','-','-vf','scale=256:256:flags=lanczos','-frames:v','1',name],{input:decoded[pose]});
}
run(['-y','-framerate','30','-i','frames/frame-%03d.png','-frames:v','25','-vf','tile=25x1','-frames:v','1','sentry-atlas.png']);
console.log('Built 25 transparent open-eye poses, corrected paws and upward head pitch.');
