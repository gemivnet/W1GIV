// Satellites: real pass predictions for the live station (CelesTrak elements, SGP4 on the server), the sky plot drawn
// from each pass's computed track, the countdown from the browser clock, and uplink/downlink from the SatNOGS DB with
// Doppler from the range rate. Arming Doppler tracking retunes the rig over rigctld from AOS to LOS (/api/sats/track).
import { useEffect, useState } from 'react';
import { useQueryState } from '../router';
import { useLoad } from '../api';
import { countdown, doppler, rangeRateAt, satsApi, trackApi, tracking, type LinkInfo, type SatInfo, type SatPass, type TrackPoint, type TrackState } from '../api/sats';
import { Failed, Loading, Seg, say } from '../components/ui';
import { remindersApi, useNotifyPermission } from '../api/reminders';
import { rigsApi, rigControlWhy } from '../api/rigs';
import { LogPass } from '../components/sats/LogPass';

/** A pass with its path across the sky (fetched for the one picked). */
type Drawn = SatPass & { track: TrackPoint[] };

const HOURS = 12;
/** Same as the server's doppler.ts ARM_LEAD_MS. */
const ARM_LEAD_MS = 15 * 60_000;
const LOCKED = 'Manual tuning and the scanner are locked until the pass ends or you stop tracking.';
const MIN_EL = [{ value: '0', label: 'Any' }, { value: '15', label: '15°' }, { value: '30', label: '30°' }, { value: '45', label: '45°' }];
// In use: the server's curated list of FM and linear satellites people actually work (sats.ts activeSet).
const MODES = [{ value: 'use', label: 'In use' }, { value: 'fm', label: 'FM' }, { value: 'linear', label: 'Linear' }, { value: 'all', label: 'All' }];
const showsPass = (mode: string, p: SatPass) =>
  mode === 'fm' ? p.kind === 'FM' : mode === 'linear' ? p.kind === 'Linear' : mode === 'all' || (p.active && p.kind !== 'Other');
const DIRS = ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'];
const dir = (az: number) => DIRS[Math.round(az / 45) % 8];
const hhmm = (iso: string) => iso.slice(11, 16);

/** How long ago an ISO time was, in words. */
function ago(iso: string | null, now: number) {
  if (!iso) return 'never';
  const h = (now - Date.parse(iso)) / 3600_000;
  if (h < 1) return 'within the hour';
  if (h < 24) return `${Math.floor(h)} h ago`;
  return `${Math.floor(h / 24)} d ago`;
}
/** Hz as the design writes frequencies: 436.795 (nominal) or 436.805.0 (tuned, to 100 Hz). */
const mhz = (hz: number) => (hz / 1e6).toFixed(3);
function tuned(hz: number) {
  const h = Math.round(hz / 100);
  return `${Math.floor(h / 10000)}.${String(Math.floor(h / 10) % 1000).padStart(3, '0')}.${h % 10}`;
}
/** +1.2 / −0.4, rounded first so a tiny negative never shows as "−0" (it shows as "0"). */
function signed(n: number, digits = 1) {
  const r = Number(n.toFixed(digits));
  return `${r > 0 ? '+' : r < 0 ? '−' : ''}${Math.abs(r).toFixed(digits)}`;
}

/** Sky position (az, el) to plot coordinates: zenith in the middle, horizon on the outer ring, north up. */
function xy(az: number, el: number) {
  const r = (108 * (90 - Math.max(0, el))) / 90, a = (az * Math.PI) / 180;
  return [120 + r * Math.sin(a), 120 - r * Math.cos(a)] as const;
}

/** Where the satellite is now along the track, if the pass is in progress. */
function liveAt(p: Drawn, now: number) {
  const ts = p.track.map((x) => Date.parse(x.t));
  const i = ts.findIndex((x) => x > now);
  if (i <= 0) return undefined;
  const a = p.track[i - 1]!, b = p.track[i]!, f = (now - ts[i - 1]!) / (ts[i]! - ts[i - 1]!);
  const daz = ((b.az - a.az + 540) % 360) - 180;
  return { az: (a.az + daz * f + 360) % 360, el: a.el + (b.el - a.el) * f };
}

