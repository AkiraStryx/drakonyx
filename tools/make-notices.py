"""Writes THIRD-PARTY.txt: the licences of the libraries built into Drakonyx. Run it after changing Cargo.lock:
    python tools/make-notices.py"""
import json, os, re, subprocess
root = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
run = lambda *a: subprocess.run(['cargo', *a], cwd=root, check=True, capture_output=True, encoding='utf8').stdout
shipped = {tuple(l.split()[:2]) for l in run('tree', '-e', 'normal', '--target', 'x86_64-pc-windows-msvc', '--prefix', 'none', '--no-dedupe', '--format', '{p}').splitlines() if l}
texts, plain = {}, []
for p in json.loads(run('metadata', '--format-version', '1'))['packages']:
    if (p['name'], 'v' + p['version']) not in shipped or p['name'] == 'drakonyx':
        continue
    folder = os.path.dirname(p['manifest_path'])
    files = sorted(f for f in os.listdir(folder) if re.match(r'(?i)(un)?licen[sc]e|copying|copyright|notice', f) and os.path.isfile(os.path.join(folder, f)))
    title = f"{p['name']} {p['version']} ({p['license'] or 'see below'})  {p['repository'] or ''}".strip()
    if not files:
        plain.append(f"{title}\n    By: {', '.join(re.sub(r' *<.*?>', '', a) for a in p['authors']) or 'its contributors'}")
    for f in files:
        texts.setdefault(open(os.path.join(folder, f), encoding='utf8', errors='replace').read().replace('\r\n', '\n').strip(), []).append(title)
out = ["Drakonyx contains the libraries below. Each is followed by its licence. Drakonyx itself is under the GNU GPL, version 3 (see LICENSE).",
       "assets/scriptlets.json is generated from uBlock Origin 1.78.2, Copyright (C) Raymond Hill and contributors, GPL-3.0: https://github.com/gorhill/uBlock",
       "The unchanged source of adblock (MPL-2.0) is at https://github.com/brave/adblock-rust and https://crates.io/crates/adblock",
       "Drakonyx downloads its block lists from their makers: EasyList, uBlock Origin and Brave (adblock-lists and adblock-resources, MPL-2.0)",
       "\nLibraries whose packages hold no licence file, with the licence they state:\n" + '\n'.join(sorted(plain)),
       open(os.path.join(root, 'tools', 'notices-extra.txt'), encoding='utf8').read().strip()]
for text, names in sorted(texts.items(), key=lambda t: sorted(t[1])[0].lower()):
    out.append('=' * 100 + '\n' + '\n'.join(sorted(set(names))) + '\n' + '-' * 100 + '\n' + text)
open(os.path.join(root, 'THIRD-PARTY.txt'), 'w', encoding='utf8', newline='\n').write('\n\n'.join(out) + '\n')
print(len(shipped) - 1, 'libraries,', len(plain), 'without a licence file')
