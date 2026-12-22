// Logging by hand: one QSO from the Operate form (now) or from any past date, checked before it is saved, plus what
// the Logbook needs around it: edits with every field, previous and next, and undoing an import.
//
//   POST /api/logentry/check        what saving this would do: the station it lands on, the ADIF, likely duplicates
//   POST /api/logentry              save it (409 when it looks like a QSO already in the log, unless duplicateOk)
//   PUT  /api/logentry/:id          change a QSO (Log.editQso); { expect: { call, updated } } refuses one that is not as the
//                                   page showed it (409), { loseConfirmation } gives up a LoTW confirmation
//   GET  /api/logentry/ids          the ids the Logbook's filters match, in list order
//   GET  /api/logentry/neighbors/:id  the QSOs before and after one in that list
//   POST /api/logentry/export       the ADIF of { ids }
//   GET  /api/logentry/imports      the latest file imports, and what undoing each would do
//   POST /api/logentry/imports/:id/undo
//
// Everything here feeds LoTW, which never forgets: a QSO is refused when its date, band and frequency, or station do
// not add up, and it is saved only on the station the page showed.

import { inTx } from '../dbsafe.js';
import { writeAdif, type AdifRecord } from '../adif.js';
import type { Config, Station } from '../config.js';
import { Conflict, FUTURE_MS, isCall, LosesConfirmation, qsoFilter, watts, type Log, type QsoEdit, type QsoRow } from '../db.js';
import { clock } from '../extras.js';
import { imports, undoImport, UndoBusy } from '../importer.js';
import { adifMode, bandEdges, bandFromFreq, core } from '../qso.js';
import { kickUploads } from '../kick.js';
import { assignStation, liveStation, localDay } from '../stations.js';
import { positionOf } from './profiles.js';
import { Reply, type Ctx, type Feature } from './types.js';

/** server.ts mounts this module, so its helpers are only looked up when a request comes in. */
const server = () => import('../server.js');

/** A QSO as the form has it. */
export interface Entry {
  call: string;
  /** 'now' (the server's clock), or the UTC start: 2026-12-09T14:32 or with seconds, a Z or not. */
  when: string;
  /** Mode as picked: FT4, USB, CW. */
  mode: string;
  /** MHz; the band follows it. Or just the band. */
  freq?: string; band?: string;
  rstSent?: string; rstRcvd?: string; name?: string; grid?: string; qth?: string; state?: string; comment?: string;
  /** My power in watts, rig and antenna. Empty: the station's own. */
  power?: string; rig?: string; antenna?: string;
  /** A station profile, when the date alone does not say which; a mobile one needs where it was. */
  profile?: string; myGrid?: string; myState?: string;
}

export interface Checked {
  problems: string[];
  warnings: string[];
  rec: AdifRecord;
  station?: Station;
  /** Profiles to pick from when the date does not decide. */
  choices: Station[];
  duplicates: QsoRow[];
}

const GRID = /^[A-R]{2}\d{2}([A-X]{2}(\d{2})?)?$/i;
/** A mobile's reported position only fits a QSO made just now. */
const HERE_MS = 15 * 60_000;
const FIRST_YEAR = 1945;

