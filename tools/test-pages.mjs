// Tries the scripts of src/tools.rs on made-up pages in a hidden Edge or Chrome. The Rust tests start it:
//   node test-pages.mjs <folder with reader.js and pop-out.js>
// Nothing appears on screen. If EMBER_PICTURE names a folder, pictures of the reading view go there.
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.argv[2], pictures = process.env.EMBER_PICTURE;
const exe = ['C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', 'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Google/Chrome/Application/chrome.exe'].find(existsSync);
if (!exe) { console.log('skipped: no Edge or Chrome'); process.exit(0); }
const reader = readFileSync(join(dir, 'reader.js'), 'utf8'), popOut = readFileSync(join(dir, 'pop-out.js'), 'utf8');

const svg = (a, b, w = 1200, h = 675) => `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop stop-color="${a}"/><stop offset="1" stop-color="${b}"/></linearGradient></defs><rect width="100%" height="100%" fill="url(#g)"/><circle cx="70%" cy="35%" r="70" fill="#fff" opacity=".35"/></svg>`;
const long = (n, s) => Array.from({ length: n }, (_, i) => `<p>${s} Paragraph ${i + 1} goes on for a while, with commas, clauses, and enough words that nobody would mistake it for a button.</p>`).join('');

const news = `<!doctype html><html lang="en" class="dark-theme"><head><title>The lighthouse that keeps its own time | The Daily Harbour</title>
<meta property="og:site_name" content="The Daily Harbour"><meta property="article:published_time" content="2026-03-04T09:00:00Z">
<style>html,body{overflow:hidden!important;height:100%!important}body{background:hotpink!important;color:lime;font:9px cursive}p,h1,h2,article *{color:lime!important;font-size:9px!important}body::before{content:'PAGE CSS'}</style></head>
<body class="has-sidebar"><header class="site-header"><a href="/">Daily Harbour</a><nav><ul><li><a href="/w">World</a><li><a href="/s">Sport</a><li><a href="/c">Culture</a></ul></nav></header>
<div class="layout with-sidebar"><main><article class="post comments-open tag-social" onclick="boom()"><header><h1>The lighthouse that keeps its own time</h1><div class="byline">By <a rel="author" href="/ada">Ada Marsh</a></div><time datetime="2026-03-04">4 March 2026</time></header>
<div class="share-tools"><a href="https://x.test/share">SHAREJUNK</a></div>
<figure><img src="/a.svg" alt="The lighthouse at dusk"><figcaption>The lighthouse at dusk, photographed from the harbour wall. Picture: made up</figcaption></figure>
<div class="article-body"><p>For a hundred and forty years the clock in the lamp room has run eleven minutes slow, and for most of that time nobody on the island has wanted it <em>corrected</em>. The boats leave by it, the bakery opens by it, and the school bell follows it <a href="/bell" onclick="steal()">without complaint</a>.</p>
<p>“It isn’t wrong,” says the keeper, winding it with a brass key the length of a hand. “It’s ours.” Visitors tend to laugh at this, and then, an hour or so later, find that they have quietly changed their own watches<sup><a href="#note1">1</a></sup>.</p>
<div class="ad-slot"><p>BUYJUNK the best mattress in the world today, at a price that you will simply never believe, until Sunday.</p></div><p>Advertisement</p>
<h2>How the minutes went missing</h2><p>The explanation is a <strong>dull and practical</strong> one. In 1886 the supply boat brought a new pendulum that was a little too long, and the keeper of the day had no way of sending it back before the winter.</p>
<blockquote><p>A clock is only a promise that several people have agreed to keep.</p></blockquote>
<h3>What a longer pendulum does</h3><ul><li>It swings more slowly, by a few seconds each hour.</li><li>It has to be set again after storms, which is work.<ul><li>In winter, that means weekly.</li></ul></li><li>It is quieter.</li></ul>
<pre><code class="js"><span class="comment">// The period of a pendulum, in seconds</span>
<span class="k">const</span> period = length =&gt; 2 * Math.PI * Math.sqrt(length / 9.81);
</code></pre><p>Run <code>period(1.0)</code> and you get almost exactly two seconds, one for each tick.</p>
<table><caption>Drift, by season</caption><tr><th>Season<th>Drift per day<th>Set again</tr><tr><td>Winter<td>38 seconds<td>Weekly</tr><tr><td>Summer<td>12 seconds<td>Monthly</tr></table>
<iframe src="https://www.youtube.com/embed/abcdefghijk" title="Winding the clock"></iframe>
<iframe src="https://ads.doubleclick.test/x"></iframe>
<p>Whether it lasts is another matter, since the trust that owns the tower would like a modern one. The islanders have been to three meetings about it, and were late, by their own clock, to none of them. <a href="javascript:alert(1)">Bad link</a></p>
<ol class="footnotes"><li id="note1">The writer included.</li></ol>
<h2>More like this</h2><ul class="cards"><li><a href="/1">RELATEDJUNK one long headline about boats</a><li><a href="/2">RELATEDJUNK another headline about bread</a><li><a href="/3">RELATEDJUNK a third about bells</a></ul></div></article></main>
<aside><p>SIDEJUNK ${'words that go on and on, '.repeat(20)}</p></aside></div>
<section id="comments">${long(8, 'COMMENTJUNK says somebody.')}</section><footer>FOOTJUNK</footer>
<video id="v" muted autoplay loop></video><script>const c=document.createElement('canvas');c.width=320;c.height=180;const x=c.getContext('2d');setInterval(()=>{x.fillStyle='#'+(Math.random()*4096|0).toString(16).padStart(3,0);x.fillRect(0,0,320,180)},40);v.srcObject=c.captureStream();v.play();window.boom=()=>window.boomed=1</script></body></html>`;