function SkyPlot({ p, now }: { p: Drawn; now: number }) {
  const pts = p.track.map((s) => xy(s.az, s.el));
  const d = pts.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join(' ');
  const [rx, ry] = pts[0]!, [sx, sy] = pts[pts.length - 1]!, [px, py] = xy(p.maxAz, p.maxEl);
  const cur = liveAt(p, now);
  const [cx, cy] = cur ? xy(cur.az, cur.el) : [0, 0];
  return (
    <svg viewBox="0 0 240 240" role="img" aria-label={`Sky plot: ${p.sat} rises in the ${dir(p.aosAz)}, peaks at ${Math.round(p.maxEl)} degrees, sets in the ${dir(p.losAz)}`} style={{ width: 240, height: 240, flex: 'none', maxWidth: '100%' }}>
      <circle cx="120" cy="120" r="108" fill="var(--map-sea)" stroke="var(--line-strong)" />
      <circle cx="120" cy="120" r="72" fill="none" stroke="var(--map-grid-major)" />
      <circle cx="120" cy="120" r="36" fill="none" stroke="var(--map-grid-major)" />
      <path d="M120 12V228 M12 120H228" stroke="var(--map-grid-major)" />
      <g fontSize="11" fill="var(--muted)" fontFamily="Inter,system-ui"><text x="116" y="10">N</text><text x="230" y="124">E</text><text x="116" y="239">S</text><text x="0" y="124">W</text></g>
      <path d={d} fill="none" stroke="var(--data-blue)" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round" />
      <circle cx={rx} cy={ry} r="5" fill="var(--data-green)" />
      <circle cx={sx} cy={sy} r="5" fill="var(--surface)" stroke="var(--muted)" strokeWidth="2" />
      <circle cx={px} cy={py} r="4" fill="var(--data-blue)" />
      {cur && <circle cx={cx} cy={cy} r="7" fill="none" stroke="var(--data-blue)" strokeWidth="2.5"><title>{`Now: ${Math.round(cur.az)}° az, ${Math.round(cur.el)}° el`}</title></circle>}
    </svg>
  );
}

function LinkCard({ label, l, p, now, up }: { label: string; l?: LinkInfo; p: SatPass | Drawn; now: number; up: boolean }) {
  // During the pass: the Doppler right now. Before it: what to tune at AOS.
  const aos = Date.parse(p.aos), los = Date.parse(p.los);
  // Until the path has loaded, the nominal frequency stands in
  const { rr, rate } = p.track ? rangeRateAt(p as Drawn, Math.min(Math.max(now, aos), los)) : { rr: 0, rate: 0 };
  const at = now < aos ? 'at AOS' : 'now';
  const f = l ? doppler(l.hz, rr, up ? 'up' : 'down') : 0;
  // How fast the Doppler moves, Hz/s, from the change in range rate (km/s per second).
  const drift = l ? ((up ? 1 : -1) * l.hz * rate * 1000) / 299_792_458 : 0;
  return (
    <section className="ss-panel" aria-label={label} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><span className="ss-label">{label}</span><div style={{ flex: 1 }} />{l?.mode && <span className="ss-tag ss-good">{l.mode}</span>}</div>
      <div className="m" style={{ fontSize: 30, fontWeight: 500, letterSpacing: '-0.02em' }}>{l ? (p.track ? tuned(f) : mhz(l.hz)) : ''}</div>
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>
        {l
          ? `Nominal ${mhz(l.hz)}${l.lowHz && l.highHz ? ` (${mhz(l.lowHz)} to ${mhz(l.highHz)})` : ''}${p.track ? ` · Doppler ${signed((f - l.hz) / 1000)} kHz ${at} · drifting ${signed(drift, 0)} Hz/s` : ''}`
          : 'No transponder data'}
      </div>
    </section>
  );
}

const TRACK_LABEL: Record<TrackState['status'], [string, string]> = {
  waiting: ['Armed, waiting for AOS', 'ss-tag ss-info'], tracking: ['Tracking', 'ss-tag ss-good'], done: ['Pass over', 'ss-tag'], stopped: ['Stopped', 'ss-tag'], error: ['Stopped on an error', 'ss-tag ss-bad'],
};

