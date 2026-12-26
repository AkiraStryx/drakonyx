//! Stronger protection against fingerprinting: sites recognise a computer by the tiny differences in how
//! it draws and sounds, and by its hardware. This adds an invisible, ever different grain to what a page can
//! read back, and gives common answers about the hardware.

/// The script, to be run before a page's own scripts in every frame. The grain depends on `seed`, which is to be
/// random and new for each session, and on the site in the address bar: within a site it stays the same, as
/// something that changes all the time would stand out, but two sites can't compare theirs.
///
/// What it can't do: workers have no such script, so there a page still gets the real values, and it can tell that
/// they differ. Neither does it cover what a page draws with WebGL into a buffer of its own (used for
/// calculations and to find what the mouse is on, which must stay exact), or the list of fonts.
pub fn script(seed: u64) -> String {
    JS.replace("SEED", &format!("{seed:016x}"))
}

const JS: &str = r#"(()=>{"use strict";try{
// Pages can replace anything built in later on, so all that is needed then is kept here.
const {apply,defineProperty:define,getOwnPropertyDescriptor:own}=Reflect,mul=Math.imul,sub=Uint8Array.prototype.subarray;
const map=()=>{const m=new WeakMap;m.get=m.get;m.set=m.set;return m};
const host=o=>{try{return new URL(o).hostname}catch{return""}};
const above=location.ancestorOrigins,name=(above&&above.length&&host(above[above.length-1]))||host(self.origin);
const parts=name.split("."),short=/^(com?|net|org|gov|edu|ac|or|ne|go|gob)$/.test(parts[parts.length-2])&&parts[parts.length-1].length===2;
const site=/^[\d.]+$|:/.test(name)?name:parts.slice(short?-3:-2).join(".");
let A=0x9e3779b9,B=0x85ebca77;
for(const c of "SEED|"+site){A=mul(A^c.charCodeAt(0),0x9e3779b1);B=mul(B^c.charCodeAt(0),0x5f356495);A^=B>>>15;B^=A>>>13}
const mix=(a,b,c)=>{let h=A^mul(a,0x9e3779b1);h=mul(h^h>>>15,0x85ebca77)^mul(b,0xc2b2ae3d);h=mul(h^h>>>13,0x27d4eb2f)^c^B;
h=mul(h^h>>>15,0x2c1b3c6d);h=mul(h^h>>>12,0x297a2d39);return(h^h>>>15)>>>0};
// A frame's first, empty page can hand its window on to the next one, where all this is in place already.
const mark="_"+mix(1,2,3)+mix(4,5,6);
if(Function.prototype.toString.call(Object,mark)===mark)return;
// A proxy keeps the name, the length and the errors of the original.
const real=map(),put=(on,name,apply,kind="value")=>{try{const d=on&&own(on.prototype||on,name);if(!d||!d[kind])return;
const p=new Proxy(d[kind],{__proto__:null,apply});real.set(p,d[kind]);d[kind]=p;define(on.prototype||on,name,d)}catch{}};
const get=(on,name)=>{const d=on&&own(on.prototype,name);return d&&(d.get||d.value)};
put(Function.prototype,"toString",(f,t,a)=>a[0]===mark?mark:apply(f,real.get(t)||t,a));

