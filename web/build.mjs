// Bundles the web app into web/dist (served by `w1giv serve` at /). `--watch` rebuilds on change.
import { build, context } from 'esbuild';
import { copyFileSync, cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';

const watch = process.argv.includes('--watch');
const options = {
  entryPoints: ['web/src/main.tsx'],
  bundle: true,
  outfile: 'web/dist/app.js',
  format: 'esm',
  target: 'es2022',
  jsx: 'automatic',
  minify: !watch,
  sourcemap: watch,
  logLevel: 'warning',
  metafile: true,
  // the page's own version, so the sidebar can say when the browser holds an older page than the server runs
  define: { __W1GIV_CLIENT_VERSION__: JSON.stringify(process.env.W1GIV_VERSION_OVERRIDE || JSON.parse(readFileSync('package.json', 'utf8')).version) },
};
mkdirSync('web/dist', { recursive: true });
cpSync('web/public', 'web/dist', { recursive: true });
cpSync('web/src/styles.css', 'web/dist/styles.css');

// Fonts served from this server (no request to Google Fonts): Fontsource's CSS for each weight, its url()s pointed at
// fonts/, every file it names copied, and the SIL Open Font License of each family beside them.
const FONTS = { inter: [400, 500, 600, 700], 'jetbrains-mono': [400, 500, 600] };
mkdirSync('web/dist/fonts', { recursive: true });
let css = '/* Inter and JetBrains Mono, SIL Open Font License 1.1: fonts/LICENSE-*.txt */\n';
for (const [family, weights] of Object.entries(FONTS)) {
  const dir = `node_modules/@fontsource/${family}`;
  for (const w of weights) {
    const text = readFileSync(`${dir}/${w}.css`, 'utf8');
    for (const [, file] of text.matchAll(/url\(\.\/files\/([\w.-]+\.woff2)\)/g)) copyFileSync(`${dir}/files/${file}`, `web/dist/fonts/${file}`);
    css += text.replace(/url\(\.\/files\/([\w.-]+\.woff2)\) format\('woff2'\),\s*url\(\.\/files\/[\w.-]+\.woff\) format\('woff'\)/g, "url(fonts/$1) format('woff2')").replace(/url\(\.\/files\//g, 'url(fonts/');
  }
  copyFileSync(`${dir}/LICENSE`, `web/dist/fonts/LICENSE-${family}.txt`);
}
writeFileSync('web/dist/fonts.css', css);
if (watch) {
  await (await context(options)).watch();
  console.log('[web] watching');
} else {
  const r = await build(options);
  writeFileSync('web/dist/meta.json', JSON.stringify(r.metafile));
  console.log('[web] built web/dist');
}