const pages = {
  '/news': news,
  '/strict': `<!doctype html><title>Strict</title><h1>A page with strict rules</h1><div>${long(6, 'STRICT words, all of them allowed.')}<img src="/b.svg" width="1200" height="675"></div>`,
  '/shop': `<!doctype html><title>Shop</title><h1>Shop</h1>${Array.from({ length: 12 }, (_, i) => `<div class="item"><h3><a href="/i${i}">Item ${i}</a></h3><p>A very fine item, which you will want to own, and which costs next to nothing at all, today.</p></div>`).join('')}`,
  '/form': '<!doctype html><title>Sign in</title><form><input><button>Go</button></form><p>Forgot it?</p>',
  '/empty': '',
  '/lazy': `<!doctype html><title>Lazy – A Blog</title><form id="aspnet"><div class="post"><h2 class="title">Pictures that come late</h2>${long(3, 'First.')}
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" data-src="/lazy1.svg"><picture><source data-srcset="/small.svg 400w, /lazy2.svg 1600w, /huge.svg 4000w"><img src="/placeholder.png"></picture>
<img class="lazy" src="/blank.gif"><noscript><img src="/lazy3.svg?a=1&amp;b=2"></noscript><img src="/dot.svg" width="1" height="1">
<p>A little <img src="/icon.svg" width="20" height="20" alt="face"> in a line of text that is long enough to be counted, surely.</p>${long(3, 'Last.')}</div></form>`,
  '/old': `<!doctype html><title>An old page</title><table width="100%"><tr><td><a href="/a">Links</a><br><a href="/b">More</a></td><td><font face="Arial">OLDSTART ${'This page has no paragraphs, only line breaks, as was the custom at the time.<br><br>'.repeat(12)}</font></td></tr></table>`,
  '/shadow': `<!doctype html><title>Boxes</title><my-page></my-page><script>customElements.define('my-page',class extends HTMLElement{connectedCallback(){const r=this.attachShadow({mode:'open'});const d=document.createElement('div');for(let i=0;i<8;i++){const p=document.createElement('p');p.textContent='SHADOW words inside a closed-off part of the page, which many large sites are made of, number '+i;d.append(p)}r.append(d)}})</script>`,
  '/japanese': `<!doctype html><html lang="ja"><title>灯台</title><article><h1>灯台の時計</h1>${'<p>灯台の時計は百四十年のあいだ十一分遅れているが、島の人々はそれを直そうとは思わなかった。船も店も学校もその時計に従っている。</p>'.repeat(8)}</article>`,
  '/videos': `<!doctype html><title>Videos</title><video id="big" width="800" height="450" muted></video><video id="small" width="200" height="100" muted></video><iframe id="f" src="/inner" width="500" height="300"></iframe>`,
  '/inner': `<!doctype html><video id="inside" width="400" height="220" muted disablepictureinpicture></video>`,
};
const server = createServer((q, a) => {
  const path = q.url.split('?')[0];
  if (path.endsWith('.svg')) { a.writeHead(200, { 'content-type': 'image/svg+xml' }); return a.end(path === '/a.svg' ? svg('#27405e', '#e8895a') : svg('#3b6e5b', '#d9c58b')); }
  if (!(path in pages)) { a.writeHead(404); return a.end(); }
  const head = { 'content-type': 'text/html; charset=utf-8' };
  if (path === '/strict') head['content-security-policy'] = "default-src 'none'; img-src 'self'; script-src 'none'; style-src 'none'; require-trusted-types-for 'script'; trusted-types 'none'";
  a.writeHead(200, head); a.end(pages[path]);
}).listen(0, '127.0.0.1');
await new Promise(r => server.once('listening', r));
const base = `http://127.0.0.1:${server.address().port}`;