/** Turn a form entry into an ADIF record and say what is wrong with it, where it lands and what it may repeat. */
export function checkEntry(cfg: Pick<Config, 'stations'>, log: Log, e: Entry, now = clock()): Checked {
  const problems: string[] = [], warnings: string[] = [];
  const t = (v: unknown) => String(v ?? '').trim();
  const rec: AdifRecord = {};

  const call = t(e.call).toUpperCase().replace(/\s/g, '');
  if (!call) problems.push('Type a callsign.'); else if (!isCall(call)) problems.push(`${call} is not a callsign.`);
  rec.CALL = call;

  const live = t(e.when).toLowerCase() === 'now';
  let at = now;
  if (!live) {
    const w = t(e.when).replace(/Z$/i, '');
    const iso = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2})?$/.test(w) ? `${w}${w.length === 16 ? ':00' : ''}Z` : '';
    at = new Date(iso);
    // 2026-02-30 and 24:60 parse as other moments or not at all
    if (!iso || Number.isNaN(at.getTime()) || at.toISOString().slice(0, 19) !== iso.slice(0, 19)) { problems.push('Give the UTC date and time.'); at = now; }
    else if (at.getTime() > now.getTime() + FUTURE_MS) problems.push('That is in the future. The date and time are UTC.');
    else if (at.getUTCFullYear() < FIRST_YEAR) problems.push(`That is before ${FIRST_YEAR}.`);
  }
  const ts = at.toISOString();
  rec.QSO_DATE = ts.slice(0, 10).replace(/-/g, '');
  rec.TIME_ON = ts.slice(11, 19).replace(/:/g, '');

  const freq = t(e.freq).replace(',', '.'), band = t(e.band).toUpperCase();
  if (freq) {
    const on = /^\d+(\.\d+)?$/.test(freq) ? bandFromFreq(freq) : undefined;
    if (!on) problems.push(`${freq} MHz is not on an amateur band.`);
    else if (band && band !== on) problems.push(`${freq} MHz is on ${on.toLowerCase()}, not ${band.toLowerCase()}.`);
    if (on) { rec.BAND = on; rec.FREQ = Number(freq).toFixed(6); }
  } else if (!band) problems.push('Give the band or the frequency.');
  else if (!bandEdges(band)) problems.push(`${band.toLowerCase()} is not an amateur band.`);
  else rec.BAND = band;

  const mode = t(e.mode).toUpperCase();
  if (!/^[A-Z0-9-]{2,12}$/.test(mode)) problems.push('Pick the mode.'); else Object.assign(rec, adifMode(mode));

  const grid = t(e.grid);
  if (grid && !GRID.test(grid)) problems.push('Their grid is a 4, 6 or 8 character locator.');
  const state = t(e.state).toUpperCase();
  if (state && !/^[A-Z0-9]{1,3}$/.test(state)) problems.push('Their state is the two letter code.');
  let power = '';
  try { power = watts(t(e.power)); } catch { problems.push('Power is in watts, for example 100.'); }
  for (const [k, v] of Object.entries({
    RST_SENT: t(e.rstSent), RST_RCVD: t(e.rstRcvd), NAME: t(e.name), GRIDSQUARE: grid, QTH: t(e.qth), STATE: state, COMMENT: t(e.comment),
    TX_PWR: power, MY_RIG: t(e.rig), MY_ANTENNA: t(e.antenna),
  })) if (v) rec[k] = v;

  // Which station: the one live now, the one picked, else the one whose dates cover the day
  const open = cfg.stations.filter((s) => !s.archive);
  const day = localDay(ts);
  const covers = (s: Station) => (!s.from || day >= s.from) && (!s.to || day <= s.to);
  let st: Station | undefined;
  if (e.profile) {
    st = cfg.stations.find((s) => s.id === e.profile);
    if (!st) problems.push('That station profile does not exist.');
  } else if (live) {
    st = liveStation(cfg.stations, day);
    if (!st) problems.push('No live station profile to log to.');
  } else {
    const id = assignStation(rec, cfg.stations);
    st = cfg.stations.find((s) => s.id === id);
    if (!st) problems.push(`No one station profile covers ${day}. Pick the station.`);
  }
  if (st) {
    const span = `${st.from ?? 'the start'} to ${st.to ?? 'now'}`;
    if (st.archive) problems.push(`${day} belongs to ${st.name}, an archived station. Nothing new is logged there.`);
    else if (!covers(st)) {
      if (live) warnings.push(`${st.name} is dated ${span}, so this stays off LoTW until the profile's dates are fixed.`);
      else problems.push(`${st.name} is dated ${span}, and this QSO is on ${day}.`);
    }
    // Placed by its date, it carries no grid of its own (the station's fills in): correct the date later and it
    // moves to that day's station. Placed by hand, or made now, it says where it was made.
    if (live || e.profile || st.kind === 'mobile') {
      rec.STATION_CALLSIGN = st.callsign;
      rec.MY_GRIDSQUARE = st.grid;
    }
    if (st.kind === 'mobile') {
      const myGrid = t(e.myGrid), myState = t(e.myState).toUpperCase();
      const here = Math.abs(now.getTime() - at.getTime()) <= HERE_MS ? positionOf(log, st) : undefined;
      if (myGrid) {
        if (!/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(myGrid)) problems.push('My grid is a 4 or 6 character locator.');
        rec.MY_GRIDSQUARE = myGrid;
        if (myState) rec.MY_STATE = myState;
      } else if (here) {
        rec.MY_GRIDSQUARE = here.grid;
        if (here.state) rec.MY_STATE = here.state;
        if (here.county) rec.MY_CNTY = here.state ? `${here.state},${here.county}` : here.county;
      } else if (!st.archive) problems.push(`${st.name} moves. Give the grid you were in.`);
    }
    if (st.kind === 'mobile' && st.dxcc === 291 && !rec.MY_STATE && st.upload) warnings.push('Without the state you were in, it stays off LoTW.');
    // the log sorts by grid and date itself: it must agree, or the QSO would move by itself later
    if (!st.archive && assignStation(rec, cfg.stations) !== st.id) problems.push(`The date and grid do not put this QSO on ${st.name}. Check the profile's dates on the Stations page.`);
    if (call && call === st.callsign.toUpperCase()) problems.push(`${call} is your own call.`);
  }

  const c = core(rec);
  return { problems, warnings, rec, station: st, choices: open, duplicates: c && isCall(c.call) ? log.probableDuplicates(c) : [] };
}

