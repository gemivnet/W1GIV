// Keeps web/src/sources.ts honest: what it says is mock or real must match what each screen file does.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { SOURCES, isMock } from '../web/src/sources.ts';

const dir = new URL('../web/src/screens/', import.meta.url);

test('every screen is in the sources registry', () => {
  const listed = new Set(Object.values(SOURCES).map((s) => s.file));
  for (const f of readdirSync(dir)) assert.ok(listed.has(f), `${f} is missing from web/src/sources.ts`);
});

for (const [key, s] of Object.entries(SOURCES)) {
  test(`${key}: mock and real match the code`, () => {
    const code = readFileSync(new URL(s.file, dir), 'utf8');
    const importsMock = /from '\.\.\/mock\//.test(code);
    const showsChip = /<Mock[\s/>]/.test(code);
    const listsMock = s.panels.some(isMock);
    if (listsMock) {
      assert.ok(showsChip, `${s.file} lists mock panels but never renders <Mock />`);
    } else {
      assert.ok(!importsMock, `${s.file} is listed as all real but imports from web/src/mock/`);
      assert.ok(!showsChip, `${s.file} is listed as all real but renders <Mock />`);
    }
    if (importsMock) assert.ok(listsMock, `${s.file} imports mock data but sources.ts lists no mock panel`);
  });
}

test('mock files carry the banner', () => {
  const mdir = new URL('../web/src/mock/', import.meta.url);
  // every mock has been replaced; if one comes back it must say so
  for (const f of existsSync(mdir) ? readdirSync(mdir) : []) assert.match(readFileSync(new URL(f, mdir), 'utf8'), /^\/\/ ═══ MOCK DATA ═══/, f);
});
