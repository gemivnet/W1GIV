// Operate: the main station screen. Header, Recent, the log form and the worked-before lookup are live; the radio
// panel, spots, conditions and part of "Up next" are sample data until rig control and the feeds exist.
import { useEffect, useState, type FormEvent } from 'react';
import { api, useLoad, type Qso } from '../api';
import { liveStation, useApp } from '../app';
import { Link, useRouter } from '../router';
import { Icon } from '../components/Icon';
import { Failed, Loading, Sample } from '../components/ui';
import { band, date, freq as fmtFreq, lotw, mode, rst, utc } from '../format';
import { BANDS, CONDITIONS, MODES, RADIO, SPOTS, UP_NEXT, type ModeKey } from '../sample/operate';

const pad = (x: number) => String(x).padStart(2, '0');
const bandOf = (mhz: number) => BANDS.find((b) => mhz >= b.lo && mhz <= b.hi);
const defRst = (m: ModeKey) => (m === 'CW' ? '599' : m === 'DATA' ? '' : '59');

/** Maidenhead locator (4 or 6 characters) to the centre of its square, in degrees. */
function gridLL(g: string): [number, number] | undefined {
  const s = g.trim().toUpperCase();
  if (!/^[A-R]{2}\d{2}([A-X]{2})?$/.test(s)) return undefined;
  const c = (i: number) => s.charCodeAt(i) - 65;
  let lon = c(0) * 20 - 180 + Number(s[2]) * 2;
  let lat = c(1) * 10 - 90 + Number(s[3]);
  if (s.length === 6) { lon += c(4) * (5 / 60) + 2.5 / 60; lat += c(5) * (2.5 / 60) + 1.25 / 60; }
  else { lon += 1; lat += 0.5; }
  return [lat, lon];
}
/** Great-circle distance (km) and short-path bearing between two locators. */
function path(from: string, to: string) {
  const a = gridLL(from), b = gridLL(to);
  if (!a || !b) return undefined;
  const r = Math.PI / 180;
  const [f1, l1, f2, l2] = [a[0] * r, a[1] * r, b[0] * r, b[1] * r];
  const d = 2 * 6371 * Math.asin(Math.sqrt(Math.sin((f2 - f1) / 2) ** 2 + Math.cos(f1) * Math.cos(f2) * Math.sin((l2 - l1) / 2) ** 2));
  const y = Math.sin(l2 - l1) * Math.cos(f2);
  const x = Math.cos(f1) * Math.sin(f2) - Math.sin(f1) * Math.cos(f2) * Math.cos(l2 - l1);
  return { km: Math.round(d), deg: Math.round((Math.atan2(y, x) / r + 360) % 360) };
}

function useNow() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => { const t = setInterval(() => setNow(new Date()), 1000); return () => clearInterval(t); }, []);
  return now;
}

const EMPTY = { call: '', name: '', grid: '', qth: '', notes: '' };
const muted = { color: 'var(--muted)' };

