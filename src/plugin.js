// What extensions expect of a browser, in a web engine without tabs: every page is alone in a "window" of its own there.
// Runs before the extension's own code, in its service worker and in its pages. `ask` tells Ember what to do, `role` is
// "worker", "page" (in a tab) or "popup", `hint` the address of the tab in front when a pop-up opens.
// This text is in the extension's own reach. Ember only does for a message what any extension may ask for.
((ask, role, hint) => {
  'use strict';
  const C = globalThis.chrome, T = C?.tabs, W = C?.windows, A = C?.action ?? C?.browserAction ?? C?.pageAction, R = C?.runtime;
  if (!T || !W || !R?.id) return;
  // Version 2 of extensions has no promises.
  const old = R.getManifest().manifest_version < 3;
  const call = (o, n) => {
    const f = o[n].bind(o);
    return old ? (...x) => new Promise((r, no) => f(...x, v => R.lastError ? no(Error(R.lastError.message)) : r(v))) : f;
  };
  const own = o => Object.fromEntries(['query', 'get', 'update', 'getCurrent', 'captureVisibleTab', 'getAll', 'getPopup', 'getBadgeText', 'getBadgeBackgroundColor', 'getTitle', 'contains']
    .filter(n => typeof o?.[n] === 'function').map(n => [n, call(o, n)]));
  const t = own(T), w = own(W), a = own(A), may = own(C.permissions), sleep = ms => new Promise(r => setTimeout(r, ms));
  /** Callbacks find what went wrong where the engine puts it. */
  const failed = (e, done) => {
    let read = false;
    try { Object.defineProperty(R, 'lastError', { configurable: true, get: () => { read = true; return { message: e?.message ?? String(e) } } }) } catch {}
    try { done() } finally { delete R.lastError; if (!read) console.error(e) }
  };
  /** With a callback or a promise, whichever the extension uses. */
  const both = f => function (...x) {
    const done = typeof x.at(-1) === 'function' ? x.pop() : null, p = (async () => f(...x))();
    if (!done) return p;
    p.then(v => done(v), e => failed(e, done));
  };
  const put = (o, n, f) => { if (typeof o?.[n] === 'function') try { o[n] = both(f) } catch {} };

  // Ember gives nobody "privacy", but blockers don't even start without it. This looks the same and changes nothing.
  if (!C.privacy) {
    const event = { addListener() {}, removeListener() {}, hasListener: () => false };
    const setting = { get: both(() => ({ value: false, levelOfControl: 'not_controllable' })), set: both(() => {}), clear: both(() => {}), onChange: event };
    const any = new Proxy({}, { get: (_, n) => typeof n === 'string' && n !== 'then' ? setting : undefined });
    // Newer engines have the same things in a second object, "browser".
    for (const o of [C, globalThis.browser]) try { o.privacy ??= { network: any, services: any, websites: any, IPHandlingPolicy: {} } } catch {}
  }

  // The pop-up is a page like any other to the engine, but is never the tab that is meant.
  let popup = 0;
  const mine = role === 'popup' ? t.getCurrent().then(c => { popup = c?.id; return popup }).catch(() => 0) : null;
  const all = async (q = {}) => {
    await mine;
    const found = await t.query(q), page = role === 'worker' && A ? await a.getPopup({}).catch(() => '') : '';
    return found.filter(x => x.id !== popup && !(page && x.url === page));
  };
  /** The tab the user looks at. */
  const current = async (url = hint) => {
    const tabs = (await all()).sort((x, y) => y.lastAccessed - x.lastAccessed);
    if (url) return tabs.find(x => (x.url || x.pendingUrl) === url) ?? tabs[0];
    const last = (await t.query({ active: true, lastFocusedWindow: true }))[0];
    return tabs.find(x => x.id === last?.id) ?? tabs[0];
  };
  const mark = (x, now) => x && Object.assign(x, { active: x.id === now?.id, highlighted: x.id === now?.id, selected: x.id === now?.id });

  // All tabs are in one window, as the user sees it.
  const query = async (q = {}) => {
    const { active, highlighted, currentWindow, lastFocusedWindow, windowId, windowType, index, ...rest } = q;
    if (currentWindow === false || lastFocusedWindow === false || windowType && windowType !== 'normal') return [];
    const [list, now] = [await all(rest), await current()], on = active ?? highlighted;
    list.forEach((x, i) => { mark(x, now); x.index = i });
    if (windowId > 0 && !(await all()).some(x => x.windowId === windowId)) return [];
    return list.filter(x => (on === undefined || x.active === on) && (index === undefined || x.index === index));
  };
  put(T, 'query', query);
  put(T, 'get', async id => mark(await t.get(id), await current()));
  if (role === 'popup') put(T, 'getCurrent', async () => undefined);

  // The engine gives no tab back for one that it leaves to Ember.
  let line = Promise.resolve();
  const open = (url, back) => line = line.catch(() => {}).then(async () => {
    const before = new Set((await t.query({})).map(x => x.id));
    url = url ? new URL(url, R.getURL('/')).href : '';
    ask({ do: 'open', url, back: !!back });
    for (let n = 0; url && n < 60; n++) {
      await sleep(50);
      const made = (await t.query({})).find(x => !before.has(x.id));
      if (made) return Object.assign(made, { active: !back, highlighted: !back, selected: !back, pendingUrl: made.pendingUrl || url });
    }
    return { id: -1, index: 0, windowId: -1, active: !back, highlighted: !back, pinned: false, incognito: false, url: '', pendingUrl: url };
  });
  const show = async id => {
    // Ember doesn't know the engine's numbers, but they go up with every page.
    const list = (await t.query({})).sort((x, y) => x.id - y.id), at = list.findIndex(x => x.id === id);
    if (at < 0) throw Error(`No tab with id: ${id}.`);
    if (id === (await current())?.id) return;
    ask({ do: 'show', at, of: list.length, url: list[at].url || '' });
    for (let n = 0; n < 20 && (await current(''))?.id !== id; n++) await sleep(50);
  };
  put(T, 'create', async (o = {}) => open(o.url, (o.active ?? o.selected) === false));
  put(T, 'duplicate', async id => open((await t.get(id)).url));
  put(T, 'update', async (id, o) => {
    if (typeof id !== 'number') [id, o] = [(await current())?.id, o ?? id];
    const { active, selected, highlighted, ...rest } = o ?? {};
    if (active || selected || highlighted) await show(id);
    return mark(Object.keys(rest).length ? await t.update(id, rest) : await t.get(id), await current());
  });
  put(T, 'highlight', async o => {
    const x = (await query())[[o.tabs].flat()[0]];
    if (x) await show(x.id);
    return shape(x);
  });
  // Ember unloads tabs itself. The engine would put another page in the tab's place, which Ember has no hold on.
  put(T, 'discard', async id => typeof id === 'number' ? mark(await t.get(id), await current()) : undefined);
  // Without a tab these mean the one in front, not the pop-up.
  for (const n of ['reload', 'goBack', 'goForward', 'getZoom', 'getZoomSettings', 'detectLanguage', 'setZoom', 'setZoomSettings', 'executeScript', 'insertCSS', 'removeCSS']) {
    const f = typeof T[n] === 'function' && call(T, n);
    if (f) put(T, n, async (...x) => f(...(n.startsWith('set') ? x.length > 1 : typeof x[0] === 'number') ? x : [(await current())?.id, ...x.filter(v => v != null)]));
  }
  put(T, 'captureVisibleTab', async (id, o) => t.captureVisibleTab((await current())?.windowId, (typeof id === 'object' ? id : o) ?? {}));

  const shape = async (x, o) => x && Object.assign(await w.get(x.windowId), { type: 'normal', focused: true }, o?.populate ? { tabs: await query() } : {});
  const front = async o => o?.windowTypes && !o.windowTypes.includes('normal') ? undefined : shape(await current(), o);
  put(W, 'getCurrent', front);
  put(W, 'getLastFocused', front);
  put(W, 'getAll', async o => [await front(o)].filter(Boolean));
  put(W, 'get', async (id, o) => id > 0 ? shape({ windowId: id }, o) : front(o));
  put(W, 'create', async (o = {}) => {
    if (o.incognito) throw Error('Extensions do not work in private tabs.');
    let made = [];
    for (const u of [o.url ?? []].flat()) made.push(await open(u, o.focused === false));
    if (o.tabId) { await show(o.tabId); made = [await t.get(o.tabId)] }
    if (!made.length) made.push(await open());
    return { id: made[0].windowId, type: o.type ?? 'normal', state: 'normal', focused: o.focused !== false, incognito: false, alwaysOnTop: false, tabs: made };
  });
  // The engine would end altogether, with every tab. What is meant is the page that `create` opened.
  if (typeof W.remove === 'function') {
    const close = call(T, 'remove');
    put(W, 'remove', async id => {
      const its = (await t.query({})).filter(x => x.windowId === id);
      if (!its.length) throw Error(`No window with id: ${id}.`);
      await Promise.all(its.map(x => close(x.id)));
    });
  }
  // Its size and place are Ember's business.
  put(W, 'update', async (id, o) => {
    const x = id > 0 ? { windowId: id } : await current();
    const its = o?.focused && (await all({ windowId: x.windowId }))[0];
    if (its) await show(its.id);
    return shape(x);
  });
  // The engine only says that another "window" is in front.
  const on = T.onActivated, add = on?.addListener?.bind(on);
  let heard = false;
  if (add) on.addListener = f => {
    if (!heard) {
      heard = true;
      W.onFocusChanged.addListener(async id => {
        const x = id > 0 && (await all()).find(x => x.windowId === id);
        if (x) on.dispatch({ tabId: x.id, windowId: id });
      });
    }
    add(f);
  };

  // Would open a page when the extension is removed, in a window outside Ember.
  put(R, 'setUninstallURL', async () => undefined);
  put(R, 'openOptionsPage', async () => ask({ do: 'options' }));
  put(A, 'openPopup', async () => ask({ do: 'popup' }));
  put(C.search, 'query', async o => ask({ do: 'search', text: String(o?.text ?? ''), here: !o?.disposition || o.disposition === 'CURRENT_TAB' }));
  // The engine would ask in a window of its own. "<all_urls>" would include the files of this PC, so nobody has that here.
  const sites = p => p?.origins?.includes('<all_urls>') ? { ...p, origins: p.origins.map(o => o === '<all_urls>' ? '*://*/*' : o) } : p;
  put(C.permissions, 'contains', async p => may.contains(sites(p)));
  put(C.permissions, 'request', async p => {
    p = sites(p);
    if (await may.contains(p)) return true;
    ask({ do: 'permit', permissions: p?.permissions ?? [], origins: p?.origins ?? [] });
    return false;
  });

  // Signing in at a website: in a tab of Ember's, where the user sees which one it is. The answer comes to the worker, which
  // hands it on to a page that asked. If nothing is to be shown, the engine tries on its own, and it only knows this extension's address.
  const I = C.identity, signing = new Map();
  if (typeof I?.launchWebAuthFlow === 'function') {
    const quietly = call(I, 'launchWebAuthFlow');
    put(I, 'launchWebAuthFlow', async o => {
      let url = '';
      try { url = new URL(o.url).href } catch {}
      if (!o?.interactive || !/^https?:/.test(url)) return quietly({ ...o, interactive: false });
      // Without anything to do for half a minute, the engine would end the worker while the user types.
      const n = crypto.randomUUID(), awake = role === 'worker' && setInterval(() => R.getPlatformInfo(() => {}), 20000);
      const heard = awake ? null : new BroadcastChannel('ember-' + n);
      try {
        return await new Promise((yes, no) => {
          const f = (to, error) => error ? no(Error(error)) : yes(to);
          if (heard) heard.onmessage = e => f(...e.data); else signing.set(n, f);
          ask({ do: 'signin', n, url });
        });
      } finally { clearInterval(awake); heard?.close(); signing.delete(n) }
    });
    // Ember has no Google account, and so nothing of one to forget.
    put(I, 'getAuthToken', async () => { throw Error('This API is not supported: the browser has no Google account. Use launchWebAuthFlow instead.') });
    put(I, 'removeCachedAuthToken', async () => undefined);
    put(I, 'clearAllCachedAuthTokens', async () => undefined);
  }

  // What the button shows, a moment later and only if it is something new.
  if (A) {
    let soon = 0, told = '', path = null;
    const tell = async () => {
      soon = 0;
      const tabId = (await current())?.id, of = tabId > 0 ? { tabId } : {};
      const [text, color, title, popup] = await Promise.all([a.getBadgeText(of), a.getBadgeBackgroundColor(of), a.getTitle(of), a.getPopup(of)]);
      const m = { do: 'button', text: text.startsWith('<<') ? '' : text, color, title, popup, icon: path }, s = JSON.stringify(m);
      if (s !== told) { told = s; ask(m) }
    };
    let each = false;
    const later = () => { soon ||= setTimeout(() => tell().catch(() => {}), 250) };
    for (const n of ['setBadgeText', 'setBadgeBackgroundColor', 'setTitle', 'setPopup', 'setIcon']) {
      const f = A[n]?.bind(A);
      if (!f) continue;
      A[n] = (o, ...x) => {
        const p = o?.path;
        if (o?.popup === null) o = { ...o, popup: '' };
        if (n === 'setIcon' && p) {
          const best = typeof p === 'string' ? p : p[Object.keys(p).sort((x, y) => y - x)[0]];
          try { path = new URL(best, role === 'worker' ? R.getURL('/') : location.href).href } catch {}
        }
        // Something else for every tab: look again when another one is in front.
        if (o?.tabId && !each && role === 'worker') { each = true; W.onFocusChanged.addListener(() => later()) }
        later();
        return f(o, ...x);
      };
    }
  }

  if (role === 'worker') {
    // An item in the menu of a page is the engine's only way to give an extension that page (`activeTab`). Ember picks it itself.
    const M = C.contextMenus, clicked = M?.onClicked, ITEM = 'ember-this-page';
    let given = null;
    if (clicked) {
      const add = clicked.addListener.bind(clicked), gone = clicked.removeListener.bind(clicked), wraps = new Map();
      add(i => { if (i.menuItemId === ITEM) given?.() });
      clicked.addListener = f => { const g = (i, x) => { if (i.menuItemId !== ITEM) f(i, x) }; wraps.set(f, g); add(g) };
      clicked.removeListener = f => { gone(wraps.get(f) ?? f); wraps.delete(f) };
      clicked.hasListener = f => wraps.has(f);
    }
    let waiting = null;
    const press = {
      /** What this worker has to say since the last time. */
      said: () => JSON.stringify(ask.q.splice(0).filter(x => Date.now() - x[0] < 5000).map(x => x[1])),
      /** Puts the item there under this name. */
      async offer(title) {
        if (!M) return false;
        waiting = Promise.race([new Promise(r => { given = r }), sleep(400)]);
        await new Promise(r => M.create({ id: ITEM, title, contexts: ['all'] }, () => { void R.lastError; r() }));
        return true;
      },
      async taken() { await waiting; waiting = given = null; await new Promise(r => M.remove(ITEM, () => { void R.lastError; r() })) },
      /** The button was clicked: gives the pop-up to open, or tells the extension. */
      async click(url) {
        const x = await current(url), p = await a.getPopup?.(x ? { tabId: x.id } : {});
        if (!p) A?.onClicked.dispatch(mark(x, x));
        return p ?? '';
      },
      async key(name, url) {
        const x = await current(url);
        C.commands?.onCommand.dispatch(name, mark(x, x));
      },
      /** How signing in ended, for whoever asked. */
      signed(n, url, error) {
        const f = signing.get(n);
        if (f) return f(url, error);
        const to = new BroadcastChannel('ember-' + n);
        to.postMessage([url, error]);
        to.close();
      },
    };
    Object.defineProperty(globalThis, 'ember', { value: press });
    return;
  }

  // Text that isn't saved yet must not be lost when Ember frees memory.
  if (role === 'page') return addEventListener('input', () => ask({ do: 'typed' }), { capture: true, once: true, passive: true });

  // A pop-up is as large as what is in it, within limits. Measured as the engine does in a browser: as narrow as it can be, then as high as it is.
  if (top !== self) return;
  addEventListener('keydown', e => { if (e.isTrusted && e.key === 'Escape' && !e.defaultPrevented) ask({ do: 'close' }) });
  const sheet = new CSSStyleSheet();
  let last = '', due = 0;
  const measure = () => {
    due = 0;
    const h = document.documentElement, b = document.body;
    if (!h || !b) return;
    const before = [...document.adoptedStyleSheets];
    sheet.replaceSync('html{width:min-content!important;min-height:0!important;height:auto!important}');
    document.adoptedStyleSheets = [...before, sheet];
    const width = Math.min(800, Math.max(25, Math.ceil(h.getBoundingClientRect().width)));
    sheet.replaceSync(`html{width:${width}px!important;min-height:0!important;height:auto!important}`);
    const style = getComputedStyle(b), high = Math.max(h.getBoundingClientRect().height, b.getBoundingClientRect().height + parseFloat(style.marginTop) + parseFloat(style.marginBottom));
    document.adoptedStyleSheets = before;
    const height = Math.min(600, Math.max(25, Math.ceil(high))), wide = high > 600 ? Math.min(800, width + 17) : width, s = wide + ' ' + height;
    if (s !== last) { last = s; ask({ do: 'size', width: wide, height }) }
  };
  const soon = () => { due ||= setTimeout(measure, 16) };
  addEventListener('DOMContentLoaded', () => {
    measure();
    const seen = new ResizeObserver(soon);
    seen.observe(document.documentElement);
    if (document.body) seen.observe(document.body);
    new MutationObserver(soon).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    setInterval(measure, 300);
  });
  addEventListener('load', soon);
})
