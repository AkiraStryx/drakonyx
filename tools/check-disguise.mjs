// Runs the script of src/disguise.rs in a headless Edge and checks what pages get to see.
// node tools/check-disguise.mjs
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, existsSync } from "node:fs";
import { createServer } from "node:http";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const js = readFileSync(join(root, "src/disguise.rs"), "utf8").match(/r#"([^]*?)"#;/)[1];
const script = n => js.replace("SEED", n.toString(16).padStart(16, "0"));
const edge = ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "C:/Program Files/Microsoft/Edge/Application/msedge.exe"].find(existsSync);
const profile = mkdtempSync(join(root, "edge-profile-"));

// What a fingerprinting page does, and more. Without the script this gives the real values.
const probe = async () => {
  const out = {}, W = 240, H = 60;
  const paint = g => { g.textBaseline = "top"; g.font = "16px Arial"; g.fillStyle = "#f60"; g.fillRect(100, 1, 62, 20);
    g.fillStyle = "#069"; g.fillText("Cwm fjordbank \u{1F603} glyphs", 2, 15); g.fillStyle = "rgba(102,204,0,.7)"; g.fillText("Cwm fjordbank glyphs", 4, 30); };
  const make = (w = W, h = H) => Object.assign(document.createElement("canvas"), { width: w, height: h });
  const c = make(), g = c.getContext("2d"); paint(g); document.body.append(c);
  const hash = d => { let h = 0; for (const v of d) h = Math.imul(h ^ v, 16777619) + 1; return h; };
  const data = g.getImageData(0, 0, W, H).data;
  out.data = hash(data); out.pixels = Array.from(data); out.url = c.toDataURL(); out.again = c.toDataURL() === out.url && hash(g.getImageData(0, 0, W, H).data) === out.data;
  const blob = await new Promise(r => c.toBlob(r)); const url = await new Promise(r => { const f = new FileReader; f.onload = () => r(f.result); f.readAsDataURL(blob); });
  out.blobSame = url === out.url;
  const back = async u => { const i = new Image; i.src = u; await i.decode(); const k = make(), q = k.getContext("2d"); q.drawImage(i, 0, 0); return q; };
  // Any way of cutting it up gives the same pixels.
  let parts = true;
  for (const [x, y, w, h] of [[-5, -3, 80, 40], [31, 7, 1, 50], [100, 5, 2, 2], [200, 30, 60, 60], [60, 50, -50, -45], [7, 20, 200, 1]]) {
    const p = g.getImageData(x, y, w, h), x0 = Math.min(x, x + w), y0 = Math.min(y, y + h);
    for (let j = 0; j < p.height; j++) for (let i = 0; i < p.width; i++) { const X = x0 + i, Y = y0 + j; if (X < 0 || Y < 0 || X >= W || Y >= H) continue;
      for (let n = 0; n < 4; n++) parts &&= p.data[(j * p.width + i) * 4 + n] === data[(Y * W + X) * 4 + n]; } }
  for (let X = 0; X < W; X++) for (let Y = 10; Y < 40; Y += 3) { const p = g.getImageData(X, Y, 1, 1).data; for (let n = 0; n < 4; n++) parts &&= p[n] === data[(Y * W + X) * 4 + n]; }
  out.parts = parts;
  const off = new OffscreenCanvas(W, H), o = off.getContext("2d"); paint(o); out.off = hash(o.getImageData(0, 0, W, H).data);
  out.offBlob = (await off.convertToBlob()).size > 100;
  out.offExport = hash(new Uint8Array(await (await off.convertToBlob()).arrayBuffer()));
  // Exact where it has to be.
  const flat = make(), f = flat.getContext("2d"); out.blankUrl = flat.toDataURL(); f.fillStyle = "#123456"; f.fillRect(0, 0, W, 30); f.fillStyle = "#abcdef"; f.fillRect(50, 10, 60, 40);
  out.flat = hash(f.getImageData(0, 0, W, H).data); out.flatUrl = flat.toDataURL();
  const tiny = make(8, 8), t = tiny.getContext("2d"); t.fillText("x", 1, 7); out.tiny = tiny.toDataURL();
  const bare = make(); bare.toDataURL(); out.stillFree = !!(bare.getContext("webgl") || !make().getContext("webgl"));
  const p3 = make(), w3 = p3.getContext("2d", { colorSpace: "display-p3" }); paint(w3); w3.fillStyle = "color(display-p3 0 1 0)"; w3.fillRect(0, 40, 50, 20);
  out.p3 = atob(p3.toDataURL().split(",")[1]).length; out.p3Has = [...w3.getImageData(5, 50, 1, 1).data].join();
  try { const h = g.getImageData(0, 0, W, H, { pixelFormat: "rgba-float16" }); out.float = hash(Array.from(h.data, v => v * 1e5)); } catch { out.float = "none"; }
  { const k = make(), q = k.getContext("2d"); q.font = "15px Arial"; q.fillText("Only text, on nothing at all: Cwm fjord", 2, 20); out.text = Array.from(q.getImageData(0, 0, W, H).data); }
  // Saving and loading a picture over and over must not wear it down.
  const e = make(), q = e.getContext("2d"); paint(q); for (let i = 0; i < 50; i++) q.putImageData(q.getImageData(0, 0, W, H), 0, 0);
  out.worn = Array.from(q.getImageData(0, 0, W, H).data);

  for (const kind of ["webgl", "webgl2"]) {
    const k = make(256, 128), gl = k.getContext(kind, { preserveDrawingBuffer: true }); if (!gl) { out[kind] = null; continue; }
    const s = (type, text) => { const s = gl.createShader(type); gl.shaderSource(s, text); gl.compileShader(s); return s; }, p = gl.createProgram();
    gl.attachShader(p, s(gl.VERTEX_SHADER, "attribute vec2 a;varying vec2 v;void main(){v=a;gl_Position=vec4(a,0,1);}"));
    gl.attachShader(p, s(gl.FRAGMENT_SHADER, "precision mediump float;varying vec2 v;void main(){gl_FragColor=vec4(v*.5+.5,.3+.2*sin(v.x*40.),1);}"));
    gl.linkProgram(p); gl.useProgram(p); gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-.9, -.8, .9, -.7, .1, .9]), gl.STATIC_DRAW); gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    const read = () => { const d = new Uint8Array(256 * 128 * 4); gl.readPixels(0, 0, 256, 128, gl.RGBA, gl.UNSIGNED_BYTE, d); return d; };
    gl.drawArrays(gl.TRIANGLES, 0, 3); const one = read(), url = k.toDataURL();
    const fb = gl.createFramebuffer(), tx = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tx); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 128, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, fb); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tx, 0); gl.drawArrays(gl.TRIANGLES, 0, 3); const own = hash(read()); gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    let rows = null;
    if (kind === "webgl2") { const d = new Uint8Array(260 * 130 * 4 + 40); gl.pixelStorei(gl.PACK_ROW_LENGTH, 260); gl.pixelStorei(gl.PACK_SKIP_ROWS, 1); gl.pixelStorei(gl.PACK_SKIP_PIXELS, 2);
      gl.readPixels(0, 0, 256, 128, gl.RGBA, gl.UNSIGNED_BYTE, d, 16); rows = true; let clean = true;
      for (let y = 0; y < 128; y++) for (let x = 0; x < 1024; x++) rows &&= d[16 + (y + 1) * 1040 + 8 + x] === one[y * 1024 + x];
      for (let i = 0; i < 1040; i++) clean &&= d[i] === 0; rows &&= clean; for (const n of [gl.PACK_ROW_LENGTH, gl.PACK_SKIP_ROWS, gl.PACK_SKIP_PIXELS]) gl.pixelStorei(n, 0); }
    const x = gl.getExtension("WEBGL_debug_renderer_info");
    out[kind] = { read: hash(one), pixels: Array.from(one), same: hash(read()) === hash(one), url, own, rows, vendor: x && gl.getParameter(x.UNMASKED_VENDOR_WEBGL), renderer: x && gl.getParameter(x.UNMASKED_RENDERER_WEBGL), plain: gl.getParameter(gl.RENDERER), max: gl.getParameter(gl.MAX_TEXTURE_SIZE), error: gl.getError() };
  }

  const sound = async () => { const a = new OfflineAudioContext(1, 5000, 44100), s = a.createOscillator(), k = a.createDynamicsCompressor(); s.type = "triangle"; s.frequency.value = 1e4; s.connect(k); k.connect(a.destination); s.start(0); return a.startRendering(); };
  const b = await sound(), copied = new Float32Array(5000); b.copyFromChannel(copied, 0); const d = b.getChannelData(0);
  out.sound = d.slice(4500).reduce((n, v) => n + Math.abs(v), 0); out.samples = Array.from(d); out.copied = copied.every((v, i) => v === d[i]); out.live = b.getChannelData(0) === d;
  out.soundAgain = (await sound()).getChannelData(0).slice(4500).reduce((n, v) => n + Math.abs(v), 0) === out.sound;
  const mine = new AudioBuffer({ length: 500, sampleRate: 44100 }); mine.getChannelData(0).fill(.123); out.mine = mine.getChannelData(0).every(v => v === Math.fround(.123));
  { const a = new OfflineAudioContext(1, 4096, 44100), s = a.createOscillator(), n = a.createAnalyser(); s.connect(n); n.connect(a.destination); s.start(0); await a.startRendering();
    const f = new Float32Array(n.frequencyBinCount), u = new Uint8Array(n.frequencyBinCount); n.getFloatFrequencyData(f); n.getByteFrequencyData(u); out.analyser = [hash(Array.from(f, v => v * 1e4)), hash(u)]; out.spectrum = Array.from(f); }

  const N = Navigator.prototype, S = Screen.prototype, getter = (o, n) => Object.getOwnPropertyDescriptor(o, n)?.get;
  out.hardware = [navigator.hardwareConcurrency, navigator.deviceMemory]; out.screen = [screen.availWidth === screen.width, screen.availHeight === screen.height, screen.availLeft, screen.availTop];
  out.battery = "getBattery" in navigator || "BatteryManager" in window; out.agent = navigator.userAgent; out.plugins = navigator.plugins.length;
  const fails = f => { try { f(); return "no error"; } catch (e) { return `${e.name}: ${e.message}`; } };
  const all = [HTMLCanvasElement.prototype.toDataURL, HTMLCanvasElement.prototype.toBlob, CanvasRenderingContext2D.prototype.getImageData, OffscreenCanvas.prototype.convertToBlob, OffscreenCanvasRenderingContext2D.prototype.getImageData,
    WebGLRenderingContext.prototype.getParameter, WebGL2RenderingContext.prototype.readPixels, AudioBuffer.prototype.getChannelData, AudioBuffer.prototype.copyFromChannel, AnalyserNode.prototype.getByteFrequencyData,
    getter(N, "hardwareConcurrency"), getter(N, "deviceMemory"), getter(S, "availWidth"), getter(S, "availTop"), Function.prototype.toString];
  out.looks = all.map(f => [f.name, f.length, String(f), f + "", Function.prototype.toString.call(f), "prototype" in f, Object.getOwnPropertyNames(f).join(), fails(() => new f), fails(() => f.call({})), fails(() => f())].join("|"));
  out.shape = [[HTMLCanvasElement, "toDataURL"], [N.constructor, "hardwareConcurrency"], [Function, "toString"]].map(([o, n]) => { const { enumerable, configurable, writable } = Object.getOwnPropertyDescriptor(o.prototype, n); return [enumerable, configurable, writable].join(); });
  out.errors = [fails(() => g.getImageData(0, 0, 0, 0)), fails(() => g.getImageData()), fails(() => c.toBlob()), fails(() => HTMLCanvasElement.prototype.toDataURL.call(new Image)), fails(() => N.hardwareConcurrency), fails(() => mine.getChannelData(7)), fails(() => mine.getChannelData()), fails(() => Function.prototype.toString.call(5))];
  out.ownCode = String(probeName) + Function.prototype.toString.call(class Q { }); function probeName() { return 1; }
  out.instance = c instanceof HTMLCanvasElement && g instanceof CanvasRenderingContext2D && HTMLCanvasElement.prototype.toDataURL instanceof Function;
  // A tainted canvas must stay closed.
  const tainted = make(), i = new Image; i.src = location.port ? `http://pictures.localhost:${location.port}/dot.svg` : ""; await i.decode().catch(() => { }); tainted.getContext("2d").drawImage(i, 0, 0, W, H); out.tainted = [fails(() => tainted.toDataURL()), fails(() => tainted.getContext("2d").getImageData(0, 0, W, H))];

  // Through a new frame, at once and after it has loaded.
  const inFrame = w => { const c = w.document.createElement("canvas"); c.width = W; c.height = H; const g = c.getContext("2d"); paint(g); return [hash(g.getImageData(0, 0, W, H).data), c.toDataURL() === out.url, w.navigator.hardwareConcurrency]; };
  const fr = document.createElement("iframe"); document.body.append(fr); out.frameNow = inFrame(fr.contentWindow);
  const fr2 = document.createElement("iframe"); fr2.src = "/frame"; document.body.append(fr2); out.frameFirst = inFrame(fr2.contentWindow); await new Promise(r => fr2.onload = r); out.frameLoaded = inFrame(fr2.contentWindow);
  const fr3 = document.createElement("iframe"); fr3.srcdoc = "<p>x"; const l3 = new Promise(r => fr3.onload = r); document.body.append(fr3); await l3; out.frameSrcdoc = inFrame(fr3.contentWindow);
  out.crossRealm = fr.contentWindow.Function.prototype.toString.call(c.toDataURL);
  const far = document.createElement("iframe"); far.src = `http://other.localhost:${location.port}/frame?ask`; document.body.append(far); out.frameFar = await new Promise(r => addEventListener("message", e => r(e.data), { once: true }));
  out.globals = Object.getOwnPropertyNames(window).sort().join();

  const big = make(1920, 1080), G = big.getContext("2d", { willReadFrequently: true }), noise = G.createImageData(1920, 1080); for (let n = 0; n < noise.data.length; n++) noise.data[n] = n % 4 === 3 ? 255 : Math.random() * 256; G.putImageData(noise, 0, 0);
  const t0 = performance.now(); for (let n = 0; n < 10; n++) G.getImageData(0, 0, 1920, 1080); out.ms = (performance.now() - t0) / 10;
  const t1 = performance.now(); big.toDataURL("image/jpeg"); out.exportMs = performance.now() - t1;
  return out;
};