/** What the Doppler tracker is doing to the rig right now. */
function TrackPanel({ t, reload }: { t: TrackState; reload: () => void }) {
  const [l, cls] = TRACK_LABEL[t.status];
  const side = (label: string, s: TrackState['down']) => s && (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
      <span className="ss-label">{label}{s.mode ? ` · ${s.mode}` : ''}</span>
      <span className="m" style={{ fontSize: 18, fontWeight: 600 }}>{(s.hz / 1e6).toFixed(4)}</span>
      <span style={{ fontSize: 12, color: 'var(--muted)' }}>{s.hz - s.nominalHz >= 0 ? '+' : ''}{((s.hz - s.nominalHz) / 1000).toFixed(2)} kHz from {(s.nominalHz / 1e6).toFixed(4)}{s.set === null && t.status === 'tracking' ? ' · not set' : ''}</span>
    </div>
  );
  const nudge = (d: number) => void trackApi.offset(t.offsetHz + d).then(reload, (e: Error) => say(e.message));
  return (
    <section className="ss-panel" aria-label="Doppler tracking" style={{ padding: '14px 18px', display: 'flex', gap: 20, flexWrap: 'wrap', alignItems: 'center' }}>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
        <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}><span style={{ fontWeight: 700 }}>{t.sat}</span><span className={cls}>{l}</span></div>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{t.status === 'waiting' ? `AOS ${hhmm(t.aos)} UTC, LOS ${hhmm(t.los)} UTC, peak ${Math.round(t.maxEl)}°` : t.el !== null ? `Az ${t.az}° · El ${t.el}° · ${t.updates} updates` : ''}</span>
      </div>
      {side('Receive', t.down)}
      {t.split !== false && side('Transmit', t.up)}
      {t.up && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
          <span className="ss-label">Passband offset {t.offsetHz >= 0 ? '+' : ''}{t.offsetHz} Hz</span>
          <span style={{ display: 'flex', gap: 4 }}>{[-1000, -100, 100, 1000].map((d) => <button key={d} className="ss-btn ss-btn-sm" type="button" style={{ padding: '0 8px' }} onClick={() => nudge(d)}>{d > 0 ? '+' : ''}{d}</button>)}</span>
        </div>
      )}
      <div style={{ flex: 1 }} />
      {t.tx && tracking(t) && <span className="ss-tag ss-warn">Holding while you transmit</span>}
      {(t.note || t.error) && <span style={{ fontSize: 12, color: t.error ? 'var(--warn-ink)' : 'var(--ink-2)', maxWidth: 360 }}>{t.error ?? t.note}</span>}
      {tracking(t) && <button className="ss-btn" type="button" onClick={() => void trackApi.stop().then(reload)}>Stop</button>}
    </section>
  );
}

