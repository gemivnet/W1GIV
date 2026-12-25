// The callsign panel: who a station is, how far, every contact with it, and what another one would be good for. It
// takes the menu's place beside the page (on a phone, a sheet from the bottom), so nothing it opens from is lost. It never transmits.
import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { useApp, liveStation } from '../app';
import { api, netFetch, useLoad, type Qso } from '../api';
import { dxccApi, type AwardsFull } from '../api/dxcc';
import { localTime, lookupApi, qslLine, type Lookup } from '../api/lookup';
import { wsjtxApi } from '../api/wsjtx';
import { BANDS } from '../bandplan';
import { callPanel, closeCall, logbookUrl, needsFor, rememberCall, swallows, swallowsKey, workUrl, type CallInfo } from '../callpanel';
import { band as bandName, date, mode as modeName } from '../format';
import { gridToLatLon, miles, pathTo } from '../geo';
import { Link, useRouter } from '../router';
import { TxMeter } from './TxMeter';
import { UtcClock } from './UtcClock';
import { baseCall, qrzUrl } from './CallLink';
import { say, useNarrow } from './ui';

export const useCallPanel = () => useSyncExternalStore(callPanel.subscribe, callPanel.get);

let awardsCache: { at: number; p: Promise<AwardsFull> } | null = null;
const awards = () => {
  if (!awardsCache || Date.now() - awardsCache.at > 60_000) {
    const p = dxccApi.awards();
    awardsCache = { at: Date.now(), p };
    p.catch(() => { awardsCache = null; });
  }
  return awardsCache.p;
};

/** Every contact with this operator, portable calls included (K9ZZA/P under K9ZZA), newest first; those made from an archived station apart: they count for nothing here. */
async function history(call: string): Promise<{ rows: Qso[]; old: Qso[] }> {
  const base = baseCall(call);
  const [live, all] = await Promise.all([api.qsos({ q: base, limit: 500, archive: false }), api.qsos({ q: base, limit: 500 })]);
  const mine = (x: Qso[]) => x.filter((q) => baseCall(q.call) === base);
  const rows = mine(live.rows), ids = new Set(rows.map((q) => q.id));
  return { rows, old: mine(all.rows).filter((q) => !ids.has(q.id)) };
}

/** The US state the awards count this call in; null when it is not known. */
const whereIs = (i: CallInfo): Promise<{ state: string | null } | null> =>
  netFetch(`/api/awards/place?call=${encodeURIComponent(i.call)}${i.grid ? `&grid=${encodeURIComponent(i.grid)}` : ''}`).then((r) => (r.ok ? r.json() as Promise<{ state: string | null }> : null)).catch(() => null);

/** A contact from a station he has left: said, and not counted. */
function Archived({ rows }: { rows: Qso[] }) {
  const { stations } = useApp();
  const names = [...new Set(rows.filter((q) => !busted(q)).map((q) => q.station))].filter((id) => stations.some((s) => s.id === id && s.archive)).map((id) => stations.find((s) => s.id === id)!.name);
  return names.length ? <div className="ss-muted" style={{ fontSize: 12 }}>Also worked from {names.join(' and ')}, not counted.</div> : null;
}

const busted = (q: Qso) => q.fields.APP_W1GIV_BUSTED === 'Y';

function Path({ l, info, logged }: { l: Lookup | undefined; info: CallInfo; logged: string | undefined }) {
  const { stations } = useApp();
  const known = !!(info.grid || l?.grid || l?.lat !== undefined || logged);
  // nothing better: the middle of the country, which for a big one says little
  const cty = useLoad(() => (known ? Promise.resolve(null) : dxccApi.resolve(info.call).catch(() => null)), [info.call, known]);
  const me = liveStation(stations), from = gridToLatLon(me?.here?.grid ?? me?.grid ?? '');
  if (!from) return null;
  // the grid heard on the air is where the station is now; the lookup says where it lives
  const heard = info.grid ? gridToLatLon(info.grid) : null;
  const home = l?.grid ? gridToLatLon(l.grid) : null;
  const point = l?.lat !== undefined && l?.lon !== undefined ? { lat: l.lat, lon: l.lon } : null;
  const log = logged ? gridToLatLon(logged) : null;
  const middle = cty.data && ![291, 1, 15, 150].includes(cty.data.dxcc) ? { lat: cty.data.lat, lon: cty.data.lon } : null;
  const to = heard ?? home ?? point ?? log ?? middle;
  if (!to) return null;
  const p = pathTo(from, to);
  const rough = !heard && !home && (point ? l?.from.lat === 'cty' : !log);
  return <div style={{ fontSize: 13 }}><b className="m">{miles(p.km)}</b> at <b className="m">{Math.round(p.bearing)}°</b> {rough ? <span className="ss-muted">to the middle of {l?.entity ?? 'the country'}</span> : <span className="ss-muted">{heard ? `to ${info.grid!.toUpperCase()}, as heard` : !home && !point && log ? `to ${logged}, from your log` : ''}</span>}</div>;
}