/** What happens to it after it is saved, in words. */
function fate(cfg: Config, st: Station): string {
  const lotw = st.upload ? 'goes to LoTW with the next upload' : 'stays off LoTW (this station does not upload)';
  return `It ${lotw}${(cfg.qrzLogbooks ?? {})[st.id] ? ' and to QRZ' : ''}.`;
}

async function checkJson(cfg: Config, log: Log, r: Checked) {
  const { qsoJson } = await server();
  const d = r.station ? log.defaultsOf(r.rec, r.station.id) : {};
  return {
    problems: r.problems, warnings: r.warnings, rec: r.rec,
    station: r.station ? { id: r.station.id, name: r.station.name, callsign: r.station.callsign, grid: r.rec.MY_GRIDSQUARE ?? r.station.grid, kind: r.station.kind, archive: r.station.archive, upload: r.station.upload } : null,
    fate: r.station && !r.station.archive ? fate(cfg, r.station) : '',
    choices: r.choices.map((s) => ({ id: s.id, name: s.name, grid: s.grid, kind: s.kind })),
    /** What the station fills in when the form leaves them empty. */
    defaults: { rig: d.MY_RIG ?? '', antenna: d.MY_ANTENNA ?? '' },
    duplicates: r.duplicates.map((q) => qsoJson(q, cfg.qrzLogbooks)),
  };
}

const entryOf = async (c: Ctx): Promise<Entry & { station?: string; duplicateOk?: boolean }> => {
  const b = await c.body();
  return (b && typeof b === 'object' ? b : {}) as Entry & { station?: string; duplicateOk?: boolean };
};

const EDIT = ['call', 'band', 'mode', 'submode', 'freq', 'time', 'rstSent', 'rstRcvd', 'grid', 'name', 'qth', 'comment', 'notes', 'state', 'power', 'rig', 'antenna'] as const;

