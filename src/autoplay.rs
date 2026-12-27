//! Keeps videos and sounds from starting by themselves. The web engine has a rule of its own for that, but it takes
//! opening an address for a click, holds for all sites alike and can't change while the engine runs. So this is a script.

pub const ALLOW: u8 = 0;
/// Only without sound.
pub const QUIET: u8 = 1;
pub const NEVER: u8 = 2;

/// Starts the message with which a frame asks whether the user clicked in the page around it.
const ASK: &str = "ember-play ";

/// The script, to be run before a page's own scripts in every frame. None if everything may start.
///
/// To a page it looks like the usual refusal, which players answer with their play button. What the user once started
/// may go on and start again. What it can't reach: videos in a closed shadow tree that is written in the page's HTML,
/// and sound that a page computes itself (Web Audio).
pub fn script(rule: u8) -> Option<String> {
    (rule != ALLOW).then(|| JS.replace("RULE", if rule == QUIET { "true" } else { "false" }).replace("ASK", ASK))
}

/// The script that says yes to a frame, if its message is such a question. The name in it was made up for this one
/// answer, so a page that sees it can do nothing more with it.
pub fn answer(message: &str) -> Option<String> {
    let name = message.strip_prefix(ASK)?;
    (name.len() <= 60 && !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit() || b == b'_')).then(|| format!("dispatchEvent(new Event('{name}'))"))
}

const JS: &str = r#"(()=>{"use strict";try{
// Pages can replace anything built in later on, so all that is needed then is kept here.
const quiet=RULE,Media=self.HTMLMediaElement;if(!Media)return;
const {apply,construct,defineProperty:define,getOwnPropertyDescriptor:own}=Reflect,Later=Promise,Refusal=DOMException,random=crypto.getRandomValues.bind(crypto);
const get=(on,name)=>{const d=on&&own(on.prototype,name);return d&&(d.get||d.value)};
const kept=()=>{const s=new WeakSet;s.has=s.has;s.add=s.add;s.delete=s.delete;return s};
const start=get(Media,"play"),stop=get(Media,"pause"),paused=get(Media,"paused"),muted=get(Media,"muted"),auto=get(Media,"autoplay"),source=get(Media,"srcObject");
const target=get(Event,"target"),key=get(KeyboardEvent,"key"),tree=get(Element,"shadowRoot"),live=get(self.MediaStream,"active"),catches=get(Promise,"catch");
const find=get(Document,"querySelectorAll"),within=get(DocumentFragment,"querySelectorAll");
const listen=EventTarget.prototype.addEventListener,now=performance.now.bind(performance),wait=setTimeout.bind(self);
const web=self.chrome&&self.chrome.webview,post=top!==self&&web&&web.postMessage.bind(web);
const is=e=>{try{apply(paused,e,[]);return true}catch{return false}};
const put=(on,name,apply,kind="value")=>{const d=on&&own(on.prototype,name);if(d&&d[kind]){d[kind]=new Proxy(d[kind],{__proto__:null,apply});define(on.prototype,name,d)}};

// What the user started, what would have started by itself, and what can't any more.
const fine=kept(),held=kept(),calm=kept();let last=-1e9,ever=false;
// Other people in a call come and go long after the click that began it.
const call=e=>{try{const s=apply(source,e,[]);return!!s&&(apply(live,s,[]),true)}catch{return false}};
const may=e=>{if(fine.has(e))return true;if(now()-last<5000||ever&&call(e)){fine.add(e);return true}return quiet&&apply(muted,e,[])};
const go=e=>{held.delete(e);apply(catches,apply(start,e,[]),[()=>{}])};

// A click on a picture of a video often puts a frame with the real one in its place, or tells the one in a frame to play.
// The frame doesn't know of that click, but Drakonyx does.
let asking=null;
const ask=(yes,no)=>{if(!post)return no();if(asking){asking[asking.length]=[yes,no];return}
const all=asking=[[yes,no]],n=random(new Uint32Array(4)),name=`${n[0]}_${n[1]}_${n[2]}_${n[3]}`;
const end=how=>{if(asking!==all)return;asking=null;for(let i=0;i<all.length;i++)all[i][how]()};
apply(listen,self,[name,()=>end(0),{__proto__:null,once:true}]);wait(()=>end(1),500);post("ASK"+name)};

