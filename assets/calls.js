/* Tells Drakonyx every 20 seconds while a camera, microphone, shared screen or call is on, so that the tab stays awake.
   Joins the script in web.rs's `watch_input`, which has `s`. Doesn't keep any of them on itself. */
try{const kept={__proto__:null},{apply,getOwnPropertyDescriptor:own,defineProperty:define}=Reflect,Ref=WeakRef,deref=Ref.prototype.deref,then=Promise.prototype.then,later=setTimeout.bind(self),
get=(C,n)=>own(C.prototype,n).get,track=get(MediaStreamTrack,'readyState'),peer=get(RTCPeerConnection,'connectionState'),tracks=MediaStream.prototype.getTracks;
let live=[],timer=false;
const beat=()=>{timer=false;const still=[];for(let i=0;i<live.length;i++){const o=apply(deref,live[i][0],[]);if(!o)continue;const v=apply(live[i][1],o,[]);if(v!=='ended'&&v!=='closed'&&v!=='failed')still[still.length]=live[i]}
live=still;if(live.length){s('call');if(!timer){timer=true;later(beat,20000)}}};
const add=(o,how)=>{live[live.length]=[new Ref(o),how];if(!timer)beat()};
const put=(C,n,f)=>{const d=own(C.prototype,n);if(d){d.value=new Proxy(d.value,{__proto__:null,apply:f});define(C.prototype,n,d)}};
const media=(f,t,a)=>{const p=apply(f,t,a);apply(then,p,[m=>{const all=apply(tracks,m,[]);for(let i=0;i<all.length;i++)add(all[i],track)},()=>{}]);return p};
put(RTCPeerConnection,'setRemoteDescription',(f,t,a)=>{try{add(t,peer)}catch{}return apply(f,t,a)});
if(self.MediaDevices){put(MediaDevices,'getUserMedia',media);put(MediaDevices,'getDisplayMedia',media);}
}catch{}
