// Which W1GIV this is: the version from package.json (a release bumps it before the image is built) and, in a released
// image, the commit it was built from (W1GIV_COMMIT, a build argument). Served at /api/version and shown in the sidebar.
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

function packageVersion(): string {
  // dist/version.js and src/version.ts both sit one level under the folder that holds package.json
  try { return (JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'package.json'), 'utf8')) as { version: string }).version; } catch { return '0.0.0'; }
}

export const VERSION: string = process.env.W1GIV_VERSION_OVERRIDE || packageVersion();
export const COMMIT: string | null = process.env.W1GIV_COMMIT || null;

/** The repository root of this build: the image's /app, or the source tree. */
export const APP_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
export const NOTICES_FILE = join(APP_ROOT, 'THIRD_PARTY_NOTICES.txt');
export const LICENSE_FILE = join(APP_ROOT, 'LICENSE');
/** Where this version's source is (AGPL section 13): the release tag, or W1GIV_SOURCE_URL for a fork. */
export const SOURCE_URL = process.env.W1GIV_SOURCE_URL
  || (/^\d+\.\d+\.\d+$/.test(VERSION) ? `https://github.com/gemivnet/W1GIV/tree/v${VERSION}` : 'https://github.com/gemivnet/W1GIV');
