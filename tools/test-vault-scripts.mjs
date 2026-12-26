// Runs the scripts in src/vault.rs against a tiny made-up DOM: node tools/test-vault-scripts.mjs
import { readFileSync } from 'node:fs';
import { createContext, runInContext, Script } from 'node:vm';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const source = readFileSync(fileURLToPath(new URL('../src/vault.rs', import.meta.url)), 'utf8');
const part = name => source.match(new RegExp(`const ${name}: &str = r#"([\\s\\S]*?)"#;`))[1];
const [RULES, FILL, CAPTURE] = ['RULES', 'FILL', 'CAPTURE'].map(part);
const fill = (origin, user, pass) => `(${FILL})(${RULES},${[origin, user, pass].map(s => JSON.stringify(s)).join()})`;
// As in web.rs: a wrapper that isn't strict and holds the key.
const capture = `if(!window._x){const s=m=>{try{post('SECRET '+m)}catch{}};(s=>{0})(s);(${CAPTURE})(${RULES},s,"login ",1000);}`;
new Script(fill('a', 'b', 'c')); new Script(capture);

const DOM = `
class EventTarget{constructor(){this.on=[]}
 addEventListener(n,f,o){(this===undefined?globalThis:this).on?.push([n,f,!!(o&&o.capture||o===true)])??listeners.push([n,f])}
 dispatchEvent(e){return fire(this,e)}}
class Event{#p=[];constructor(t,o={}){this.type=t;this.composed=!!o.composed;Object.defineProperty(this,'isTrusted',{value:o===trust||!!o[trust]});this.k=o.key}
 composedPath(){return[...this.#p]} static path(e,p){e.#p=p}}
class KeyboardEvent extends Event{get key(){return this.k}}
class UserActivation{get hasBeenActive(){return active.been}}
class Node extends EventTarget{constructor(){super();this.kids=[];this.up=null}
 get nodeType(){return 1} get textContent(){return this.words||''}
 get isConnected(){let n=this;while(n.up||n.host)n=n.up||n.host;return n===document}
 getRootNode(){let n=this;while(n.up)n=n.up;return n}}
const under=(n,f,out=[])=>{for(const k of n.kids){if(f(k))out.push(k);under(k,f,out)}return out};
class NodeList{#n;constructor(a){this.#n=a.length;a.forEach((e,i)=>this[i]=e)}get length(){return this.#n}*[Symbol.iterator](){for(let i=0;i<this.#n;i++)yield this[i]}}
class HTMLCollection extends NodeList{get length(){return super.length}}
class DOMRectList{constructor(n){this.n=n}get length(){return this.n}}
const query=(n,s)=>new NodeList(under(n,k=>s==='*'||k.tagName===s.toUpperCase()));
class Document extends Node{get nodeType(){return 9}querySelectorAll(s){return query(this,s)}get activeElement(){return focused||null}}
class DocumentFragment extends Node{get nodeType(){return 11}querySelectorAll(s){return query(this,s)}}
class Element extends Node{constructor(t,a){super();this.t=t;this.a=a}
 get tagName(){return this.t.toUpperCase()}getAttribute(n){return this.a[n]??null}
 closest(s){let n=this;while(n&&n.t!==s)n=n.up;return n||null}
 getClientRects(){return new DOMRectList(this.a.hidden?0:1)}}
class HTMLFormElement extends Element{get elements(){return new HTMLCollection(under(this,k=>['input','button'].includes(k.t)))}}
class HTMLInputElement extends Element{constructor(t,a){super(t,a);this.v=a.value||''}
 get type(){return this.a.type||'text'}get value(){return this.v}set value(v){this.v=v;this.log=(this.log||0)+1}
 get form(){return this.closest('form')}get maxLength(){return this.a.maxlength??-1}get disabled(){return!!this.a.disabled}get readOnly(){return!!this.a.readonly}}
class HTMLButtonElement extends Element{get form(){return this.closest('form')}}
const trust=Symbol(),listeners=[],active={been:true};let focused=null;
const getComputedStyle=()=>({visibility:'visible'});
const navigator={userActivation:new UserActivation()},document=new Document();
function addEventListener(n,f){listeners.push([n,f])}
const fire=(t,e)=>{const p=[];let n=t;while(n){p.push(n);n=n.up||(e.composed!==false&&n.host)||null}
 const top=p[p.length-1]===document;if(top)p.push(window);Event.path(e,p);
 for(const x of p)for(const[k,f]of x.on||[])if(k===e.type)f(e);
 if(top)for(const[k,f]of listeners)if(k===e.type)f(e)};
const make=(t,a={},...kids)=>{const C={form:HTMLFormElement,input:HTMLInputElement,button:HTMLButtonElement}[t]||Element,e=new C(t,a);
 for(const k of kids)if(typeof k==='string')e.words=k;else{k.up=e;e.kids.push(k)}return e};
const shadow=(e,...kids)=>{const r=new DocumentFragment();r.host=e;for(const k of kids){k.up=r;r.kids.push(k)}e.shadowRoot=r;return e};
const show=(...kids)=>{for(const k of document.kids)k.up=null;document.kids=kids;for(const k of kids)k.up=document};
const type=(e,v)=>{e.v=v;fire(e,new Event('input',{[trust]:1,composed:true}))};
const click=(e,real=1)=>fire(e,new Event('click',{[trust]:real,composed:true}));
const enter=(e,real=1)=>fire(e,new KeyboardEvent('keydown',{[trust]:real,composed:true,key:'Enter'}));
const submit=(e,real=1)=>fire(e,new Event('submit',{[trust]:real,composed:false}));
`;
function page(origin = 'https://a.test', framed = false) {
  const notes = [], box = createContext({ post: m => notes.push(m), console });
  // Like in browsers, pages can't replace these.
  for (const [k, value] of [['location', Object.freeze({ origin })]]) runInContext('globalThis', box)[k] = value;
  runInContext(`var window=globalThis,top=${framed ? '{}' : 'globalThis'},origin=location.origin;${DOM}`, box);
  const run = js => runInContext(js, box);
  const sent = () => notes.splice(0).map(n => (assert(n.startsWith('SECRET login ')), JSON.parse(n.slice(13)))).map(({ u, p }) => `${u}|${p}`);
  return { run, sent, notes };
}
const tests = {
  'fills a normal form and never submits'() {
    const { run } = page();
    run(`var u=make('input',{name:'user'}),p=make('input',{type:'password'}),q=make('input',{type:'text',name:'q'});var seen=[];
      show(q,make('form',{},u,p,make('button',{},'Sign in')));for(const e of[u,p])for(const n of['input','change'])e.addEventListener(n,()=>seen.push(n));listeners.push(['submit',()=>seen.push('submit')])`);
    assert.equal(run(fill('https://a.test', 'me', 'pw"\u2028</script>')), 2);
    assert.deepEqual([...run(`[u.v,p.v,q.v,seen.join()]`)], ['me', 'pw"\u2028</script>', '', 'input,change,input,change']);
  },
  'fills nothing on another origin, in a frame or in a sandbox'() {
    for (const [o, framed, extra] of [['http://a.test', false, ''], ['https://a.test.evil.test', false, ''], ['https://a.test', true, ''], ['https://a.test', false, `window.origin='null'`]]) {
      const { run } = page(o, framed);
      run(`var hits=0,p=make('input',{type:'password'});show(p);${extra}`);
      run(`Object.defineProperty(Object.prototype,'origin2',{get(){hits++}});HTMLInputElement=Array.prototype.map=Document.prototype.querySelectorAll=()=>{hits++}`);
      assert.equal(run(fill('https://a.test', 'me', 'pw')), 0);
      assert.deepEqual([...run('[p.v,hits]')], ['', 0]);
    }
  },
  'fills the right one of several fields'() {
    const { run } = page();
    run(`var a=make('input',{type:'password',autocomplete:'new-password'}),b=make('input',{type:'password',autocomplete:'current-password'}),
      h=make('input',{type:'password',hidden:1}),o=make('input',{type:'password',name:'otp'}),mail=make('input',{type:'email'}),nick=make('input',{name:'nickname'});
      show(h,make('form',{},o),make('form',{},a),make('form',{},mail,nick,b))`);
    run(fill('https://a.test', 'me', 'pw'));
    assert.equal(run('[h.v,o.v,a.v,mail.v,nick.v,b.v].join()'), ',,,me,,pw');
    run(`b.v='';focused=a`); run(fill('https://a.test', 'me', 'pw'));
    assert.equal(run('a.v+b.v'), 'pw');
  },
  'fills only the name in the first step, and reaches shadow roots'() {
    const { run } = page();
    run(`var c=make('input',{name:'comment'}),m=make('input',{type:'email'});show(c,m)`);
    assert.equal(run(fill('https://a.test', 'me', 'pw')), 1);
    assert.equal(run('c.v+m.v'), 'me');
    run(`var u=make('input',{name:'login'}),p=make('input',{type:'password'});show(shadow(make('x-a'),shadow(make('x-b'),u),shadow(make('x-c'),p)))`);
    assert.equal(run(fill('https://a.test', 'me', 'pw')), 2);
    assert.equal(run('u.v+p.v'), 'mepw');
    run('show()'); assert.equal(run(fill('https://a.test', 'me', 'pw')), 0);
  },
  'reports a sign-in once'() {
    const { run, sent } = page(); run(capture);
    run(`var u=make('input',{name:'user'}),p=make('input',{type:'password'}),b=make('button',{},'Sign in'),f=make('form',{},u,p,b);show(f);type(u,'me')`);
    run('click(b);submit(f)'); assert.deepEqual(sent(), []);
    run(`type(p,'pw');enter(p);click(b);submit(f)`); assert.deepEqual(sent(), ['me|pw']);
    run(`type(p,'pw2');submit(f)`); assert.deepEqual(sent(), ['me|pw2']);
  },
  'ignores events the page makes up'() {
    const { run, sent } = page(); run(capture);
    run(`var p=make('input',{type:'password'}),b=make('button'),f=make('form',{},p,b);show(f);type(p,'pw');click(b,0);enter(p,0);submit(f,0);active.been=false;submit(f)`);
    assert.deepEqual(sent(), []);
  },
  'ignores frames, cards and codes'() {
    const framed = page('https://a.test', true); framed.run(capture); assert.equal(framed.run('listeners.length'), 0);
    const { run, sent } = page(); run(capture);
    for (const a of [`name:'cvc'`, `name:'cardSecurityCode'`, `autocomplete:'one-time-code'`, `autocomplete:'cc-csc'`, `maxlength:4`, `id:'otp'`])
      run(`var p=make('input',{type:'password',${a}}),f=make('form',{},p);show(f);type(p,'123');enter(p);submit(f)`);
    assert.deepEqual(sent(), []);
  },
  'takes the new password'() {
    const { run, sent } = page(); run(capture);
    run(`var f=make('form',{},...['old','new','new'].map(value=>make('input',{type:'password',value})));show(f);submit(f)`);
    assert.deepEqual(sent(), ['|new']);
    run(`f=make('form',{},make('input',{type:'email',value:'m@a.test'}),...['one','two'].map((value,i)=>make('input',{type:'password',value,autocomplete:i?'':'new-password'})));show(f);submit(f)`);
    assert.deepEqual(sent(), ['m@a.test|one']);
  },
  'works without forms, in two steps, in shadow roots, and while the password is shown'() {
    const { run, sent } = page(); run(capture);
    run(`var u=make('input',{type:'email'}),n=make('button',{},'Next'),c=make('input',{name:'comment'});show(c,u,n);type(u,'me@a.test');type(c,'hi');click(n)`);
    assert.deepEqual(sent(), []);
    run(`var p=make('input',{type:'password'}),eye=make('button',{'aria-label':'Show password'}),icon=make('i'),b=make('div',{role:'button'},icon);show(shadow(make('x-a'),p),eye,b);type(p,'pw');click(eye)`);
    assert.deepEqual(sent(), []);
    run(`p.a.type='text';click(icon)`);
    assert.deepEqual(sent(), ['me@a.test|pw']);
    run(`show(b);click(b)`); assert.deepEqual(sent(), []);
  },
  'hostile pages neither see the key nor stop it'() {
    const { run, sent } = page(); run(capture);
    run(`var got=[];const spy=function(...a){try{got.push(String(spy.caller))}catch{}try{const o=Error.prepareStackTrace;Error.prepareStackTrace=(e,s)=>s.map(c=>String(c.getFunction()));got.push(...new Error().stack);Error.prepareStackTrace=o}catch{}got.push(...a.map(String))};
      var u=make('input',{name:'user'}),p=make('input',{type:'password'}),b=make('button'),f=make('form',{},u,p,b);show(f);u.v='me';
      JSON.stringify=Reflect.apply=RegExp.prototype.exec=RegExp.prototype.test=Function.prototype.call=Function.prototype.apply=Function.prototype.bind=Object.create=spy;
      Object.defineProperty(Object.prototype,'toJSON',{configurable:true,get:spy});
      for(const k of['value','type','form'])Object.defineProperty(HTMLInputElement.prototype,k,{get:spy,set:spy});
      Element.prototype.getAttribute=Node.prototype.getRootNode=Event.prototype.composedPath=addEventListener=spy;
      String.prototype.toString=String.prototype.valueOf=spy;`);
    run(`p.v='pw';submit(f)`);
    run(`delete Object.prototype.toJSON`);
    assert(!run('got').some(s => s.includes('SECRET')));
    assert.deepEqual(sent(), ['me|pw']);
  },
};
let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try { test(); console.log('ok   ' + name); } catch (e) { failed++; console.log('FAIL ' + name + '\n' + e.stack); }
}
process.exit(failed ? 1 : 0);
