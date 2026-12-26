// Hides the ads of one document. Called with:
//   name     the hidden property that keeps this from starting twice, and takes later rules and blocked frames: window[name](rules, address)
//   css      the rules that hide, and the rules with a style of their own
//   generic  whether to report new classes and ids with `send`, for the rules that apply everywhere
//   special  [selector, action, argument] of the rules that CSS alone can't express
(name, css, generic, special, send) => {
  'use strict';
  if (window[name]) return;
  const D = document, now = () => performance.now();
  const sheet = new CSSStyleSheet;
  // Important rules in a layer win over the page's own important rules outside of one.
  sheet.replaceSync('@layer{[' + name + ']{display:none!important}' + css[0] + '}' + css[1]);
  const layer = sheet.cssRules[0];
  // The lists expect their rules to reach into shadow trees as well, so each gets the sheet. Pages may replace a
  // tree's list of sheets, and this one with it, so that adds it again.
  const watcher = new MutationObserver(changes => {
    for (const c of changes) for (const n of c.addedNodes) if (n.nodeType === 1) added.push(n);
    if (added.length > 2000) added = [...trees];
    soon();
  });
  const trees = new Set, watched = { childList: true, subtree: true };
  const keep = tree => { try { const a = tree.adoptedStyleSheets; if (!a.includes(sheet)) tree.adoptedStyleSheets = [...a, sheet]; } catch {} };
  const enter = tree => {
    keep(tree);
    if (trees.has(tree) || trees.size >= 3000) return;
    trees.add(tree);
    watcher.observe(tree, watched);
  };
  for (const type of [Document, ShadowRoot]) {
    const own = Object.getOwnPropertyDescriptor(type.prototype, 'adoptedStyleSheets');
    if (own?.set) Object.defineProperty(type.prototype, 'adoptedStyleSheets', { ...own, set: new Proxy(own.set, { apply(set, tree, [list]) {
      try { list = [...list]; Reflect.apply(set, tree, [list.includes(sheet) ? list : [...list, sheet]]); } catch { Reflect.apply(set, tree, [list]); }
    } }) });
  }
  Element.prototype.attachShadow = new Proxy(Element.prototype.attachShadow, { apply(attach, host, args) {
    const tree = Reflect.apply(attach, host, args);
    enter(tree);
    added.push(tree);
    soon();
    return tree;
  } });
  Object.defineProperty(window, name, { value: (rules, frame) => {
    for (const r of rules) try { layer.insertRule(r + '{display:none!important}', 0); } catch {}
    // A frame that was blocked would stay as an empty box.
    if (frame) for (const f of D.querySelectorAll('iframe,frame')) if (f.src === frame) f.setAttribute(name, '');
    keep(D);
  } });

  // --- Rules that need a script, in uBlock Origin's syntax: a selector is a chain of CSS and steps.
  const rules = [];
  if (special.length) { // <special>
    const STEP = /:(has-text|-abp-contains|contains|upward|nth-ancestor|xpath|matches-css-before|matches-css-after|matches-css|matches-attr|matches-prop|matches-path|matches-media|min-text-length|others|watch-attr|if-not|if|has|not|is|-abp-has)\(/y;
    const ONLY = /:(has-text|-abp-contains|contains|upward|nth-ancestor|xpath|matches-[a-z-]+|min-text-length|others|watch-attr)\(/;
    const NESTED = { has: 1, if: 1, '-abp-has': 1, not: 0, 'if-not': 0, is: 1 }, RELATIVE = { has: 1, if: 1, '-abp-has': 1, 'if-not': 1 };
    const WHOLE = /\s*(?:\/(?:\\.|\[(?:\\.|[^\]\\])*\]|[^\/\\[])+\/[a-z]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')\s*\)/y;
    const bare = s => { s = s.trim(); return s.length > 1 && /^(["']).*\1$/s.test(s) ? s.slice(1, -1) : s; };
    const matcher = (s, whole) => {
      s = bare(s);
      const m = /^\/(.+)\/([a-z]*)$/s.exec(s);
      if (m) { const r = new RegExp(m[1], m[2].replace(/[gy]/g, '')); return t => r.test(t); }
      return whole ? t => t === s : t => t.includes(s);
    };
    // Where the brackets end that open before i.
    const end = (s, i, text) => {
      if (text) { WHOLE.lastIndex = i; if (WHOLE.test(s)) return WHOLE.lastIndex - 1; }
      let depth = 1, quote = '';
      for (; i < s.length; i++) {
        const c = s[i];
        if (c === '\\') i++;
        else if (quote) { if (c === quote) quote = ''; }
        else if (!text && (c === '"' || c === "'")) quote = c;
        else if (c === '(') depth++;
        else if (c === ')' && !--depth) return i;
      }
      throw 0;
    };
    const pair = s => /^\s*("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\/(?:\\.|[^\/\\])+\/[a-z]*|[^=]+?)\s*(?:=(.*))?$/s.exec(s).slice(1);
    const filter = test => nodes => nodes.filter(test);
    const style = pseudo => arg => {
      const m = /^(?:\s*(before|after)\s*,)?\s*([a-z-]+)\s*:(.*)$/s.exec(arg), ok = matcher(m[3], true), part = m[1] ? '::' + m[1] : pseudo;
      return filter(n => { const v = getComputedStyle(n, part)[m[2]]; return v !== undefined && (ok(v) || ok(bare(v))); });
    };
    const steps = {
      'has-text': a => { const ok = matcher(a); return filter(n => ok(n.textContent)); },
      upward: a => nodes => nodes.map(n => {
        if (!+a) return n.parentElement?.closest(a);
        for (let i = +a; n && i--;) n = n.parentElement;
        return n;
      }).filter(Boolean),
      xpath: a => (nodes, top) => (top ? [D] : nodes).flatMap(n => {
        const r = D.evaluate(bare(a), n, null, 7, null), out = [];
        for (let i = 0; i < r.snapshotLength; i++) if (r.snapshotItem(i).nodeType === 1) out.push(r.snapshotItem(i));
        return out;
      }),
      'matches-css': style(null), 'matches-css-before': style('::before'), 'matches-css-after': style('::after'),
      'matches-attr': a => {
        const [k, v] = pair(a), name = matcher(k, true), ok = v === undefined ? () => true : matcher(v, true);
        return filter(n => n.getAttributeNames().some(x => name(x) && ok(n.getAttribute(x))));
      },
      'matches-prop': a => {
        const [k, v] = pair(a), path = bare(k).split('.'), ok = v === undefined ? () => true : matcher(v, true);
        return filter(n => { let x = n; for (const p of path) x = x?.[p]; return x !== undefined && ok(String(x)); });
      },
      'matches-path': a => {
        const no = a[0] === '~', ok = matcher((no ? a.slice(1) : a).replace(/[^\0-\x7f]/gu, encodeURIComponent));
        return nodes => ok(location.pathname + location.search) !== no ? nodes : [];
      },
      'matches-media': a => { const m = matchMedia(a); return nodes => m.matches ? nodes : []; },
      'min-text-length': a => filter(n => n.textContent.length >= +a),
      'watch-attr': () => nodes => nodes,
      // Everything but these, what is in them and what they are in.
      others: () => nodes => {
        const kept = new Set, out = new Set;
        for (let n of nodes) for (; n && n !== D.body && n !== D.head && n !== D.documentElement; n = n.parentElement) kept.add(n);
        for (const n of kept) for (const x of n.parentElement?.children ?? [])
          if (!kept.has(x) && !/^(script|style|link|meta|head|title|template)$/.test(x.localName) && !nodes.some(t => t.contains(x))) out.add(x);
        return [...out];
      },
    };
    steps['-abp-contains'] = steps.contains = steps['has-text'];
    steps['nth-ancestor'] = steps.upward;

    const near = (n, s) => {
      if (/^[\s>]/.test(s) && !/^\s*[+~]/.test(s)) return [...n.querySelectorAll(':scope ' + s)];
      const p = n.parentElement;
      return p ? [...p.querySelectorAll(`:scope>:nth-child(${1 + [...p.children].indexOf(n)})${s}`)] : [...D.querySelectorAll(':root' + s)];
    };
    // `how`: 0 for a whole rule, 1 within :has(), 2 within :not() and :is(), where the element itself has to match.
    const compile = (s, how) => {
      const list = [];
      let plain = '', quote = '', square = 0;
      const flush = () => {
        let part = plain;
        plain = '';
        if (!part.trim()) return;
        if (/[\s>+~]$/.test(part)) part += '*';
        if (how === 1 && !list.length && !/^\s*[>+~]/.test(part)) part = ' ' + part.trim();
        if (list.length || how === 1) list.push(nodes => nodes.flatMap(n => near(n, part)));
        else if (how === 2) list.push(filter(n => n.matches(part)));
        else list.push(() => [...D.querySelectorAll(part)]);
      };
      for (let i = 0; i < s.length;) {
        const c = s[i];
        if (c === '\\') { plain += c + (s[i + 1] ?? ''); i += 2; continue; }
        STEP.lastIndex = i;
        const m = !quote && !square && STEP.exec(s);
        if (m) {
          const op = m[1], from = STEP.lastIndex, to = end(s, from, !(op in NESTED) && op !== 'xpath' && op !== 'upward'), arg = s.slice(from, to);
          i = to + 1;
          if (op in NESTED && !ONLY.test(arg)) {
            plain += op === 'if-not' ? `:not(:has(${arg}))` : `:${RELATIVE[op] ? 'has' : op}(${arg})`;
            continue;
          }
          if (!plain.trim() && !list.length && how !== 2 && !/^(matches-path|matches-media|xpath)$/.test(op)) plain = '*';
          flush();
          if (op in NESTED) {
            const inner = compile(arg, RELATIVE[op] ? 1 : 2), want = !!NESTED[op];
            list.push(filter(n => inner([n]).length > 0 === want));
          } else list.push(steps[op](arg));
          continue;
        }
        if (quote) { if (c === quote) quote = ''; }
        else if (c === '"' || c === "'") quote = c;
        else if (c === '[') square++;
        else if (c === ']') square--;
        plain += c;
        i++;
      }
      flush();
      return nodes => {
        const top = !nodes;
        nodes ??= [D.documentElement];
        for (const [i, step] of list.entries()) {
          nodes = [...new Set(step(nodes, top && !i))];
          if (!nodes.length) break;
        }
        return nodes;
      };
    };

    special.forEach(([selector, action, arg], i) => {
      try {
        const find = compile(selector.trim(), 0), mark = name + i;
        let marked = new Set;
        if (action === 'style') sheet.insertRule(`[${mark}]{${arg}}`, 1);
        if (action === 'hide') layer.insertRule(`[${mark}]{display:none!important}`, 0);
        rules.push(() => {
          const found = find();
          if (action === 'remove') return found.forEach(n => n.remove());
          if (action === 'remove-attr') return found.forEach(n => n.removeAttribute(arg));
          if (action === 'remove-class') return found.forEach(n => n.classList.remove(arg));
          const next = new Set(found);
          for (const n of marked) if (!next.has(n)) n.removeAttribute(mark);
          for (const n of next) if (!n.hasAttribute(mark)) n.setAttribute(mark, '');
          marked = next;
        });
      } catch {}
    });
  }

  // </special>

  // --- What the page adds later.
  const seen = new Set;
  let added = [D], names = '', timer = 0, gap = 50;
  const note = (kind, n) => {
    const key = '.#'[kind] + n;
    if (n && n.length < 300 && seen.size < 30000 && !seen.has(key) && !/\s/.test(n)) { seen.add(key); names += key + '\n'; }
  };
  const look = e => {
    if (e.shadowRoot && !trees.has(e.shadowRoot)) { enter(e.shadowRoot); added.push(e.shadowRoot); }
    if (!generic) return;
    note(1, e.getAttribute('id'));
    for (const c of e.classList) note(0, c);
  };
  const work = () => {
    const start = now();
    timer = 0;
    keep(D);
    const early = [];
    // Grows while it runs, by the shadow trees that turn up.
    for (const n of added) {
      // A shadow tree is often made before its element is in the page.
      if (!n.isConnected) { if (n.nodeType === 11 && early.length < 1000) early.push(n); continue; }
      if (n.nodeType === 1) look(n);
      for (const e of n.querySelectorAll('*')) look(e);
    }
    added = early;
    if (names) send(names);
    names = '';
    for (const r of rules) try { r(); } catch {}
    if (trees.size > 300) for (const t of trees) if (!t.isConnected) trees.delete(t);
    // Never more than about a twentieth of the time.
    gap = Math.min(Math.max(50, (now() - start) * 20), 12000);
  };
  const soon = () => { timer ||= setTimeout(work, gap); };
  if (special.some(r => r[0].includes(':watch-attr('))) watched.attributes = true;
  if (rules.length) window.navigation?.addEventListener('navigatesuccess', soon);
  enter(D);
  work();
  addEventListener('DOMContentLoaded', work);
  addEventListener('load', soon);
}
