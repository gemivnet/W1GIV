// Bundles the web app into web/dist (served by `w1giv serve` at /). `--watch` rebuilds on change.
import { build, context } from 'esbuild';
import { cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { checkEsbuild } from '../scripts/check-esbuild.mjs';

checkEsbuild();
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

// The design system (gemivnet/stylesheet): tokens and the ss- classes, served from this server.
cpSync('node_modules/stylesheet/dist/stylesheet.css', 'web/dist/stylesheet.css');
if (watch) {
  await (await context(options)).watch();
  console.log('[web] watching');
} else {
  const r = await build(options);
  writeFileSync('web/dist/meta.json', JSON.stringify(r.metafile));
  console.log('[web] built web/dist');
}
