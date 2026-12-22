// Keeps src/sources.rs honest, like test/sources.test.ts does for the React app: every Rust screen file is listed,
// and what it says is mock or real matches the code (a screen that renders <Mock must list a mock panel).
// Run: node rust/crates/web/tests/sources-check.mjs
import { readFileSync, readdirSync } from 'node:fs';
const here = new URL('../src/', import.meta.url);
const reg = readFileSync(new URL('sources.rs', here), 'utf8');
const screens = [...reg.matchAll(/Screen\s*\{\s*key:\s*"(\w+)",\s*file:\s*"([^"]+)",\s*route:\s*"([^"]+)",\s*panels:\s*&\[(.*?)\],?\s*\},/gs)].map((m) => ({ key: m[1], file: m[2], panels: m[4] }));
const rustName = (f) => f.replace(/\.tsx$/, '').replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase() + '.rs';
const have = readdirSync(new URL('screens/', here)).filter((f) => f !== 'mod.rs');
let bad = 0;
const fail = (m) => { console.log('FAIL', m); bad++; };
for (const f of have) if (!screens.some((s) => rustName(s.file) === f)) fail(`${f} is missing from sources.rs`);
for (const s of screens) {
  const rf = rustName(s.file);
  if (!have.includes(rf)) { console.log(`skip ${s.key}: ${rf} not ported yet`); continue; }
  const code = readFileSync(new URL(`screens/${rf}`, here), 'utf8');
  const showsChip = /<Mock[\s/>]/.test(code);
  const listsMock = /Source::Mock/.test(s.panels);
  if (listsMock && !showsChip) fail(`${rf} lists mock panels but never renders <Mock />`);
  if (!listsMock && showsChip) fail(`${rf} is listed as all real but renders <Mock />`);
  console.log('ok  ', s.key);
}
process.exit(bad ? 1 : 0);