// Changes a few pixels by the least possible amount. Only ones that differ from both neighbours, as in the soft edges
// of text: plain areas stay exact, which matters to pages that use colours to find what was clicked. It depends on
// a pixel's place and colour alone, so reading it by itself or with others gives the same. And doing it again changes
// nothing, so a picture that is read and put back many times doesn't wear down; for that it has to reckon the way
// a canvas keeps see-through colours, which is multiplied by how solid they are.
const like=(a,i,b,j)=>a[i]===b[j]&&a[i+1]===b[j+1]&&a[i+2]===b[j+2]&&a[i+3]===b[j+3];
const grain=(d,w,h,x0,y0,W,column)=>{const byte=d.BYTES_PER_ELEMENT===1,k=byte?1:255,sides=[0,0];let any=false;
const side=n=>sides[n]||(sides[n]=column&&column(n?x0+w:x0-1));
for(let y=0;y<h;y++)for(let x=((mix(y+y0,7,0)%17-x0)%17+17)%17;x<w;x+=17){const X=x+x0,i=(y*w+x)*4;
if(X<1||X>W-2||!(d[i+3]*k>=128))continue;
const l=x?d:side(0),r=x<w-1?d:side(1);
if(!l||!r||like(d,i,l,x?i-4:y*4)||like(d,i,r,x<w-1?i+4:y*4))continue;
const n=mix(X,y+y0,9)%3,c=i+n,scale=byte?d[i+3]/255:1023,was=Math.round(d[c]*scale);
const now=was&-2|mix(X,y+y0,(d[i+(n+1)%3]*k<<16|d[i+(n+2)%3]*k<<8|was>>1&255)^n)&1;
if(now!==was&&now<=(byte?d[i+3]:1023)){d[c]=byte?Math.round(now/scale):now/scale;any=true}}return any};

const canvas=(Canvas,Context,make,exports)=>{if(!Canvas||!Context)return;
const wide=get(Canvas,"width"),high=get(Canvas,"height"),context=get(Canvas,"getContext"),of=get(Context,"canvas");
const read=get(Context,"getImageData"),draw=get(Context,"drawImage"),write=get(Context,"putImageData"),about=get(Context,"getContextAttributes");
// A copy with grain, so that the one on the page isn't touched. Nothing if there is no place for any.
const copy=(c,w,h,how)=>{const to=make(w,h),g=apply(context,to,["2d",{__proto__:null,willReadFrequently:true,...how}]);
apply(draw,g,[c,0,0]);const rows=Math.max(1,262144/w|0);let any=false;
for(let y=0;y<h;y+=rows){const n=y+rows>h?h-y:rows,p=apply(read,g,[0,y,w,n]);if(grain(p.data,w,n,0,y,w)){apply(write,g,[p,0,y]);any=true}}
return any&&to};
const grainy=c=>{try{const w=apply(wide,c,[]),h=apply(high,c,[]);if(w*h<256)return c;
const to=copy(c,w,h);if(!to)return c;
// Only now is it sure that the canvas has a context, so asking for it doesn't create one.
const g=apply(context,c,["2d"]),a=g?about&&apply(about,g,[]):apply(context,c,["webgl2"])||apply(context,c,["webgl"]);
const colorSpace=a&&(a.colorSpace||a.drawingBufferColorSpace),colorType=a&&a.colorType;
return colorSpace&&colorSpace!=="srgb"||colorType&&colorType!=="unorm8"?copy(c,w,h,{colorSpace,...colorType&&{colorType}})||to:to}catch{return c}};
for(const e of exports)put(Canvas,e,(f,t,a)=>apply(f,grainy(t),a));
put(Context,"getImageData",(f,t,a)=>{const p=apply(f,t,a);try{const c=apply(of,t,[]),W=apply(wide,c,[]);
if(W*apply(high,c,[])<256)return p;
const w=p.width,h=p.height,x=(a[0]|0)+Math.min(0,a[2]|0),y=(a[1]|0)+Math.min(0,a[3]|0);
grain(p.data,w,h,x,y,W,x=>apply(f,t,[x,y,1,h,a[4]]).data)}catch{}return p})};
canvas(self.HTMLCanvasElement,self.CanvasRenderingContext2D,((make,doc)=>(w,h)=>{const c=apply(make,doc,["http://www.w3.org/1999/xhtml","canvas"]);
c.width=w;c.height=h;return c})(document.createElementNS,document),["toDataURL","toBlob"]);
canvas(self.OffscreenCanvas,self.OffscreenCanvasRenderingContext2D,(Off=>(w,h)=>new Off(w,h))(self.OffscreenCanvas),["convertToBlob"]);

