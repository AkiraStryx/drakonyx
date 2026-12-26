// Converts uBlock Origin's scriptlets and stand-in files into the format the adblock engine reads.
//   node tools/update-scriptlets.mjs <path to a uBlock checkout>
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const root = path.resolve(process.argv[2]);
const load = f => import(pathToFileURL(path.join(root, f)));
const b64 = d => Buffer.from(d).toString('base64');
const { builtinScriptlets } = await load('src/js/resources/scriptlets.js');
const { default: redirects } = await load('src/js/redirect-resources.js');

const out = builtinScriptlets.map(s => ({
    name: s.name,
    aliases: s.aliases ?? [],
    kind: { mime: s.name.endsWith('.fn') ? 'fn/javascript' : 'application/javascript' },
    content: b64(s.fn.toString()),
    dependencies: s.dependencies ?? [],
    permission: s.requiresTrust ? 1 : 0,
}));
const types = { '.js': 'application/javascript', '.gif': 'image/gif', '.png': 'image/png', '.html': 'text/html',
    '.css': 'text/css', '.json': 'application/json', '.mp3': 'audio/mp3', '.mp4': 'video/mp4', '.txt': 'text/plain', '.xml': 'text/xml', '': 'text/plain' };
for (const [name, d] of redirects) {
    const mime = types[path.extname(name)];
    if (d.params || !mime) continue; // needs uBlock's own pages
    out.push({ name, aliases: [d.alias ?? []].flat(), kind: { mime }, content: b64(fs.readFileSync(path.join(root, 'src/web_accessible_resources', name))) });
}
fs.writeFileSync(new URL('../assets/scriptlets.json', import.meta.url), JSON.stringify(out));
console.log(`${out.length} resources`);