function Worked({ rows }: { rows: Qso[] }) {
  const good = rows.filter((q) => !busted(q));
  const by = new Map<string, Qso[]>();
  for (const q of good) { const k = `${q.band}|${modeName(q)}`; by.set(k, [...(by.get(k) ?? []), q]); }
  if (!good.length) return <div style={{ fontSize: 13 }}>Never worked.</div>;
  const order = (b: string) => { const i = BANDS.findIndex((x) => x.adif === b.toUpperCase()); return i < 0 ? 99 : i; };
  const lines = [...by.values()].sort((a, b) => order(a[0]!.band) - order(b[0]!.band) || modeName(a[0]!).localeCompare(modeName(b[0]!)));
  return (
    <>
      <div style={{ fontSize: 13 }}>Worked {good.length === 1 ? 'once' : `${good.length} times`}, last {date(good[0]!.time)}.{good.some((q) => q.lotw.confirmed) ? '' : ' Not confirmed on LoTW.'}</div>
      <div style={{ overflowX: 'auto' }}>
        <table className="ss-table cp-table">
          <thead><tr><th>Band, last</th><th>QSL</th></tr></thead>
          <tbody>{lines.map((l) => {
            const q = l[0]!, lotw = l.some((x) => x.lotw.confirmed), qrz = l.some((x) => x.qrz?.status === 'confirmed');
            return (
              <tr key={`${q.band}${modeName(q)}`}>
                <td>{bandName(q.band)} {modeName(q)}{l.length > 1 ? <span className="ss-muted"> ×{l.length}</span> : null}<div className="m" style={{ whiteSpace: 'nowrap', fontSize: 11 }}><Link to={`/qso/${q.id}`} title="Open this contact">{date(q.time)}</Link></div></td>
                <td><span style={{ display: 'inline-flex', flexDirection: 'column', gap: 3, alignItems: 'flex-start' }}>{lotw ? <span className="ss-tag ss-good" style={{ padding: '0 5px' }}>LoTW</span> : null}{qrz ? <span className="ss-tag ss-good" style={{ padding: '0 5px' }}>QRZ</span> : null}{!lotw && !qrz ? <span className="ss-muted">no</span> : null}</span></td>
              </tr>
            );
          })}</tbody>
        </table>
      </div>
    </>
  );
}