export default function Operate() {
  const { stations, refresh } = useApp();
  const { go } = useRouter();
  const live = liveStation(stations);
  const now = useNow();

  // Radio panel (sample until rig control): frequency in MHz, mode and band feed the log form.
  const [mhz, setMhz] = useState(14.205);
  const [md, setMd] = useState<ModeKey>('USB');
  const [editing, setEditing] = useState(false);
  const [freqText, setFreqText] = useState('');
  const bnd = bandOf(mhz);

  // Log form
  const [f, setF] = useState(EMPTY);
  const [sent, setSent] = useState(defRst('USB'));
  const [rcvd, setRcvd] = useState(defRst('USB'));
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; text: string }>();
  const set = (k: keyof typeof EMPTY) => (e: { target: { value: string } }) =>
    setF({ ...f, [k]: k === 'call' ? e.target.value.toUpperCase().replace(/\s/g, '') : e.target.value });

  function pickMode(m: ModeKey) {
    if (sent === defRst(md)) setSent(defRst(m));
    if (rcvd === defRst(md)) setRcvd(defRst(m));
    setMd(m);
  }
  function pickBand(label: string) {
    const b = BANDS.find((x) => x.label === label)!;
    if (bnd !== b) setMhz(b.def);
  }
  function commitFreq() {
    const parts = freqText.replace(/,/g, '.').replace(/[^\d.]/g, '').split('.');
    const v = Number(parts.length > 1 ? `${parts[0]}.${parts.slice(1).join('')}` : parts[0]);
    if (Number.isFinite(v) && v >= 0.1 && v < 1300) setMhz(Math.round(v * 1e6) / 1e6);
    setEditing(false);
  }

  // Recent contacts from the live station
  const recent = useLoad(() => (live ? api.qsos({ station: live.id, limit: 6 }) : Promise.resolve({ rows: [] as Qso[], total: 0 })), [live?.id]);

  // Worked before: the typed call, across every station
  const [lookCall, setLookCall] = useState('');
  useEffect(() => { const t = setTimeout(() => setLookCall(f.call.trim()), 300); return () => clearTimeout(t); }, [f.call]);
  const worked = useLoad(() => (lookCall.length >= 3 ? api.qsos({ call: lookCall, limit: 5 }) : Promise.resolve(undefined)), [lookCall]);
  const prev = worked.data?.rows[0];

  // Up next: the next contest that has not started
  const contests = useLoad(() => api.contests());
  const nextContest = contests.data
    ?.filter((c) => c.start && Date.parse(c.start) > now.getTime())
    .sort((a, b) => Date.parse(a.start!) - Date.parse(b.start!))[0];

  function clear() { setF(EMPTY); setSent(defRst(md)); setRcvd(defRst(md)); }

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!f.call.trim() || busy) return;
    if (!live) { setNote({ ok: false, text: 'No live station profile to log to.' }); return; }
    const t = new Date();
    const rec: Record<string, string> = {
      CALL: f.call.trim(),
      QSO_DATE: `${t.getUTCFullYear()}${pad(t.getUTCMonth() + 1)}${pad(t.getUTCDate())}`,
      TIME_ON: `${pad(t.getUTCHours())}${pad(t.getUTCMinutes())}${pad(t.getUTCSeconds())}`,
      FREQ: mhz.toFixed(6),
      STATION_CALLSIGN: live.callsign,
      MY_GRIDSQUARE: live.grid,
    };
    if (bnd) rec.BAND = bnd.adif;
    if (md === 'LSB' || md === 'USB') { rec.MODE = 'SSB'; rec.SUBMODE = md; } else rec.MODE = md === 'DATA' ? 'FT8' : md;
    const opt: Record<string, string | undefined> = {
      RST_SENT: sent, RST_RCVD: rcvd, NAME: f.name, GRIDSQUARE: f.grid, QTH: f.qth, COMMENT: f.notes, MY_RIG: live.rig, MY_ANTENNA: live.antenna,
    };
    for (const [k, v] of Object.entries(opt)) if (v?.trim()) rec[k] = v.trim();
    setBusy(true); setNote(undefined);
    try {
      const r = await api.logQso(rec);
      setNote({
        ok: true,
        text: r.added
          ? `Logged ${rec.CALL} at ${utc(t.toISOString())} UTC, ${bnd ? band(bnd.adif) : `${rec.FREQ} MHz`} ${rec.SUBMODE ?? rec.MODE}.`
          : `${rec.CALL} at this time was already in the log.`,
      });
      clear();
      recent.reload();
      refresh();
    } catch (err) {
      const body = (err as { body?: { refused?: { reason: string }[] } }).body;
      setNote({ ok: false, text: `Not logged: ${body?.refused?.[0]?.reason ?? (err as Error).message}` });
    } finally { setBusy(false); }
  }

  const stationLabel = live ? `Home · ${live.grid}` : 'No station';
  const dateLabel = now.toLocaleDateString('en-GB', { timeZone: 'UTC', weekday: 'short', day: 'numeric', month: 'short' });
  const utcLabel = now.toLocaleTimeString('en-GB', { timeZone: 'UTC', hour12: false });
  const localLabel = now.toLocaleTimeString('en-US', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZoneName: 'short' });
  const theirGrid = f.grid.trim() || prev?.fields.GRIDSQUARE || '';
  const dist = live && theirGrid ? path(live.grid, theirGrid) : undefined;
  const theirName = prev?.fields.NAME || f.name.trim();
  const theirQth = prev?.fields.QTH || f.qth.trim();
  const today = now.toISOString().slice(0, 10);
  const freqLabel = fmtFreq(String(mhz));
  const bigFreq = { fontSize: 52, fontWeight: 500, letterSpacing: '-0.03em', lineHeight: 1.05, color: 'var(--ink)', padding: 0, background: 'transparent' } as const;

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <Link to="/rigs" className="btn" aria-label={`Station rig ${live?.rig ?? 'not set'}, ${md}. Rig control is not connected yet`}>
          <span style={{ width: 8, height: 8, borderRadius: '50%', background: '#C7C7CC' }} />
          <span style={{ fontWeight: 600 }}>{live?.rig ?? 'No rig'}</span>
          <span style={muted}>{md} · manual</span>
          <Icon name="chevron" size={12} color="var(--muted)" width={2.4} />
        </Link>
        <Link to="/stations" className="btn"><Icon name="stations" size={14} color="var(--link)" width={2} />{stationLabel}</Link>
        <Link to="/stations" className="btn"><span style={muted}>Session</span>{live?.antenna ?? 'No antenna set'}<span style={{ color: 'var(--link)' }}>Edit</span></Link>
        <div style={{ flex: 1 }} />
        <div className="m" style={{ fontSize: 13, color: 'var(--muted)' }}>
          {dateLabel} · <span style={{ color: 'var(--ink)', fontWeight: 600 }}>{utcLabel} UTC</span> · {localLabel}
        </div>
      </header>

      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 560px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 18 }}>

          <section className="card" aria-label="Radio" style={{ padding: '18px 22px', display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div style={{ display: 'flex', alignItems: 'flex-end', gap: 14, flexWrap: 'wrap' }}>
              <div style={{ minWidth: 0 }}>
                <div className="lbl" style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  VFO A · {bnd ? band(bnd.adif).toUpperCase() : 'OUT OF BAND'} · {md}<Sample what="Rig control" />
                </div>
                {editing ? (
                  <input className="m" autoFocus aria-label="Frequency in MHz" value={freqText} onChange={(e) => setFreqText(e.target.value)}
                    onBlur={commitFreq} onKeyDown={(e) => { if (e.key === 'Enter') commitFreq(); if (e.key === 'Escape') setEditing(false); }}
                    style={{ ...bigFreq, width: '6em', maxWidth: '100%', border: 0, borderBottom: '2px solid var(--blue)', outline: 'none' }} />
                ) : (
                  <button type="button" className="m" title="Click to type a frequency" aria-label={`Frequency ${freqLabel} MHz, click to change`}
                    onClick={() => { setFreqText(mhz.toFixed(3)); setEditing(true); }}
                    style={{ ...bigFreq, border: 0, cursor: 'text', maxWidth: '100%' }}>
                    {freqLabel}
                  </button>
                )}
              </div>
              <div style={{ fontSize: 15, color: 'var(--muted)', paddingBottom: 8 }}>MHz</div>
              <div style={{ flex: 1 }} />
              <div style={{ display: 'grid', gridTemplateColumns: 'auto auto auto auto', gap: '4px 14px', fontSize: 12, paddingBottom: 8 }}>
                <span style={muted}>Power</span><span className="m">{RADIO.power}</span>
                <span style={muted}>SWR</span><span className="m">{RADIO.swr}</span>
                <span style={muted}>Filter</span><span className="m">{RADIO.filter}</span>
                <span style={muted}>AGC</span><span className="m">{RADIO.agc}</span>
              </div>
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
              <span className="lbl" style={{ width: 14 }}>S</span>
              <div style={{ flex: 1, display: 'flex', gap: 3 }} aria-hidden="true">
                {Array.from({ length: 20 }, (_, i) => <div key={i} style={{ flex: 1, height: 8, borderRadius: 2, background: i < RADIO.meter ? 'var(--blue)' : 'var(--line)' }} />)}
              </div>
              <span className="m" style={{ fontSize: 12, width: 44, textAlign: 'right' }}>{RADIO.s}</span>
            </div>
            <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
              <div className="seg" role="group" aria-label="Mode">
                {MODES.map((m) => <button key={m} type="button" className={m === md ? 'on' : ''} aria-pressed={m === md} onClick={() => pickMode(m)}>{m}</button>)}
              </div>
              <div className="seg" role="group" aria-label="Band">
                {BANDS.map((b) => <button key={b.label} type="button" className={b === bnd ? 'on' : ''} aria-pressed={b === bnd} onClick={() => pickBand(b.label)}>{b.label}</button>)}
              </div>
            </div>
          </section>

          <section className="card" aria-label="Log a contact" style={{ padding: '18px 22px', display: 'flex', gap: 20, flexWrap: 'wrap' }}>
            <form onSubmit={submit} style={{ flex: '1 1 380px', minWidth: 0, display: 'grid', gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 12 }}>
              <label style={{ gridColumn: 'span 2', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">CALLSIGN</span>
                <input className="inp m" autoComplete="off" spellCheck={false} value={f.call} onChange={set('call')} style={{ height: 42, fontSize: 20, fontWeight: 600 }} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">SENT</span>
                <input className="inp m" value={sent} onChange={(e) => setSent(e.target.value)} style={{ height: 42, fontSize: 16 }} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">RCVD</span>
                <input className="inp m" value={rcvd} onChange={(e) => setRcvd(e.target.value)} style={{ height: 42, fontSize: 16 }} /></label>
              <label style={{ gridColumn: 'span 2', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">NAME</span><input className="inp" value={f.name} onChange={set('name')} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">GRID</span><input className="inp m" value={f.grid} onChange={set('grid')} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">QTH</span><input className="inp" value={f.qth} onChange={set('qth')} /></label>
              <label style={{ gridColumn: 'span 4', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">NOTES</span><input className="inp" placeholder="Anything worth remembering" value={f.notes} onChange={set('notes')} /></label>
              <div style={{ gridColumn: 'span 4', display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                <span className="chip m">{freqLabel}</span>
                <span className="chip">{bnd ? band(bnd.adif) : 'Out of band'}</span>
                <span className="chip">{md === 'DATA' ? 'FT8' : md}</span>
                {live?.rig && <span className="chip">{live.rig}</span>}
                {live?.antenna && <span className="chip">{live.antenna}</span>}
                <span className="chip">{stationLabel}</span>
                <div style={{ flex: 1 }} />
                <button className="btn" type="button" onClick={() => { clear(); setNote(undefined); }}>Clear</button>
                <button className="btn bp" type="submit" disabled={busy || !f.call.trim()}>{busy ? 'Logging…' : 'Log QSO'}<span style={{ opacity: 0.75 }} aria-hidden="true">⏎</span></button>
              </div>
              {note && (
                <div role="status" className={note.ok ? 'chip ok' : 'chip bad'} style={{ gridColumn: 'span 4', height: 'auto', minHeight: 28, padding: '5px 10px', whiteSpace: 'normal', justifySelf: 'start' }}>{note.text}</div>
              )}
            </form>
            <div aria-live="polite" style={{ flex: '0 1 250px', minWidth: 0, background: 'var(--soft)', borderRadius: 12, padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 9 }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                <span className="lbl">QRZ LOOKUP</span>
                {lookCall.length >= 3 && worked.data && (worked.data.total > 0
                  ? <span className="chip ok">Worked {worked.data.total}×</span>
                  : <span className="chip info">New call</span>)}
              </div>
              {lookCall.length < 3 ? (
                <div style={{ fontSize: 13, color: 'var(--muted)' }}>Type a callsign to see what the log knows about it.</div>
              ) : (
                <>
                  <div style={{ fontSize: 17, fontWeight: 600 }}>{theirName || <span className="m">{lookCall}</span>}</div>
                  {theirQth && <div style={{ fontSize: 13, color: 'var(--ink2)', marginTop: -6 }}>{theirQth}</div>}
                  {(theirGrid || prev) && (
                    <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr', gap: '5px 12px', fontSize: 12 }}>
                      {theirGrid && <><span style={muted}>Grid</span><span className="m">{theirGrid}</span></>}
                      {dist && <><span style={muted}>Distance</span><span className="m">{dist.km.toLocaleString('en-US')} km</span></>}
                      {dist && <><span style={muted}>Bearing</span><span className="m">{dist.deg}° SP</span></>}
                      {prev && <><span style={muted}>Last</span><span>{band(prev.band)} {mode(prev)}</span></>}
                    </div>
                  )}
                  <div style={{ fontSize: 12, color: 'var(--muted)' }}>
                    {worked.error ? `Could not check the log: ${worked.error}` : !worked.data ? 'Checking the log…' : prev
                      ? <>Worked {worked.data.total === 1 ? 'once' : `${worked.data.total} times`}, last on <Link to={`/qso/${prev.id}`}>{date(prev.time)}</Link>.</>
                      : 'Never worked from any station.'}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--muted)' }}>QRZ is not connected yet: details come from your log and this form.</div>
                </>
              )}
            </div>
          </section>

          <section className="card" aria-label="Recent contacts" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', padding: '14px 16px 6px' }}><h2>Recent</h2><div style={{ flex: 1 }} /><Link to="/logbook" style={{ fontSize: 13, textDecoration: 'none' }}>Open logbook</Link></div>
            {recent.error ? <Failed error={recent.error} retry={recent.reload} /> : !recent.data ? <Loading /> : recent.data.rows.length === 0 ? (
              <div className="empty">{live ? 'Nothing logged from this station yet.' : 'No live station profile.'}</div>
            ) : (
              <div style={{ overflowX: 'auto' }}>
                <table>
                  <thead><tr><th>UTC</th><th>Call</th><th>Band</th><th>Mode</th><th>RST</th><th>Rig</th><th>Antenna</th><th>Power</th><th>LoTW</th></tr></thead>
                  <tbody>
                    {recent.data.rows.map((r) => {
                      const l = lotw(r);
                      return (
                        <tr key={r.id} className="click" onClick={() => go(`/qso/${r.id}`)}>
                          <td className="m">{date(r.time) === today ? utc(r.time) : <><span style={muted}>{date(r.time)}</span> {utc(r.time)}</>}</td>
                          <td className="m" style={{ fontWeight: 600 }}><a href={`/qso/${r.id}`} onClick={(e) => e.preventDefault()} style={{ color: 'var(--ink)', textDecoration: 'none' }}>{r.call}</a></td>
                          <td>{band(r.band)}</td><td>{mode(r)}</td><td className="m">{rst(r)}</td>
                          <td>{r.fields.MY_RIG ?? ''}</td><td>{r.fields.MY_ANTENNA ?? ''}</td>
                          <td className="m">{r.fields.TX_PWR ? `${Math.round(Number(r.fields.TX_PWR))} W` : ''}</td>
                          <td><span className={l.cls}>{l.label}</span></td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </div>

        <aside style={{ flex: '0 1 330px', minWidth: 280, display: 'flex', flexDirection: 'column', gap: 18 }}>
          <section className="card" aria-label="Spots" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 6, flexWrap: 'wrap' }}>
              <h2>Spots</h2><span className="chip">Needed only</span><Sample what="DX cluster spots" /><div style={{ flex: 1 }} />
              <Link to="/spots" style={{ fontSize: 13, textDecoration: 'none' }}>All</Link>
            </div>
            {SPOTS.map((s) => (
              <Link key={s.call} to="/spots" style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '7px 0', borderTop: '1px solid var(--line2)', textDecoration: 'none', color: 'var(--ink)' }}>
                <span className="m" style={{ fontSize: 12, width: 64 }}>{s.f}</span>
                <span className="m" style={{ fontSize: 13, fontWeight: 600, flex: 1 }}>{s.call}</span>
                <span style={{ fontSize: 12, color: 'var(--muted)' }}>{s.mode}</span>
                <span className={s.cls}>{s.tag}</span>
              </Link>
            ))}
          </section>

          <section className="card" aria-label="Conditions" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Conditions</h2><div style={{ flex: 1 }} /><Sample what="Propagation data" /></div>
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3,minmax(0,1fr))', gap: 8 }}>
              {([['SFI', CONDITIONS.sfi], ['A', CONDITIONS.a], ['K', CONDITIONS.k]] as const).map(([k, v]) => (
                <div key={k} style={{ background: 'var(--soft)', borderRadius: 10, padding: '8px 10px' }}><div className="lbl">{k}</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{v}</div></div>
              ))}
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: '6px 10px', fontSize: 12, alignItems: 'center' }}>
              <span className="lbl" /><span className="lbl">DAY</span><span className="lbl">NIGHT</span>
              {CONDITIONS.bands.map((b) => (
                <span key={b.b} style={{ display: 'contents' }}><span>{b.b}</span><span className={b.day[1]}>{b.day[0]}</span><span className={b.night[1]}>{b.night[0]}</span></span>
              ))}
            </div>
          </section>

          <section className="card" aria-label="Up next" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <h2>Up next</h2>
            {nextContest ? (() => {
              const s = new Date(nextContest.start!);
              const sameDay = s.toDateString() === now.toDateString();
              const tz = s.toLocaleTimeString('en-US', { timeZoneName: 'short' }).split(' ').pop();
              return (
                <Link to="/contest" style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)' }}>
                  <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 44, flex: '0 0 44px', paddingTop: 1 }}>
                    {sameDay ? s.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' }) : s.toLocaleDateString('en-US', { weekday: 'short' })}
                  </span>
                  <span style={{ fontSize: 13, minWidth: 0 }}><span style={{ fontWeight: 600 }}>{nextContest.title}</span><br />
                    <span style={muted}>Contest · starts {s.toLocaleString('en-GB', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })} {tz}</span></span>
                </Link>
              );
            })() : (
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>
                {contests.error ? 'Contest calendar unavailable.' : !contests.data ? 'Loading contests…' : 'No upcoming contests in the calendar.'}
              </div>
            )}
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, borderTop: '1px solid var(--line2)', paddingTop: 8 }}>
              <span className="lbl">PASSES AND NETS</span><div style={{ flex: 1 }} /><Sample what="Satellite passes and nets" />
            </div>
            {UP_NEXT.map((u) => (
              <Link key={u.title} to={u.to} style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)' }}>
                <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 44, flex: '0 0 44px', paddingTop: 1 }}>{u.t}</span>
                <span style={{ fontSize: 13 }}><span style={{ fontWeight: 600 }}>{u.title}</span><br /><span style={muted}>{u.sub}</span></span>
              </Link>
            ))}
          </section>
        </aside>
      </div>
    </>
  );
}