const look=ev=>{if(!ev.isTrusted)return;const e=apply(target,ev,[]);if(is(e))judge(e,ev.type)};
// The engine doesn't tell of clicks on its own controls. But what a script does comes by here first, so if something
// that can't start by itself any more plays, or gets its sound back, that was the user.
const judge=(e,kind)=>{const still=apply(paused,e,[]),sound=kind==="volumechange";if(kind==="loadstart")calm.delete(e);
if(!still&&(sound||kind==="play"&&calm.has(e))&&!may(e))fine.add(e);
if(may(e)){if(kind==="play")held.delete(e);else if(sound&&still&&held.has(e))go(e);return}
if(sound)return;
// Before it plays, this is what makes the engine forget that it should start by itself.
apply(stop,e,[]);if(still||kind==="play")calm.add(e);
if(apply(auto,e,[])){held.add(e);ask(()=>{fine.add(e);if(held.has(e))go(e)},()=>{})}};
const kinds=["loadstart","loadeddata","canplay","play","volumechange"],capture={__proto__:null,capture:true,passive:true};
const hear=on=>{for(let i=0;i<kinds.length;i++)apply(listen,on,[kinds[i],look,capture])};

const keys={__proto__:null," ":1,Enter:1,k:1,K:1,m:1,M:1,MediaPlayPause:1},signs=["pointerdown","pointerup","click","touchend","keydown"];
const touch=ev=>{if(!ev.isTrusted)return;const e=apply(target,ev,[]),kind=ev.type;
// Not typing, and not scrolling with a finger or the scroll bar.
if(kind==="keydown"&&(!keys[apply(key,ev,[])]||e.isContentEditable||e.localName==="input"||e.localName==="textarea")||kind[0]==="p"&&(ev.pointerType==="touch"||e===document.documentElement))return;
last=now();ever=true};
const arm=()=>{hear(self);for(let i=0;i<signs.length;i++)apply(listen,self,[signs[i],touch,capture])};
arm();

put(Media,"play",(f,e,a)=>{if(!is(e)||may(e))return apply(f,e,a);
return new Later((ok,fail)=>ask(()=>{fine.add(e);ok(apply(f,e,a))},()=>fail(new Refusal("play() failed because the user didn't interact with the document first.","NotAllowedError"))))});

put(Media,"muted",(f,e,a)=>{const v=apply(f,e,a);if(is(e)&&!apply(paused,e,[])&&!may(e)){apply(stop,e,[]);calm.add(e)}return v},"set");

// The window doesn't hear of what is not in the document, or in a tree of its own.
const made=(f,t,a)=>{const e=apply(f,t,a),name=a[a.length>1&&f===other?1:0];if(typeof name==="string"&&name.length===5&&is(e))hear(e);return e};
const other=get(Document,"createElementNS");put(Document,"createElement",made);put(Document,"createElementNS",made);
if(self.Audio)self.Audio=new Proxy(Audio,{__proto__:null,construct:(f,a,n)=>{const e=construct(f,a,n);hear(e);return e}});
put(Element,"attachShadow",(f,t,a)=>{const r=apply(f,t,a);hear(r);return r});
// Such trees can be in the page's own HTML too.
const seen=kept(),watch=new MutationObserver(all=>{for(let i=0;i<all.length;i++){const n=all[i].addedNodes;for(let j=0;j<n.length;j++)enter(n[j])}});
const enter=n=>{let r;try{r=apply(tree,n,[])}catch{return}if(!r||seen.has(r))return;seen.add(r);hear(r);watch.observe(r,{childList:true,subtree:true});inside(r)};
const inside=r=>{const all=apply(r===document?find:within,r,["*"]);for(let i=0;i<all.length;i++){enter(all[i]);if(r!==document&&is(all[i]))judge(all[i],"loadstart")}};
watch.observe(document,{childList:true,subtree:true});
apply(listen,self,["DOMContentLoaded",()=>{inside(document);wait(()=>watch.disconnect(),0)},{__proto__:null,once:true}]);
// Writing a new document into this one takes away everything that listens.
for(const name of ["open","write","writeln"])put(Document,name,(f,t,a)=>{const v=apply(f,t,a);if(t===document)arm();return v});
}catch{}})()"#;

#[cfg(test)]
mod tests {
    use super::*;

    // What it does in a page is tested in a browser.
    #[test]
    fn follows_the_rule() {
        assert_eq!(script(ALLOW), None);
        let (quiet, never) = (script(QUIET).unwrap(), script(NEVER).unwrap());
        assert!(quiet.contains("quiet=true,") && never.contains("quiet=false,") && never.contains("post(\"ember-play \"+name)"));
        assert_eq!(script(9), Some(never)); // set by hand in the file
    }

    #[test]
    fn answers_only_the_question() {
        assert_eq!(answer("ember-play 12_3_4_5").as_deref(), Some("dispatchEvent(new Event('12_3_4_5'))"));
        for m in ["", "ember-play ", "12_3_4_5", "ember-play 1');alert(1)//", "x ember-play 1", &format!("ember-play {}", "1".repeat(61))] {
            assert_eq!(answer(m), None, "{m}");
        }
    }
}
