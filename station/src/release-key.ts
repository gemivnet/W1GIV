// The public half of the key that signs every release's SHA256SUMS (scripts/sign-sums.mjs; the private half is the
// RELEASE_SIGNING_KEY Actions secret). An update is installed only when SHA256SUMS.sig verifies against it, so a
// release file changed afterwards is refused. It is no guard against somebody who can merge to main: a merge is built
// and signed by release.yml like any other.
// Changing the key: ship a release with the new public key here, signed with the old key, before signing with the new.
import { createPublicKey, verify } from 'node:crypto';

export const RELEASE_PUBLIC_KEY = `-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAX0D1c6i98KBA4BaHXkT+t2XVK1b8tw5MdC1hAHPf+0M=
-----END PUBLIC KEY-----`;

/** True when sigBase64 is a valid signature of data by the release key (or by `key`, for tests). */
export function releaseSigned(data: Buffer | string, sigBase64: string, key = RELEASE_PUBLIC_KEY): boolean {
  try { return verify(null, Buffer.from(data), createPublicKey(key), Buffer.from(sigBase64.trim(), 'base64')); } catch { return false; }
}