export const logEntry: Feature = {
  name: 'logentry',
  routes: [
    { method: 'POST', path: '/api/logentry/check', handle: async (c) => checkJson(c.cfg, c.log, checkEntry(c.cfg, c.log, await entryOf(c))) },
    {
      method: 'POST', path: '/api/logentry',
      handle: async (c) => {
        const e = await entryOf(c);
        // looked for and stored in one step, so two saves cannot both find the log without it
        const { r, a } = inTx(c.log.db, () => {
          const r = checkEntry(c.cfg, c.log, e);
          // the page showed one station and the dates now say another (a profile edited, midnight passed)
          if (r.problems.length || (e.station && e.station !== r.station!.id) || (r.duplicates.length && e.duplicateOk !== true)) return { r, a: undefined };
          // never merged silently: a likely duplicate was just refused or confirmed as a second contact
          const a = c.log.addQso(r.rec, t(e.when) === 'now' ? 'operate' : 'manual', { noMerge: true });
          if (!a || a.station !== r.station!.id) throw new Error('the QSO could not be saved');
          return { r, a };
        });
        const body = () => checkJson(c.cfg, c.log, r);
        if (r.problems.length) return new Reply(422, { error: r.problems.join(' '), ...(await body()) });
        if (e.station && e.station !== r.station!.id) return new Reply(409, { error: `This would now be logged to ${r.station!.name}. Check it and save again.`, ...(await body()) });
        if (!a) return new Reply(409, { error: `${r.rec.CALL} is already in the log around that time.`, duplicate: true, ...(await body()) });
        kickUploads(c.cfg, c.log);
        const { station, fate } = await body();
        return { id: a.id, qso: (await server()).qsoJson(c.log.qso(a.id)!, c.cfg.qrzLogbooks), station, fate };
      },
    },
    { method: 'GET', path: '/api/logentry/ids', handle: (c) => ({ ids: c.log.qsoIds(qsoFilter(c.url.searchParams, c.cfg)) }) },
    {
      method: 'GET', path: /^\/api\/logentry\/neighbors\/(?<id>\d+)$/,
      handle: (c) => {
        const ids = c.log.qsoIds(qsoFilter(c.url.searchParams, c.cfg)), i = ids.indexOf(Number(c.params.id));
        return { newer: i > 0 ? ids[i - 1]! : null, older: i >= 0 && i < ids.length - 1 ? ids[i + 1]! : null, index: i, total: ids.length };
      },
    },
    {
      method: 'POST', path: '/api/logentry/export',
      handle: async (c) => {
        const ids = ((await c.body()) as { ids?: unknown } | null)?.ids;
        const list = (Array.isArray(ids) ? ids : []).map(Number).filter((x) => Number.isInteger(x) && x > 0);
        if (!list.length) return new Reply(400, { error: 'send { ids }' });
        const want = new Set(list);
        return new Reply(200, writeAdif((await server()).exportRecords(c.log, c.log.qsos().filter((r) => want.has(r.id)))), 'text/plain');
      },
    },
    { method: 'GET', path: '/api/logentry/imports', handle: (c) => ({ imports: imports(c.log) }) },
    {
      method: 'POST', path: /^\/api\/logentry\/imports\/(?<id>\d+)\/undo$/,
      handle: (c) => {
        try {
          const r = undoImport(c.log, Number(c.params.id));
          kickUploads(c.cfg, c.log);
          return r;
        } catch (e) { return new Reply(e instanceof UndoBusy ? 409 : 422, { error: (e as Error).message }); }
      },
    },
    {
      method: 'PUT', path: /^\/api\/logentry\/(?<id>\d+)$/,
      handle: async (c) => {
        const id = Number(c.params.id), b = ((await c.body()) ?? {}) as Record<string, unknown>;
        if (!c.log.qso(id)) return new Reply(404, { error: 'not found' });
        const edit: QsoEdit = {};
        for (const k of EDIT) if (b[k] !== undefined && b[k] !== null) edit[k] = String(b[k]);
        if (b.loseConfirmation === true) edit.loseConfirmation = true;
        try {
          const r = inTx(c.log.db, () => { c.log.expect(id, b.expect as { call?: string; updated?: string } | undefined); return c.log.editQso(id, edit); });
          kickUploads(c.cfg, c.log);
          return { ...r, qso: (await server()).qsoJson(c.log.qso(r.id)!, c.cfg.qrzLogbooks) };
        } catch (e) { return new Reply(e instanceof Conflict ? 409 : 422, { error: (e as Error).message, ...(e instanceof LosesConfirmation ? { losesConfirmation: true } : {}) }); }
      },
    },
  ],
};

const t = (v: unknown) => String(v ?? '').trim().toLowerCase();