for(const GL of [self.WebGLRenderingContext,self.WebGL2RenderingContext]){if(!GL)continue;
const ask=get(GL,"getParameter"),two=GL===self.WebGL2RenderingContext;
put(GL,"getParameter",(f,t,a)=>{const v=apply(f,t,a);if(typeof v!=="string")return v;const n=+a[0];
return n===37445?"Google Inc. (Intel)":n===37446?"ANGLE (Intel, Intel(R) UHD Graphics (0x00009BC4) Direct3D11 vs_5_0 ps_5_0, D3D11)":v});
put(GL,"readPixels",(f,t,a)=>{const v=apply(f,t,a);try{const x=a[0]|0,y=a[1]|0,w=a[2]|0,h=a[3]|0,d=a[6],is=n=>apply(ask,t,[n]);
// Only bytes from the picture on the page: other buffers hold calculations.
if(w*h<256||!d||d.BYTES_PER_ELEMENT!==1||a[4]!==6408||a[5]!==5121||is(two?36010:36006))return v;
let row=two&&is(3330)||w,from=a[7]|0;if(is(3333)===8)row+=row&1;if(two)from+=(is(3331)*row+is(3332))*4;
for(let n=0;n<h;n++)grain(apply(sub,d,[from+n*row*4,from+(n*row+w)*4]),w,1,x,y+n,x+w)}catch{}return v})}

// Sound: a millionth of the volume, on some samples. Once for each channel, as the page gets the real memory and
// not a copy. One that is still silent is the page's own to fill, and stays exact.
const seen=map(),samples=get(self.AudioBuffer,"getChannelData"),bend=(d,i,c)=>{d[i]*=1+(mix(i,c,9)/4294967296-.5)*2e-6};
const hiss=(b,c)=>{try{const d=apply(samples,b,[c]),n=d.length;let s=seen.get(b),i=0;if(!s)seen.set(b,s={__proto__:null});
if(s[c])return;s[c]=true;while(i<n&&!d[i])i++;if(i<n)for(i=mix(c,n,8)%37;i<n;i+=37)bend(d,i,c)}catch{}};
put(self.AudioBuffer,"getChannelData",(f,t,a)=>{if(a.length)hiss(t,a[0]>>>0);return apply(f,t,a)});
put(self.AudioBuffer,"copyFromChannel",(f,t,a)=>{if(a.length>1)hiss(t,a[1]>>>0);return apply(f,t,a)});
for(const n of ["getFloatFrequencyData","getFloatTimeDomainData","getByteFrequencyData","getByteTimeDomainData"])
put(self.AnalyserNode,n,(f,t,a)=>{const v=apply(f,t,a);try{const d=a[0],byte=n[3]==="B";
for(let i=mix(n.length,byte,6)%13;i<d.length;i+=13)if(!byte)bend(d,i,1);else if(d[i]&&d[i]!==128&&d[i]<255&&mix(i,d[i],5)&1)d[i]^=1}catch{}return v});

for(const n of ["hardwareConcurrency","deviceMemory"])put(self.Navigator,n,(f,t,a)=>apply(f,t,a)>=8?8:4,"get");
for(const [n,as] of [["availWidth","width"],["availHeight","height"]]){const f=get(self.Screen,as);put(self.Screen,n,(_,t,a)=>apply(f,t,a),"get")}
for(const n of ["availLeft","availTop"])put(self.Screen,n,(f,t,a)=>apply(f,t,a)&&0,"get");
delete Navigator.prototype.getBattery;delete self.BatteryManager;
}catch{}})()"#;

#[cfg(test)]
mod tests {
    use super::*;

    // What it does in a page is tested by tools/check-disguise.mjs, which needs a browser.
    #[test]
    fn carries_the_seed() {
        assert_eq!(JS.matches("SEED").count(), 1);
        assert!(script(255).contains("\"00000000000000ff|\""));
        assert_ne!(script(1), script(2));
        assert_eq!(script(1), script(1));
    }
}