const browser = spawn(exe, ['--headless=new', `--user-data-dir=${join(dir, 'profile')}`, '--remote-debugging-port=0', '--no-first-run', '--no-default-browser-check',
  '--disable-extensions', '--disable-sync', '--disable-background-networking', '--disable-component-update', '--mute-audio', '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--window-size=1200,900', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true });
let failed = 0, socket;
const check = (what, ok, more = '') => { if (!ok) failed++; console.log(`${(performance.now()/1000).toFixed(1).padStart(5)} ${ok ? 'ok  ' : 'FAIL'} ${what}${ok ? '' : ' ' + JSON.stringify(more).slice(0, 1500)}`); };
const giveUp = setTimeout(() => { console.log('FAIL took too long'); stop(1); }, 90_000);
// Only what was started here is ended, with everything it started itself.
function stop(code) {
  clearTimeout(giveUp);
  spawnSync('taskkill', ['/pid', String(browser.pid), '/t', '/f'], { windowsHide: true });
  setTimeout(() => process.exit(code), 500);
}

try {
  const address = await new Promise((yes, no) => { let s = ''; browser.stderr.on('data', d => { s += d; const m = /ws:\/\/\S+/.exec(s); if (m) yes(m[0]); }); browser.on('exit', () => no(Error('browser ended: ' + s))); });
  socket = new WebSocket(address);
  await new Promise((yes, no) => { socket.onopen = yes; socket.onerror = no; });
  let n = 0; const waiting = new Map, events = [];
  socket.onmessage = m => { const v = JSON.parse(m.data); if (v.id) { waiting.get(v.id)(v); waiting.delete(v.id); } else for (const e of events) e(v); };
  const send = (method, params = {}, sessionId) => new Promise((yes, no) => { waiting.set(++n, v => v.error ? no(Error(method + ': ' + v.error.message)) : yes(v.result)); socket.send(JSON.stringify({ id: n, method, params, sessionId })); });
  const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  const tab = (m, p) => send(m, p, sessionId);
  await tab('Page.enable');
  const go = async path => { const loaded = new Promise(r => events.push(function f(e) { if (e.method === 'Page.loadEventFired') { events.splice(events.indexOf(f), 1); r(); } })); await tab('Page.navigate', { url: base + path }); await loaded; await new Promise(r => setTimeout(r, 250)); };
  const run = async (expression, more = {}) => { const r = await tab('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true, ...more }); if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails)); return r.result.value; };
  // The reading view is closed to the page, but not to the developer tools.
  const inside = async fn => { const { root } = await tab('DOM.getDocument', { depth: -1, pierce: true });
    const find = x => { if (x.shadowRoots?.[0]?.shadowRootType === 'closed') return x.shadowRoots[0]; for (const k of x.children || []) { const f = find(k); if (f) return f; } };
    const { object } = await tab('DOM.resolveNode', { nodeId: find(root).nodeId });
    return (await tab('Runtime.callFunctionOn', { objectId: object.objectId, functionDeclaration: `function(){return (${fn})(this)}`, returnByValue: true, awaitPromise: true })).result.value; };
  const read = dark => run(`${reader}(${dark})`);
  const shot = async (name, whole) => { if (!pictures) return; const p = { format: 'png' };
    if (whole) { const { cssContentSize: s } = await tab('Page.getLayoutMetrics'); Object.assign(p, { captureBeyondViewport: true, clip: { x: 0, y: 0, width: s.width, height: s.height, scale: 1 } }); }
    writeFileSync(join(pictures, name + '.png'), Buffer.from((await tab('Page.captureScreenshot', p)).data, 'base64')); };
  const words = () => inside('r=>r.textContent');

  await go('/news');
  await run('window.theVideo=document.querySelector("video");0');
  check('the video plays at first', await run('!theVideo.paused'));
  check('news is an article', await read(true));
  let t = await words();
  check('news has no junk', !/JUNK|Advertisement|More like this|PAGE CSS/.test(t), t.slice(-700));
  check('news keeps its parts', ['The Daily Harbour', 'By Ada Marsh', 'min read', 'How the minutes', 'only a promise', 'a longer pendulum', 'The period of', '38 seconds', 'Winding the clock', 'The writer included', 'Bad link', 'Picture: made up'].every(s => t.includes(s)), t);
  check('the title is there once', t.split('keeps its own time').length === 2, t);
  const dom = await inside(`r=>({bad:[...r.querySelectorAll('*')].some(e=>[...e.attributes].some(a=>/^on/i.test(a.name)||/javascript:/i.test(a.value))),cells:[...r.querySelectorAll('table tr')].map(x=>x.cells.length).join(),frames:r.querySelectorAll('iframe,script,form,style').length,
    video:r.querySelector('.player a').href,imgs:[...r.querySelectorAll('img')].map(i=>i.naturalWidth),font:getComputedStyle(r.querySelector('article p')).fontSize,ink:getComputedStyle(r.querySelector('article p')).color,
    lines:(()=>{const p=r.querySelector('article p'),g=document.createRange();let y=-1,n=0,out=[];for(const w of [...r.querySelectorAll('article>p')])for(const x of w.childNodes)if(x.nodeType===3)for(let i=0;i<x.length;i++){g.setStart(x,i);g.setEnd(x,i+1);const b=g.getBoundingClientRect();if(b.height&&Math.abs(b.top-y)>9){if(n>40)out.push(n);n=0;y=b.top}n++}return out.sort((a,b)=>a-b)[out.length>>1]})()})`);
  check('news is harmless', !dom.bad && !dom.frames, dom);
  check('tables stay tables', dom.cells === '3,3,3', dom);
  check('embedded videos become links', dom.video === 'https://www.youtube.com/watch?v=abcdefghijk', dom);
  check('news has its picture', dom.imgs.length === 1 && dom.imgs[0] === 1200, dom);
  check("the page's design is gone", dom.font === '19px' && dom.ink === 'rgb(220, 221, 225)' && await run('getComputedStyle(document.documentElement).overflow+getComputedStyle(document.documentElement).backgroundColor') === 'visiblergb(23, 24, 28)', dom);
  check('lines are about 68 characters', dom.lines > 58 && dom.lines < 78, dom);
  await run('theVideo.play().catch(()=>0);new Promise(r=>setTimeout(r,300))');
  check('the video stays stopped', await run('theVideo.paused'));
  await run(`document.body.append(Object.assign(document.createElement('div'),{id:'late',textContent:'LATE'}));document.head.append(Object.assign(document.createElement('style'),{textContent:'body{display:none!important}div{color:red!important;display:none!important}'}));0`);
  check('late additions stay out', await run(`getComputedStyle(late).display==='none'&&document.querySelector('[data-ember-reading]').getBoundingClientRect().height>900`));
  await inside(`r=>{r.querySelector('a[href*="#note1"]').click()}`);
  check('notes can be jumped to', await run('scrollY') > 300 && await run('!window.boomed'));
  await run('scrollTo(0,0)');
  await shot('dark'); await shot('dark-whole', true);
  check('asking again changes the colours', await read(false) && await run('getComputedStyle(document.documentElement).backgroundColor') === 'rgb(247, 241, 229)');
  await shot('light'); await shot('light-whole', true);
  await go('/news');
  check('reloading brings the page back', await run('!!document.querySelector("#comments")&&!document.querySelector("[data-ember-reading]")'));

  await go('/strict');
  check('strict pages can be read', await read(false));
  check('strict pages are styled', await inside(`r=>getComputedStyle(r.querySelector('article p')).fontSize==='19px'&&r.querySelector('h1').textContent==='A page with strict rules'&&r.querySelector('img').naturalWidth===1200`));
  for (const p of ['/shop', '/form', '/empty']) { await go(p); const was = await run('document.documentElement.outerHTML'); check(p + ' is no article and is left alone', await read(true) === false && was === await run('document.documentElement.outerHTML')); }

  await go('/lazy');
  check('late pictures: is an article', await read(true));
  t = await inside(`r=>({title:r.querySelector('h1').textContent,all:[...r.querySelectorAll('img')].map(i=>new URL(i.src).pathname+new URL(i.src).search+(i.className?' '+i.className:''))})`);
  check('late pictures are found', JSON.stringify(t.all) === JSON.stringify(['/lazy1.svg', '/lazy2.svg', '/lazy3.svg?a=1&b=2', '/icon.svg little']), t);
  await shot('lazy');
  await go('/old'); check('line-break pages can be read', await read(true)); t = await words(); check('line-break pages leave out the links', /OLDSTART/.test(t) && !/Links/.test(t), t); await shot('old');
  await go('/shadow'); check('component pages can be read', await read(true) && /SHADOW.*number 7/s.test(await words()));
  await go('/japanese'); check('Japanese can be read', await read(false) && /灯台の時計.*[1-3] min read/s.test(await words()));  await shot('japanese');

  await go('/shop');
  const light = async () => { const { data } = await tab('Page.captureScreenshot', { format: 'png' });
    return run(`(async()=>{const i=new Image;i.src='data:image/png;base64,${data}';await i.decode();const c=document.createElement('canvas').getContext('2d');c.drawImage(i,0,0);return c.getImageData(3,3,1,1).data[0]})()`); };
  const was = await light(); await tab('Emulation.setAutoDarkModeOverride', { enabled: true }); const dimmed = await light(); await tab('Emulation.setAutoDarkModeOverride', {});
  check('pages can be darkened and put back', was === 255 && dimmed < 60 && await light() === 255, { was, dimmed });

  // Popping out for real would open a window, so the engine's part is played by a stand-in.
  const setup = play => `(async()=>{const f=document.querySelector('iframe'),d=f.contentDocument;window.log=[];
    for(const w of[window,f.contentWindow]){w.HTMLVideoElement.prototype.requestPictureInPicture=async function(){if(!w.navigator.userActivation.isActive||this.disablePictureInPicture)throw 1;log.push(this.id);
      Object.defineProperty(w.document,'pictureInPictureElement',{value:this,configurable:true})};
      w.document.exitPictureInPicture=async()=>{log.push('left');Object.defineProperty(w.document,'pictureInPictureElement',{value:null,configurable:true})}}
    for(const v of[big,small,d.getElementById('inside')]){const c=document.createElement('canvas');c.width=64;c.height=36;const x=c.getContext('2d');setInterval(()=>{x.fillRect(0,0,64,36)},30);v.srcObject=c.captureStream();await v.play()}
    for(const v of[big,small,d.getElementById('inside')])if(!${JSON.stringify(play)}.includes(v.id))v.pause()})()`;
  const pop = () => run(popOut, { userGesture: true });
  for (const [play, want] of [[['small'], 'small'], [['small', 'inside'], 'inside'], [[], 'big'], [['big', 'small', 'inside'], 'big']]) {
    await go('/videos'); await run(setup(play));
    const first = await pop(), second = await pop(), log = await run('log.join()');
    check(`pops out ${want} and puts it back`, first === true && second === 'back' && log === want + ',left', { first, second, log });
  }
  await go('/form'); check('nothing to pop out', await pop() === false);
} catch (e) { check('ran to the end', false, String(e.stack || e)); }
stop(failed ? 1 : 0);
