// Signs SHA256SUMS of a release with the project's Ed25519 key (RELEASE_SIGNING_KEY, a PEM, from the environment):
// writes SHA256SUMS.sig, the raw signature in base64. The station app checks it with the public key in
// station/src/release-key.ts before it trusts any checksum in the file.
//
//   RELEASE_SIGNING_KEY=... node scripts/sign-sums.mjs dist/release/SHA256SUMS
import { createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const file = process.argv[2];
const pem = process.env.RELEASE_SIGNING_KEY;
if (!file || !pem) { console.error('usage: RELEASE_SIGNING_KEY=<pem> node scripts/sign-sums.mjs <SHA256SUMS>'); process.exit(2); }
const key = createPrivateKey(pem);
const data = readFileSync(file);
const sig = sign(null, data, key);
// refuse to publish a signature the station app would reject: the key must be the one it pins
const pinned = /-----BEGIN PUBLIC KEY-----[\s\S]+?-----END PUBLIC KEY-----/.exec(readFileSync('station/src/release-key.ts', 'utf8'))[0];
if (!verify(null, data, createPublicKey(pinned), sig)) { console.error('RELEASE_SIGNING_KEY is not the key station/src/release-key.ts pins'); process.exit(1); }
writeFileSync(`${file}.sig`, `${sig.toString('base64')}\n`);
console.log(`[sign] ${file}.sig`);