export default function Satellites() {
  const passesQ = useLoad(() => satsApi.passes(HOURS, 0));
  const satsQ = useLoad(() => satsApi.list());
  const [now, setNow] = useState(() => Date.now());
  const [elQ, setMinEl] = useQueryState('el', '15');
  const minEl = MIN_EL.some((x) => x.value === elQ) ? Number(elQ) : 15;
  const [modeQ, setModeF] = useQueryState('mode', 'use');
  const modeF = MODES.some((x) => x.value === modeQ) ? modeQ : 'use';
  const [selId, setSel] = useState<string>();
  const [linkSel, setLink] = useState<{ norad: number; i: number }>();
  const setNote = (t: string) => say(t);
  const [track, setTrack] = useState<TrackState | null>(null);
  const loadTrack = () => trackApi.get().then((r) => setTrack(r.track), () => {});
  useEffect(() => { void loadTrack(); const t = setInterval(loadTrack, tracking(track) ? 1000 : 10_000); return () => clearInterval(t); }, [tracking(track)]);
  const rem = useLoad(() => remindersApi.settings(), []);
  const [perm, askPerm] = useNotifyPermission();
  const rigsQ = useLoad(() => rigsApi.list(), []);
  const noCtl = rigsQ.data ? rigControlWhy(rigsQ.data.find((x) => x.active)) : '';

  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 1000); return () => clearInterval(t); }, []);
  // Refetch every 5 minutes so the window keeps moving and fresh elements are picked up.
  const { reload } = passesQ;
  useEffect(() => { const t = setInterval(reload, 5 * 60_000); return () => clearInterval(t); }, [reload]);

  const r = passesQ.data;
  const info = new Map<number, SatInfo>((satsQ.data?.sats ?? []).map((s) => [s.norad, s]));
  const passes = (r?.passes ?? []).filter((p) => Date.parse(p.los) > now && p.maxEl >= minEl && showsPass(modeF, p));
  const sel = passes.find((p) => p.id === selId) ?? passes[0];
  const si = sel ? info.get(sel.norad) : undefined;
  // The path of the picked pass only
  const trackQ = useLoad<{ id: string; track: TrackPoint[] } | undefined>(() => (sel ? satsApi.track(sel) : Promise.resolve(undefined)), [sel?.id]);
  const drawn: Drawn | undefined = sel && trackQ.data && Math.abs(Date.parse(trackQ.data.track[0]?.t ?? '') - Date.parse(sel.aos)) < 180_000 && trackQ.data.id.startsWith(`${sel.norad}-`) ? { ...sel, track: trackQ.data.track } : undefined;
  // within 2 min: a fresh set of elements moves the predicted AOS by a few seconds
  const reminderOf = (p: SatPass) => rem.data?.sats.find((x) => x.norad === p.norad && Math.abs(Date.parse(x.aos) - Date.parse(p.aos)) < 120_000);
  const remind = (p: SatPass) => {
    const set = reminderOf(p);
    if (!set && perm === 'default') askPerm();
    (set ? remindersApi.removeSat(set.id) : remindersApi.addSat({ norad: p.norad, sat: p.sat, aos: p.aos, los: p.los, leadMin: 5 }))
      .then(() => { rem.reload(); setNote(set ? `Reminder for the ${p.sat} pass removed.` : `You will get a notification 5 min before ${p.sat} rises${perm === 'denied' ? ', once notifications are allowed for this site' : ''}.`); },
        (e: Error) => setNote(`Could not save the reminder: ${e.message}`));
  };
  const setRems = (rem.data?.sats ?? []).filter((x) => Date.parse(x.los) > now).sort((x, y) => x.aos.localeCompare(y.aos));
  const loggable = (satsQ.data?.sats ?? []).filter((s) => s.primary?.uplink && (s.active || s.norad === sel?.norad) && s.kind !== 'Other').sort((x, y) => x.sat.localeCompare(y.sat));
  // AO-7 and a few others carry more than one voice link: Doppler tracking follows the one picked
  const voice = si?.primary ? [si.primary, ...((si as typeof si & { also?: NonNullable<SatInfo['primary']>[] }).also ?? [])] : [];
  const lk = voice[linkSel?.norad === sel?.norad ? linkSel?.i ?? 0 : 0] ?? voice[0];
  const inPass = sel ? Date.parse(sel.aos) <= now : false;
  // The server arms only within 15 min of AOS, so the rig stays free for the operator until then
  const armFrom = sel ? Date.parse(sel.aos) - ARM_LEAD_MS : 0;
  const tooEarly = !!sel && now < armFrom;
  const armNote = sel ? `Doppler tracking can be armed from ${hhmm(new Date(armFrom).toISOString())} UTC, 15 minutes before AOS. The rig stays yours until then.` : '';
  const secsTo = sel ? Math.max(0, Math.round((Date.parse(inPass ? sel.los : sel.aos) - now) / 1000)) : 0;

  let empty = `No passes ${minEl ? `above ${minEl}° ` : ''}for these satellites in the next ${HOURS} hours.`;
  if (r && !r.grid) empty = 'No live station with a grid in stations.yaml, so there is nowhere to predict passes for.';
  else if (r && !r.tleUpdated) empty = r.error ? `No orbital elements yet: ${r.error}` : 'No orbital elements yet. They load from CelesTrak when the server starts.';

  return (
    <>
      <style>{`@media (max-width: 820px) { .sat-passes { flex: 1 1 100% !important; } .sat-list { max-height: none !important; overflow-y: visible !important; } }`}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Satellites</h1>
        <span style={{ fontSize: 14, color: 'var(--muted)' }}>Passes over {r?.grid ?? 'your grid'} · elements updated {ago(r?.tleUpdated ?? null, now)}</span>
        <div style={{ flex: 1 }} />
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}><span className="ss-label">Peak at least</span><Seg label="Lowest peak elevation" value={String(minEl)} options={MIN_EL} onChange={setMinEl} /></span>
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}><span className="ss-label">Satellites</span><Seg label="Satellites" value={modeF} options={MODES} onChange={setModeF} /></span>
      </header>

      {track && track.status !== 'stopped' && <TrackPanel t={track} reload={loadTrack} />}

      {rem.data && r?.grid && (
        <div className="ss-well" style={{ padding: '8px 12px', fontSize: 13, display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
          {setRems.length === 0 ? <span>No pass reminders set. The bell beside a pass reminds you 5 minutes before it rises.</span> : <>
            <span style={{ fontWeight: 600 }}>Reminders</span>
            {setRems.map((x) => <span key={x.id} className="ss-tag ss-info" style={{ paddingRight: 3 }}>{x.sat} {hhmm(x.aos)} UTC <button type="button" aria-label={`Remove the reminder for ${x.sat}`} onClick={() => void remindersApi.removeSat(x.id).then(rem.reload)} style={{ border: 0, background: 'none', cursor: 'pointer', color: 'inherit', font: 'inherit', padding: '0 5px' }}>×</button></span>)}
          </>}
        </div>
      )}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="ss-panel sat-passes" aria-label="Upcoming passes" style={{ flex: '0 1 330px', minWidth: 'min(280px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <div style={{ display: 'flex', alignItems: 'center', padding: '2px 2px 8px' }}><h2>Next {HOURS} hours</h2></div>
          {passesQ.loading && !r && <Loading what="Predicting passes" />}
          {passesQ.error && <Failed error={passesQ.error} retry={reload} />}
          {r && passes.length === 0 && <div className="ss-empty">{empty}</div>}
          <div className="sat-list" style={{ display: 'flex', flexDirection: 'column', gap: 2, maxHeight: 'min(760px, calc(100vh - 170px))', overflowY: 'auto' }}>
          {passes.map((p) => (
            <div key={p.id} style={{ display: 'flex', alignItems: 'center', borderRadius: 'var(--radius-md)', flex: 'none', background: p.id === sel?.id ? 'var(--accent-soft)' : 'transparent' }}>
            <button type="button" aria-pressed={p.id === sel?.id} onClick={() => setSel(p.id)}
              style={{ flex: 1, minWidth: 0, display: 'flex', alignItems: 'center', gap: 12, padding: '9px 4px 9px 10px', border: 0, font: 'inherit', textAlign: 'left', cursor: 'pointer', color: 'var(--ink)', background: 'transparent' }}>
              <div style={{ width: 46 }}><div className="m" style={{ fontSize: 13, fontWeight: 600 }}>{hhmm(p.aos)}</div><div style={{ fontSize: 11, color: 'var(--muted)' }}>UTC</div></div>
              <div style={{ flex: 1, minWidth: 0 }}><div style={{ fontSize: 13, fontWeight: 600 }}>{p.sat}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{p.mode || 'No transmitter data'} · {Math.round(p.durationS / 60)} min</div></div>
              <span className="m" title="Highest point of the pass" style={{ fontSize: 13, fontWeight: 600, color: p.maxEl >= 45 ? 'var(--good-ink)' : p.maxEl >= 25 ? 'var(--ink)' : 'var(--muted)' }}>{Math.round(p.maxEl)}°</span>
            </button>
            {Date.parse(p.aos) > now ? <button type="button" aria-pressed={!!reminderOf(p)} aria-label={`${reminderOf(p) ? 'Remove the reminder' : 'Remind me 5 minutes before'}: ${p.sat} at ${hhmm(p.aos)} UTC`} title={reminderOf(p) ? 'Reminder set. Click to remove it.' : 'Remind me 5 minutes before'} onClick={() => remind(p)}
              style={{ width: 36, height: 36, border: 0, background: 'none', cursor: 'pointer', display: 'flex', alignItems: 'center', justifyContent: 'center', color: reminderOf(p) ? 'var(--accent-ink)' : 'var(--line-strong)', flex: 'none' }}>
              <svg width="17" height="17" viewBox="0 0 24 24" fill={reminderOf(p) ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M6 9a6 6 0 0 1 12 0c0 6 2 7 2 7H4s2-1 2-7z M10 20a2 2 0 0 0 4 0" /></svg>
            </button> : <span style={{ width: 36, flex: 'none' }} />}
            </div>
          ))}
          </div>
        </section>

        {sel && (
          <div style={{ flex: '1 1 620px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <section className="ss-panel" aria-label={`${sel.sat} pass`} style={{ padding: '18px 20px', display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'center' }}>
              {drawn ? <SkyPlot p={drawn} now={now} /> : <div style={{ width: 240, height: 240, maxWidth: '100%' }}>{trackQ.error ? <Failed error={trackQ.error} retry={trackQ.reload} /> : <Loading />}</div>}
              <div style={{ flex: 1, minWidth: 'min(260px, 100%)', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><span style={{ fontSize: 24, fontWeight: 700, letterSpacing: '-0.01em' }}>{sel.sat}</span>{voice.length > 1 ? <select className="ss-input" aria-label="Transponder" style={{ width: 'auto', maxWidth: '100%' }} value={voice.indexOf(lk!)} onChange={(e) => setLink({ norad: sel.norad, i: Number(e.target.value) })}>{voice.map((v, i) => <option key={i} value={i}>{v.description}</option>)}</select>
                  : lk && <span className="ss-tag" style={{ whiteSpace: 'normal', height: 'auto', minHeight: 22, padding: '3px 8px' }}>{lk.description}</span>}</div>
                <div style={{ display: 'flex', gap: 24, flexWrap: 'wrap' }}>
                  <div><div className="ss-label">{inPass ? 'LOS' : 'AOS'}</div><div style={{ display: 'flex', alignItems: 'baseline', gap: 10, flexWrap: 'wrap' }}><span className="m" style={{ fontSize: 26, fontWeight: 600 }}>{countdown(secsTo)}</span><span className="m" style={{ fontSize: 15, color: 'var(--ink-2)' }}>{hhmm(inPass ? sel.los : sel.aos)} UTC</span></div></div>
                  <div><div className="ss-label">{inPass ? 'Rose at' : 'Rises'}</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{inPass ? `${hhmm(sel.aos)} · ` : ''}{sel.aosAz}° {dir(sel.aosAz)}</div></div>
                  <div><div className="ss-label">Peak</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{Math.round(sel.maxEl)}° · {hhmm(sel.tca)}</div></div>
                  <div><div className="ss-label">Length</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingTop: 8 }}>{Math.round(sel.durationS / 60)} min</div></div>
                </div>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
                  {tracking(track) && track!.norad === sel.norad
                    ? <button className="ss-btn" onClick={() => trackApi.stop().then(loadTrack, (e: Error) => setNote(e.message))}>Stop Doppler tracking</button>
                    : <button className="ss-btn ss-btn-primary" disabled={!!noCtl || tooEarly} title={noCtl || (tooEarly ? armNote : undefined)} onClick={() => trackApi.arm(sel.norad, sel.aos, lk?.description).then((t) => { setTrack(t); setNote(inPass ? `Doppler tracking armed for ${sel.sat}: the rig follows it from now to LOS at ${hhmm(sel.los)} UTC. ${LOCKED}` : `Doppler tracking armed for ${sel.sat}: the rig follows it from AOS at ${hhmm(sel.aos)} UTC to LOS. ${LOCKED}`); }, (e: Error) => setNote(e.message.startsWith('busy:') ? e.message : `Not armed: ${e.message}`))}>Arm Doppler tracking</button>}
                  {!inPass && <button className="ss-btn" aria-pressed={!!reminderOf(sel)} onClick={() => remind(sel)}>{reminderOf(sel) ? 'Reminder set · remove' : 'Remind me 5 min before'}</button>}
                  {!noCtl && tooEarly && !(tracking(track) && track!.norad === sel.norad) && <span style={{ fontSize: 12, color: 'var(--muted)', flexBasis: '100%' }}>{armNote}</span>}
                  {noCtl && !(tracking(track) && track!.norad === sel.norad) && <span style={{ fontSize: 12, color: 'var(--muted)', flexBasis: '100%' }}>{noCtl}</span>}
                </div>
              </div>
            </section>

            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(min(260px, 100%),1fr))', gap: 16 }}>
              <LinkCard label="Uplink" l={lk?.uplink} p={drawn ?? sel} now={now} up />
              <LinkCard label="Downlink" l={lk?.downlink} p={drawn ?? sel} now={now} up={false} />
            </div>

            <div style={{ fontSize: 12, color: 'var(--muted)' }}>{lk && lk !== voice[0] && `Log a pass uses ${voice[0]!.description}. `}Frequencies from the <a href="https://db.satnogs.org/" target="_blank" rel="noreferrer">SatNOGS DB</a> (CC BY-SA 4.0), updated {ago(satsQ.data?.txUpdated ?? null, now)}.</div>
          </div>
        )}
      </div>
      {loggable.length > 0 && <LogPass sats={loggable} start={si} />}
    </>
  );
}