function Panel({ info, path }: { info: CallInfo; path: string }) {
  const narrow = useNarrow();
  const box = useRef<HTMLElement>(null);
  const look = useLoad(() => lookupApi.lookup(info.call), [info.call]);
  const past = useLoad(() => history(info.call), [info.call]);
  const aw = useLoad(awards, [info.call]);
  // a new call: the old call's answers are someone else's
  const l = look.data && look.data.call.toUpperCase() === info.call ? look.data : undefined;
  const rows = past.loading ? undefined : past.data?.rows, old = past.loading ? [] : past.data?.old ?? [];
  const mhz = Number(info.freq) || null;
  const band = mhz ? BANDS.find((b) => mhz >= b.lo && mhz <= b.hi)?.adif : undefined;
  // the state the server counts for it (the same for Spots, Digital and Awards); asked after the lookup, which may be what tells it
  const at = useLoad(() => (l ? whereIs(info) : Promise.resolve(undefined)), [l, info.call, info.grid]);
  const needs = useMemo(() => (aw.data && l && !at.loading && at.data !== undefined ? needsFor(aw.data, { dxcc: l.dxcc, entity: l.entity, state: at.data?.state ?? undefined, band }) : undefined), [aw.data, l, band, at.loading, at.data]);
  const place = l ? [l.city, l.state, l.entity ?? l.country].filter(Boolean).join(', ') : '';
  const qsl = l ? qslLine(l.qsl) : null;
  useEffect(() => { box.current?.focus({ preventScroll: true }); rememberCall(info.call); }, [info.call]);

  const halt = () => wsjtxApi.get().then(async (r) => {
    const on = r.instances.filter((i) => i.online);
    if (!on.length) throw new Error('WSJT-X is not linked.');
    for (const i of on) await wsjtxApi.halt(i.id);
    say('Halt TX sent to WSJT-X.', { tone: 'tx' });
  }).catch((e: Error) => say(`Halt TX failed: ${e.message}`, { tone: 'bad' }));

  return (
    <aside ref={box} tabIndex={-1} className="callpanel" role="dialog" aria-label={`Station ${info.call}`}
      // keys typed here stay here: a page's own shortcuts (Digital has some that act on the radio) must not hear them
      onKeyDown={(e) => { e.stopPropagation(); if (e.repeat && e.key === 'Enter') e.preventDefault(); if (e.key === 'Escape') { e.preventDefault(); closeCall(); } }}>
      {!narrow && <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}><UtcClock size={30} /><TxMeter /></div>}
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
        <h2 className="m" style={{ fontSize: 24, flex: 1, minWidth: 0, overflowWrap: 'anywhere' }}>{info.call}</h2>
        {narrow && path === '/digital' && <button type="button" className="ss-btn ss-btn-danger" onClick={() => void halt()}>Halt TX</button>}
        <button type="button" className="ss-btn" aria-label={`Close ${info.call}`} onClick={closeCall}>Close</button>
      </div>

      <div aria-live="polite" style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
        {look.error && !l ? <div className="ss-muted" style={{ fontSize: 13 }}>Lookup failed: {look.error} <button type="button" className="ss-btn" onClick={look.reload}>Try again</button></div>
          : !l ? <div className="ss-muted" style={{ fontSize: 13 }}>Looking up…</div> : (
            <>
              <div style={{ fontSize: 16, fontWeight: 600 }}>{l.name ?? (l.found ? 'No name listed' : 'Name not known')}</div>
              {place && <div style={{ fontSize: 13 }}>{place}</div>}
              <Path l={l} info={info} logged={[...(rows ?? []), ...old].find((q) => q.fields.GRIDSQUARE)?.fields.GRIDSQUARE} />
              {l.utcOffset !== undefined && <div className="ss-muted" style={{ fontSize: 13 }}>Their time {localTime(l.utcOffset)}</div>}
              {qsl && <div className="ss-muted" style={{ fontSize: 13 }}>QSL: {qsl}</div>}
            </>
          )}
      </div>

      <section aria-label="Needed for" style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
        {needs === undefined ? (aw.error || look.error ? <span className="ss-muted" style={{ fontSize: 13 }}>What it is needed for is not known right now.</span> : null)
          : needs === null ? <span className="ss-muted" style={{ fontSize: 13 }}>Country not known, so no award check.</span>
          : needs.map((x) => <span key={x.text} className={x.tone === 'new' ? 'ss-tag ss-info' : x.tone === 'unconfirmed' ? 'ss-tag ss-warn' : 'ss-tag'} style={{ whiteSpace: 'normal', height: 'auto', minHeight: 22 }}>{x.text}</span>)}
      </section>

      <section aria-label="Contacts" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        {past.error ? <div className="ss-muted" style={{ fontSize: 13 }}>Log not loaded: {past.error}</div> : !rows ? <div className="ss-muted" style={{ fontSize: 13 }}>Checking the log…</div> : <><Worked rows={rows} /><Archived rows={old} /></>}
      </section>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        <Link className="ss-btn ss-btn-primary" to={workUrl(info)} style={{ justifyContent: 'center' }} title="Fills in the log form. It does not tune or transmit.">Open in log form</Link>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
          <Link className="ss-btn" to={logbookUrl(baseCall(info.call))} style={{ flex: 1, justifyContent: 'center' }}>See in logbook</Link>
          <a className="ss-btn" href={qrzUrl(info.call)} target="_blank" rel="noreferrer" style={{ flex: 1, justifyContent: 'center' }}>Open on QRZ</a>
        </div>
      </div>
    </aside>
  );
}

/** Mounted once, in the shell: never inside the row a call sits in, so nothing clicked here can reach that row. */
export function CallPanel() {
  const open = useCallPanel();
  const { path } = useRouter();
  const page = path.split('?')[0]!.replace(/\/+$/, '') || '/';
  const was = useRef(page);
  // another page: the panel's job is done (its own buttons lead to other pages)
  useEffect(() => { if (was.current !== page) { was.current = page; closeCall(); } }, [page]);
  // focus goes back to the call it opened from, if that is still on the page
  const last = useRef(open);
  useEffect(() => {
    const before = last.current;
    last.current = open;
    if (before && !open) {
      const at = document.activeElement;
      if (at && at !== document.body && !at.closest('.callpanel')) return; // they are already somewhere else
      if (before.from?.isConnected) before.from.focus({ preventScroll: true });
      else document.getElementById('main')?.focus({ preventScroll: true });
    }
  }, [open]);
  useEffect(() => {
    const guard = (e: Event) => { if (swallows(e.target as Element | null)) { e.stopPropagation(); e.preventDefault(); } };
    const kinds = ['click', 'dblclick', 'mousedown', 'pointerdown'] as const;
    for (const k of kinds) addEventListener(k, guard, true);
    // Escape from anywhere, not only inside the panel; the page still gets the key too
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape' && !document.querySelector('dialog[open]')) closeCall(); };
    addEventListener('keydown', esc);
    const keys = (e: KeyboardEvent) => { if (swallowsKey(e)) { e.stopPropagation(); e.preventDefault(); } };
    addEventListener('keydown', keys, true);
    return () => { for (const k of kinds) removeEventListener(k, guard, true); removeEventListener('keydown', esc); removeEventListener('keydown', keys, true); };
  }, []);
  return open ? <Panel info={open.info} path={page} /> : null;
}
