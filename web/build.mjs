// Bundles the web app into web/dist (served by `w1giv serve` at /). `--watch` rebuilds on change.
import { build, context } from 'esbuild';
import { cpSync, mkdirSync } from 'node:fs';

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
};
mkdirSync('web/dist', { recursive: true });
cpSync('web/public', 'web/dist', { recursive: true });
cpSync('web/src/styles.css', 'web/dist/styles.css');
if (watch) {
  await (await context(options)).watch();
  console.log('[web] watching');
} else {
  await build(options);
  console.log('[web] built web/dist');
}
