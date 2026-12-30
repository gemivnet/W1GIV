// What wsjtx.ts, boost.ts and rxwidth.ts import that reaches the log, the radio or a service, for tests/wsjtx_fuzz.rs
// and tests/wsjtx_sim.rs: every answer comes from globalThis.F, so both sides are told the same. The tables here are
// the same as in support/wsjtx_world.rs.
declare global { var F: any }
const bare = (x: string) => x.replace(/[<>]/g, '').toUpperCase();
/** FNV-1a, so "worked" and "needed" are the same on both sides. */
export const hash = (s: string) => { let h = 2166136261; for (const c of Buffer.from(s, 'utf8')) h = Math.imul(h ^ c, 16777619) >>> 0; return h; };

// rigs/index
export const DATA_HZ = 3000;
export const DIAL_JOBS = new Set(['the scanner', 'the noise scan', 'the Doppler tracker', 'a memory write', 'a memory read']);
export const activeRigId = () => F.rig ?? undefined;
export const rigHolder = () => F.holder ?? undefined;
export const rigHolders = () => (F.holder ? [F.holder] : []);
export const KEYING_JOBS = new Set(['the SSTV sender', 'the tune carrier', 'the tuner', 'switching a tune carrier off']);
export const rigFreedAt = () => F.freed ?? -Infinity;
export const watcher = () => ({ get state() { return F.reading; }, touch: async () => F.reading, link: async () => ({}) });
export const getRig = () => null;
export const jobLink = () => ({ link: async () => ({}), close: () => {} });
export const readPtt = async () => '0';
export const readShift = async () => null;
export const setRig = async (_l: unknown, rid: number, o: unknown) => { F.out.push(`setRig ${rid} ${JSON.stringify(o)}`); };
export const setSimplex = async () => {};
export const target = () => null;
export const rigHooks: any = {};
export class RigBusy extends Error {}
// perf, pskupload, messages, noiseaudio, profiles
export const recordTx = (_l: unknown, row: unknown) => { F.out.push(`tx ${JSON.stringify(row)}`); };
export const recordRx = () => {};
export const reportDecode = () => {};
export const setReceiverSource = () => {};
export const recordMessage = () => {};
export const recentGrid = (_l: unknown, call: string) => (hash(`g${call}`) % 5 === 0 ? 'EM48' : null);
export const gridSent = (_l: unknown, call: string, band: string, at: number) => { F.asked = [call, band, at]; return F.gridSent ?? null; };
export const audioStoppedS = () => null;
export const positionOf = () => F.here;
// spots, dxcc
export const entityOf = (call: string) => ({ dxcc: [0, 291, 291, 1, 230, 6][hash(`e${bare(call)}`) % 6]! });
export const neededFor = (_l: unknown, call: string) => [null, null, 'mode', 'band', 'entity'][hash(`n${bare(call)}`) % 5]!;
export const potaActive = (call: string) => hash(`p${call}`) % 9 === 0;
export const workedFromHere = (_l: unknown, call: string, band: string, grid: string | null, mode?: string) =>
  hash(`w${call}|${band}|${grid ?? ''}|${mode ?? ''}`) % (mode ? 6 : 3) === 0;
export const resolveCall = (_l: unknown, call: string) => {
  const c = bare(call), h = hash(`r${c}`);
  return h % 7 === 0 ? null : { dxcc: [291, 291, 1, 230][h % 4]!, cont: ['NA', 'NA', 'NA', 'EU'][h % 4]!, entity: 'x' };
};
// lookup
export const lookupCached = () => null;
export const lookupCall = async () => ({ sources: [] });
// power
export const bandMaxPower = () => 100;
export const splitCall = (c: string) => ({ base: bare(c).split('/').sort((a, b) => b.length - a.length)[0]!, prefix: '' });
