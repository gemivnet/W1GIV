// Add a QSO from another time: an old paper log, or a radio the computer cannot see. The server checks it as it is
// typed (which station it lands on, whether it is already in the log) and refuses what does not add up.
import { useEffect, useRef, useState } from 'react';
import { api, ApiError, type Entry, type EntryCheck, type Qso } from '../../api';
import { Link } from '../../router';
import { parseMhz } from '../../api/rigs';
import { date as day, utc } from '../../format';
import { useDraft } from './draft';
import { BLANK, FIELD_GRID, parseTime, QsoFields, usualRst, type Values } from './fields';
import { Duplicates } from './Duplicates';

const isCheck = (b: unknown): b is EntryCheck => !!b && typeof b === 'object' && Array.isArray((b as EntryCheck).problems);

export function AddQso({ call = '', draft, onCall, onSaved, suggest, autoFocus = true }: {
  call?: string;
  /** Keep what is typed under this name until it is saved, so leaving the page loses nothing. */
  draft?: string; onCall?: (call: string) => void; onSaved?: (q: Qso) => void;
  /** Who holds the call now, offered to fill in. */
  suggest?: { name?: string; grid?: string; qth?: string; state?: string };
  autoFocus?: boolean;
}) {
  // the time starts empty: the moment of typing is not when an old QSO happened
  const [v, setV] = useDraft<Values>(draft, () => ({ ...BLANK, call, date: new Date().toISOString().slice(0, 10) }));
  const [place, setPlace] = useDraft(draft && `${draft}.place`, () => ({ profile: '', myGrid: '', myState: '' }));
  const [check, setCheck] = useState<EntryCheck>();
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');
  const [done, setDone] = useState<{ q: Qso; text: string }>();
  const set = (p: Partial<Values>) => {
    setV((x) => {
      const y = { ...x, ...p };
      // the usual report follows the mode until one is typed
      if (p.mode !== undefined) for (const k of ['rstSent', 'rstRcvd'] as const) if (x[k] === usualRst(x.mode)) y[k] = usualRst(y.mode);
      return y;
    }); if (p.call !== undefined) onCall?.(p.call);
    setErr('');
  };

  // an unstarted form kept from another day starts today
  useEffect(() => { if (!v.call) setV((x) => ({ ...x, date: new Date().toISOString().slice(0, 10) })); else onCall?.(v.call); }, []);

  const time = parseTime(v.time);
  const mhz = v.freq ? parseMhz(v.freq) : null;
  const entry: Entry = {
    call: v.call, when: v.date && time ? `${v.date}T${time}` : '', mode: v.mode, freq: v.freq ? (mhz ? String(mhz) : v.freq) : undefined, band: v.band,
    rstSent: v.rstSent, rstRcvd: v.rstRcvd, name: v.name, grid: v.grid, qth: v.qth, state: v.state, comment: v.comment,
    power: v.power, rig: v.rig, antenna: v.antenna, profile: place.profile || undefined, myGrid: place.myGrid || undefined, myState: place.myState || undefined,
  };
  const key = JSON.stringify(entry);
  const latest = useRef(key); latest.current = key;
  useEffect(() => {
    const t = setTimeout(() => { api.checkEntry(entry).then((c) => { if (latest.current === key) setCheck(c); }, () => { /* saving says so */ }); }, 250);
    return () => clearTimeout(t);
  }, [key]);

  const dup = check?.duplicates ?? [];
  async function save(duplicateOk: boolean) {
    if (busy) return;
    setTried(true); setErr(''); setDone(undefined); setBusy(true);
    try {
      const r = await api.addEntry({ ...entry, station: check?.station?.id, duplicateOk });
      setDone({ q: r.qso, text: `Logged ${r.qso.call}, ${day(r.qso.time)} ${utc(r.qso.time)} UTC, to ${r.station?.name ?? r.qso.station}. ${r.fate}` });
      // the next line of the same paper log: same day, band and rig, a new time and call
      setV((x) => ({ ...BLANK, date: x.date, band: x.band, mode: x.mode, rstSent: usualRst(x.mode), rstRcvd: usualRst(x.mode), freq: x.freq, power: x.power, rig: x.rig, antenna: x.antenna }));
      setTried(false); setCheck(undefined); onCall?.(''); onSaved?.(r.qso);
    } catch (e) {
      const b = (e as ApiError).body;
      if (isCheck(b)) setCheck(b);
      if (!isCheck(b) || !(b as EntryCheck & { duplicate?: boolean }).duplicate) setErr(isCheck(b) && b.problems.length ? '' : `Not logged: ${(e as Error).message}`);
    } finally { setBusy(false); }
  }

  const st = check?.station;
  const when = entry.when !== '';
  const mobile = st?.kind === 'mobile';
  const offer = suggest && ((suggest.name && !v.name) || (suggest.grid && !v.grid) || (suggest.qth && !v.qth) || (suggest.state && !v.state));
  return (
    <form aria-label="Add a QSO from another time" onSubmit={(e) => { e.preventDefault(); void save(false); }} style={{ display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
      <div style={FIELD_GRID}>
        <QsoFields v={v} set={set} defaults={check?.defaults} autoFocus={autoFocus} />
        <label style={{ display: 'flex', flexDirection: 'column', gap: 5, gridColumn: 'span 2', minWidth: 0 }}><span className="ss-label">Station</span>
          <select className="ss-input" value={place.profile} onChange={(e) => setPlace({ ...place, profile: e.target.value })}>
            <option value="">By the date{!place.profile && st && when ? `: ${st.name}` : ''}</option>
            {check?.choices.map((s) => <option key={s.id} value={s.id}>{s.name} · {s.grid}</option>)}
          </select></label>
        {mobile && <>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">My grid</span><input className="ss-input m" value={place.myGrid} onChange={(e) => setPlace({ ...place, myGrid: e.target.value })} /></label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">My state</span><input className="ss-input m" maxLength={2} value={place.myState} onChange={(e) => setPlace({ ...place, myState: e.target.value.toUpperCase() })} /></label>
        </>}
      </div>
      {offer && <div style={{ fontSize: 12, color: 'var(--muted)', display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
        Today {v.call} is {[suggest.name, suggest.qth].filter(Boolean).join(', ') || suggest.grid}.
        <button type="button" className="ss-btn ss-btn-sm" onClick={() => set({ name: v.name || suggest.name || '', grid: v.grid || suggest.grid || '', qth: v.qth || suggest.qth || '', state: v.state || suggest.state || '' })}>Fill in</button>
      </div>}
      <div aria-live="polite" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        {st && when && !st.archive && <div style={{ fontSize: 13 }}><span style={{ color: 'var(--muted)' }}>Logged to</span> <b>{st.name}</b> · <span className="m">{st.callsign} {st.grid}</span>. {check!.fate}</div>}
        {check?.problems.length && (tried || v.call.length >= 3) ? (
          <ul style={{ margin: 0, paddingLeft: 18, fontSize: 13, color: tried ? 'var(--bad-ink)' : 'var(--muted)' }}>{check.problems.map((p) => <li key={p}>{p}</li>)}</ul>
        ) : null}
        {check?.warnings.map((w) => <div key={w} style={{ fontSize: 13, color: 'var(--warn-ink)' }}>{w}</div>)}
        <Duplicates list={dup}>
          {!check?.problems.length && <button type="button" className="ss-btn" disabled={busy} onClick={() => void save(true)}>It is a different contact, log it too</button>}
        </Duplicates>
        {err && <div role="alert" style={{ fontSize: 13, color: 'var(--bad-ink)' }}>{err}</div>}
        {done && <div role="status" className="ss-good" style={{ borderRadius: 'var(--radius-lg)', padding: '8px 12px', fontSize: 13 }}>{done.text} <Link to={`/qso/${done.q.id}`}>Open it</Link></div>}
      </div>
      <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
        <button type="button" className="ss-btn" onClick={() => { setV({ ...BLANK, date: v.date }); setPlace({ profile: '', myGrid: '', myState: '' }); setTried(false); setErr(''); setDone(undefined); onCall?.(''); }}>Clear</button>
        {/* a likely duplicate is saved with its own button, never by Enter */}
        <button type="submit" className="ss-btn ss-btn-primary" disabled={busy || dup.length > 0}>{busy ? 'Logging…' : st && when && !st.archive ? `Log to ${st.name}` : 'Log QSO'}</button>
      </div>
    </form>
  );
}