const page = `<!doctype html><meta charset=utf-8><title>t</title><body>`;
const ask = `<script>if(location.search==="?ask"){const c=document.createElement("canvas");c.width=240;c.height=60;const g=c.getContext("2d");g.textBaseline="top";g.font="16px Arial";g.fillStyle="#f60";g.fillRect(100,1,62,20);g.fillStyle="#069";g.fillText("Cwm fjordbank \\u{1F603} glyphs",2,15);g.fillStyle="rgba(102,204,0,.7)";g.fillText("Cwm fjordbank glyphs",4,30);let h=0;for(const v of g.getImageData(0,0,240,60).data)h=Math.imul(h^v,16777619)+1;parent.postMessage(h,"*")}</script>`;
const server = createServer((q, r) => { const svg = q.url === "/dot.svg"; r.setHeader("content-type", svg ? "image/svg+xml" : "text/html"); r.end(svg ? `<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><rect width="5" height="5"/></svg>` : page + ask); });
await new Promise(r => server.listen(0, "127.0.0.1", r)); const port = server.address().port;

const browser = spawn(edge, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--disable-gpu", "--enable-unsafe-swiftshader", "about:blank"], { stdio: ["ignore", "ignore", "pipe"], windowsHide: true });
let failed = 0; const ok = (what, yes, more = "") => { if (!yes) failed++; console.log(yes ? "ok  " : "FAIL", what, yes ? "" : more); };
try {
  const address = await new Promise((r, no) => { let t = ""; browser.stderr.on("data", d => { t += d; const m = t.match(/ws:\S+/); if (m) r(m[0]); }); browser.on("exit", () => no(Error(t))); setTimeout(() => no(Error("no browser " + t)), 20000); });
  const ws = new WebSocket(address); await new Promise(r => ws.onopen = r); let id = 0; const wait = new Map, said = [];
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id) { const [y, n] = wait.get(m.id); m.error ? n(Error(JSON.stringify(m.error))) : y(m.result); } else if (m.method === "Runtime.exceptionThrown" || m.method === "Runtime.consoleAPICalled" || m.method === "Log.entryAdded") said.push(m.params.entry?.text ?? m.params.exceptionDetails?.exception?.description?.split("\n")[0] ?? JSON.stringify(m.params));
    else if (m.method === "Target.attachedToTarget" && current) { const s = m.params.sessionId; for (const [k, v] of [["Page.enable"], ...(current.js ? [["Page.addScriptToEvaluateOnNewDocument", { source: current.js }]] : []), ["Runtime.runIfWaitingForDebugger"]]) send(k, v, s).catch(() => { }); } };
  let current = null; const send = (method, params = {}, sessionId) => new Promise((y, n) => { wait.set(++id, [y, n]); ws.send(JSON.stringify({ id, method, params, sessionId })); });
  const visit = async (host, source, reload) => {
    current = null; // or this new tab would get the last one's script too
    const { browserContextId } = await send("Target.createBrowserContext"), { targetId } = await send("Target.createTarget", { url: "about:blank", browserContextId }), { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
    current = { js: source }; const at = (m, p) => send(m, p, sessionId); await at("Page.enable"); await at("Runtime.enable"); await at("Log.enable");
    // Frames of other sites run in a process of their own, which needs the script too, as WebView2 does.
    await at("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
    if (source) await at("Page.addScriptToEvaluateOnNewDocument", { source });
    for (let n = 0; n < (reload ? 2 : 1); n++) { await at("Page.navigate", { url: `http://${host}:${port}/?${n}` }); await new Promise(r => setTimeout(r, 700)); }
    const r = await at("Runtime.evaluate", { expression: `(${probe})()`, awaitPromise: true, returnByValue: true, userGesture: true }); if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
    const shot = (await at("Page.captureScreenshot", { clip: { x: 0, y: 0, width: 260, height: 80, scale: 1 } })).data; await send("Target.disposeBrowserContext", { browserContextId }); return { ...r.result.value, shot };
  };
  const plain = await visit("a.localhost", ""); const plainSaid = said.splice(0);
  const one = await visit("a.localhost", script(1)), onceMore = await visit("sub.a.localhost", script(1), true), two = await visit("a.localhost", script(2)), other = await visit("b.localhost", script(1));
  // The rejected promises are from this test itself; the browser's hints about speed come and go.
  const known = new Set(plainSaid), fresh = said.filter(m => !known.has(m) && !/GPU stall|willReadFrequently/.test(m)); ok("nothing new in the console", !fresh.length, fresh.join("\n")); console.log("     also without it:", [...known].map(m => m.slice(0, 90)));
  const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b), diff = (a, b) => a.reduce((n, v, i) => n + (v !== b[i]), 0), most = (a, b) => a.reduce((n, v, i) => Math.max(n, Math.abs(v - b[i])), 0);
  console.log("pixels changed", diff(plain.pixels, one.pixels), "of", 240 * 60, "| text", diff(plain.text, one.text), "| webgl", plain.webgl && diff(plain.webgl.pixels, one.webgl.pixels), "| sound", plain.sound, one.sound, "| getImageData 1080p ms", plain.ms, one.ms, "| jpeg ms", plain.exportMs, one.exportMs);
  console.log("real", plain.hardware, plain.screen, plain.webgl?.vendor, plain.webgl?.renderer, "now", one.hardware, one.screen, one.webgl?.renderer);
  // Twice as much is the least possible for a half see-through pixel.
  const least = (a, b) => diff(a, b) > 1 && a.every((v, i) => Math.abs(v - b[i]) <= (i % 4 === 3 ? 0 : a[i | 3] === 255 ? 1 : 2));
  ok("canvas changes by the least possible", least(plain.pixels, one.pixels));
  for (const k of ["data", "url", "off", "offExport", "sound", "analyser", "float"]) { ok(k + " is stable across reloads and subdomains", eq(one[k], onceMore[k])); ok(k + " differs by seed, by site and from the real one", k === "float" && one.float === "none" || new Set([plain, one, two, other].map(r => JSON.stringify(r[k]))).size === 4, [plain, one, two, other].map(r => JSON.stringify(r[k]).slice(-60)).join(" ")); }
  for (const k of ["again", "blobSame", "parts", "offBlob", "stillFree", "copied", "live", "soundAgain", "mine", "instance"]) ok(k, one[k] && plain[k], `${plain[k]} ${one[k]}`);
  for (const k of ["blankUrl", "flat", "flatUrl", "tiny", "p3Has", "agent", "plugins", "ownCode", "errors", "shape", "looks", "tainted", "shot"]) ok(k + " as without the script", eq(plain[k], one[k]), k === "shot" ? "" : JSON.stringify([plain[k], one[k]], null, 1));
  ok("only BatteryManager is gone from the globals", eq(plain.globals.split(",").filter(n => n !== "BatteryManager"), one.globals.split(",")));
  ok("p3 keeps its colour profile", Math.abs(plain.p3 - one.p3) < 400, `${plain.p3} ${one.p3}`);
  ok("50 rounds of editing", least(plain.worn, one.worn), most(plain.worn, one.worn));
  ok("text alone", least(plain.text, one.text), diff(plain.text, one.text));
  ok("samples", most(plain.samples, one.samples) < 2e-6 && most(plain.spectrum, one.spectrum) < 1e-3, `${most(plain.samples, one.samples)} ${most(plain.spectrum, one.spectrum)}`);
  for (const k of ["webgl", "webgl2"]) { if (!plain[k]) { ok(k + " absent", !one[k]); console.log("     not available here"); continue; } const [p, o] = [plain[k], one[k]];
    ok(k + " picture", o.same && least(p.pixels, o.pixels) && p.url !== o.url && o.rows !== false && o.read !== two[k].read && o.read === onceMore[k].read, JSON.stringify([o.same, diff(p.pixels, o.pixels), o.rows]));
    ok(k + " calculations exact, no errors left", p.own === o.own && o.error === p.error && p.plain === o.plain && p.max === o.max); ok(k + " graphics card", /Intel/.test(o.vendor) && /UHD/.test(o.renderer)); }
  ok("hardware", one.hardware.every(n => n === 4 || n === 8)); ok("screen", eq(one.screen, [true, true, 0, 0])); ok("no battery", !one.battery);
  for (const k of ["frameNow", "frameFirst", "frameLoaded", "frameSrcdoc"]) ok(k + " like its page", eq(one[k], [one.data, true, one.hardware[0]]), JSON.stringify([one[k], one.data, plain.data]));
  ok("frame of another site has the page's grain", one.frameFar === one.data && plain.frameFar === plain.data, `${one.frameFar} ${one.data} ${plain.data}`);
  ok("looks native from another frame", /\[native code\]/.test(one.crossRealm), one.crossRealm);
  await send("Browser.close").catch(() => { });
} catch (e) { failed++; console.log("FAIL", e); } finally {
  if (browser.exitCode === null) await new Promise(r => { browser.on("exit", r); setTimeout(() => { browser.kill(); r(); }, 5000); });
  server.close(); server.closeAllConnections(); for (let n = 0; n < 20; n++) try { rmSync(profile, { recursive: true, force: true }); break; } catch { await new Promise(r => setTimeout(r, 300)); }
}
console.log(failed ? `${failed} failed` : "all fine"); process.exit(failed ? 1 : 0);
