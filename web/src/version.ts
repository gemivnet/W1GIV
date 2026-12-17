// The page's own version, baked in by web/build.mjs from package.json (the release's version in a released image).
declare const __W1GIV_CLIENT_VERSION__: string | undefined;
export const CLIENT_VERSION: string = typeof __W1GIV_CLIENT_VERSION__ === 'string' ? __W1GIV_CLIENT_VERSION__ : 'dev';
