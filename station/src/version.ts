// The station app's version: put in by the build (esbuild --define), from package.json's version.
declare const __VERSION__: string | undefined;
export const VERSION = typeof __VERSION__ === 'string' ? __VERSION__ : (process.env.W1GIV_STATION_VERSION ?? '0.0.0-dev');
