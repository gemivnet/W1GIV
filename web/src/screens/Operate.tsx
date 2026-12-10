// Operate: the main station screen. REAL: header, Recent, log form, worked-before, lookup (/api/lookup), next net, spots (/api/spots), conditions
// (/api/solar), next contest and satellite pass. The radio panel is live through rigctld when the active rig answers, else set by hand.
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api, useLoad, type Qso } from '../api';
import { liveStation, useApp } from '../app';
import { Link, useRouter } from '../router';
import { Icon } from '../components/Icon';
import { Failed, Loading, useNarrow } from '../components/ui';
import { band, date, freq as fmtFreq, lotw, mode, rst, utc } from '../format';
import { BANDS, CHANNELS_60, MODES, bandTarget, type ModeKey } from '../bandplan';
import { parseMhz, rigsApi, setActiveRig, spotTune, useActiveRigState, fmtS, type RigState } from '../api/rigs';
import { spotsApi, spotFreq, usePoll, why } from '../api/spots';
import { solarApi, conditionCls, bandRange } from '../api/solar';
import { useNextPass } from '../api/sats';
import { localTime, lookupApi, lookupSources, qslLine } from '../api/lookup';
import { CallLink, qrzUrl } from '../components/CallLink';
import { RadioPart } from '../components/RadioGate';
import { nextFollowedNet } from '../api/nets';

const pad = (x: number) => String(x).padStart(2, '0');
const bandOf = (mhz: number) => BANDS.find((b) => mhz >= b.lo && mhz <= b.hi);
const defRst = (m: ModeKey) => (m === 'CW' ? '599' : m === 'DATA' ? '' : '59');
/** hamlib mode names to the panel's buttons, and back. */
const fromHamlib = (m?: string): ModeKey | undefined =>
  !m ? undefined : m === 'USB' || m === 'LSB' || m === 'AM' ? m : m.startsWith('CW') ? 'CW' : m.includes('FM') ? 'FM' : m.startsWith('PKT') || m.startsWith('RTTY') ? 'DATA' : undefined;
const toHamlib = (m: ModeKey) => (m === 'DATA' ? 'PKTUSB' : m);
/** S meter: dB over S9 to lit segments out of 20 (S1-S9 fill 12, +60 dB fills the rest). */
const segs = (db: number) => Math.max(0, Math.min(20, db <= 0 ? Math.round(((db + 54) / 54) * 12) : 12 + Math.round((db / 60) * 8)));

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

/** Data modes as ADIF writes them: mode, and submode where there is one. */
const DATA_ADIF: Record<string, [string, string?]> = { FT8: ['FT8'], FT4: ['MFSK', 'FT4'], RTTY: ['RTTY'], PSK31: ['PSK', 'PSK31'], JS8: ['MFSK', 'JS8'], OLIVIA: ['OLIVIA'], JT65: ['JT65'], MSK144: ['MSK144'], Q65: ['MFSK', 'Q65'] };
const EMPTY = { call: '', name: '', grid: '', qth: '', notes: '' };
const muted = { color: 'var(--muted)' };

export default function Operate() {
  const { stations, refresh } = useApp();
  const { go } = useRouter();
  const live = liveStation(stations);
  const now = useNow();
  const narrow = useNarrow();

  // Radio panel (sample until rig control): frequency in MHz, mode and band feed the log form.
  const [mhz, setMhz] = useState(14.205);
  const [md, setMd] = useState<ModeKey>('USB');
  const [editing, setEditing] = useState(false);
  const [freqText, setFreqText] = useState('');
  // Rig control: the active rig through rigctld on the shack Pi. When it answers, the radio is the source of truth.
  const rig = useLoad(() => rigsApi.active().catch(() => undefined), []);
  const rs = useActiveRigState();
  const online = rs?.status === 'online' && !rs.unreachable;
  /** Show what the radio has (after a change, or when the server refused one: never a frequency it does not have). */
  const follow = (st: RigState | undefined) => {
    if (!st || st.status !== 'online') return;
    if (st.freq) setMhz(Math.round(st.freq) / 1e6);
    const m = fromHamlib(st.mode);
    if (m) setMd(m);
  };
  const rsRef = useRef(rs);
  rsRef.current = rs;
  useEffect(() => { if (online) follow(rs); }, [online, rs?.freq, rs?.mode]);
  const [tuneErr, setTuneErr] = useState('');
  const [tuneNote, setTuneNote] = useState('');
  const tune = (v: { freq?: number; mode?: string }) => {
    if (!online) return;
    setActiveRig(v).then(
      (st) => { setTuneErr(''); setTuneNote(st.notice ?? ''); follow(st); },
      (e: Error) => { setTuneErr(e.message); setTuneNote(''); follow(rsRef.current); },
    );
  };
  const bnd = bandOf(mhz);

  // Log form
  const [f, setF] = useState(EMPTY);
  const auto = useRef<Partial<Record<'name' | 'grid' | 'qth', string>>>({});
  const [dataMode, setDataMode] = useState(() => localStorage.getItem('operate.dataMode') ?? 'FT8');
  const [sent, setSent] = useState(defRst('USB'));
  const [rcvd, setRcvd] = useState(defRst('USB'));
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; text: string }>();
  const set = (k: keyof typeof EMPTY) => (e: { target: { value: string } }) =>
    setF((cur) => {
      if (k !== 'call') return { ...cur, [k]: e.target.value };
      const call = e.target.value.toUpperCase().replace(/\s/g, '');
      const next = { ...cur, call };
      // what the lookup filled in for the old call goes; what was typed by hand stays
      if (call !== cur.call) for (const x of ['name', 'grid', 'qth'] as const) if (auto.current[x] !== undefined && cur[x] === auto.current[x]) next[x] = '';
      return next;
    });

  function pickMode(m: ModeKey) {
    // in a 60 m channel the dial moves with the mode: CW on the channel centre, voice and data 1.5 kHz below it
    const ch = bnd?.adif === '60M' ? [5.332, 5.348, 5.373, 5.405].find((c) => Math.abs(mhz - c) <= 0.0018) : undefined;
    if (ch !== undefined && (m === 'CW' || m === 'USB' || m === 'DATA')) { goTo(m === 'CW' ? ch : Math.round((ch - 0.0015) * 1e4) / 1e4, m); return; }
    if (sent === defRst(md)) setSent(defRst(m));
    if (rcvd === defRst(md)) setRcvd(defRst(m));
    setMd(m);
    tune({ mode: toHamlib(m) });
  }
  /** Go to a frequency in a mode together (one request, so the server checks the pair, e.g. for 60 m). */
  function goTo(mhzTo: number, m: ModeKey) {
    if (sent === defRst(md)) setSent(defRst(m));
    if (rcvd === defRst(md)) setRcvd(defRst(m));
    setMhz(mhzTo); setMd(m);
    tune({ freq: Math.round(mhzTo * 1e6), mode: toHamlib(m) });
  }
  function pickBand(label: string) {
    const b = BANDS.find((x) => x.label === label)!;
    if (bnd === b) return;
    // keep the kind of operating: CW stays CW, data goes to the FT8 dial, phone to the band's sideband
    const t = bandTarget(b, md);
    goTo(t.mhz, t.mode);
  }
  function commitFreq() {
    const v = parseMhz(freqText);
    if (v !== null) { setMhz(v); tune({ freq: Math.round(v * 1e6) }); }
    setEditing(false);
  }

  // Recent contacts from the live station
  const recent = useLoad(() => (live ? api.qsos({ station: live.id, limit: 6 }) : Promise.resolve({ rows: [] as Qso[], total: 0 })), [live?.id]);

  // Worked before: the typed call, across every station
  const [lookCall, setLookCall] = useState('');
  useEffect(() => { const t = setTimeout(() => setLookCall(f.call.trim()), 300); return () => clearTimeout(t); }, [f.call]);
  const worked = useLoad(() => (lookCall.length >= 3 ? api.qsos({ call: lookCall, limit: 5 }).then((r) => ({ ...r, for: lookCall })) : Promise.resolve(undefined)), [lookCall]);
  const prev = worked.data?.rows[0];
  // Callsign lookup: local FCC license data, then callook, QRZ when configured, cty for the entity
  const look = useLoad(() => (lookCall.length >= 3 ? lookupApi.lookup(lookCall).then((r) => ({ ...r, for: lookCall })) : Promise.resolve(undefined)), [lookCall]);
  // Fill name, grid and QTH from the lookup (or the last QSO with them) into empty fields; they stay editable
  useEffect(() => {
    // answers for an earlier spelling of the call (typed slowly) are someone else's
    const L = look.data?.found && look.data.for === lookCall ? look.data : undefined;
    const p = worked.data?.for === lookCall ? worked.data.rows[0] : undefined;
    if (!L && !p) return;
    const qth = L ? [L.city, L.state, L.state ? '' : L.country].filter(Boolean).join(', ') : '';
    setF((cur) => {
      if (cur.call.trim() !== lookCall) return cur;
      const next = {
        ...cur,
        name: cur.name || L?.name || p?.fields.NAME || '',
        grid: cur.grid || L?.grid || p?.fields.GRIDSQUARE || '',
        qth: cur.qth || qth || p?.fields.QTH || '',
      };
      for (const k of ['name', 'grid', 'qth'] as const) if (!cur[k] && next[k]) auto.current[k] = next[k];
      return next;
    });
  }, [look.data, worked.data, lookCall]);
  const net = usePoll(() => nextFollowedNet(), [], 300_000);

  // Live feeds: needed spots, solar conditions, the next satellite pass
  const spots = usePoll(() => spotsApi.list({ needed: true, limit: 6 }), [], 30_000);
  const solar = usePoll(() => solarApi.get(), [], 600_000);
  const pass = useNextPass({ minEl: 15, kinds: ['FM', 'Linear'] });

  // Up next: the next contest that has not started
  const contests = useLoad(() => api.contests());
  const nextContest = contests.data
    ?.filter((c) => c.major && c.start && Date.parse(c.start) > now.getTime())
    .sort((a, b) => Date.parse(a.start!) - Date.parse(b.start!))[0];

  /** A spot row: tune the radio to it when the radio answers, else open the Spots screen. */
  function pickSpot(s: { freq: number; mode: string }) {
    if (!online) { go('/spots'); return; }
    const t = spotTune(s.freq, s.mode);
    const m = fromHamlib(t.mode);
    if (m) goTo(t.freq / 1e6, m); else { setMhz(t.freq / 1e6); tune(t); }
  }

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
      MY_GRIDSQUARE: live.here?.grid ?? live.grid,
    };
    // A mobile station stamps where it is now on each QSO
    if (live.kind === 'mobile' && live.here?.state) rec.MY_STATE = live.here.state;
    if (live.kind === 'mobile' && live.here?.county) rec.MY_CNTY = live.here.state ? `${live.here.state},${live.here.county}` : live.here.county;
    if (bnd) rec.BAND = bnd.adif;
    if (md === 'LSB' || md === 'USB') { rec.MODE = 'SSB'; rec.SUBMODE = md; } else {
      const [m, sm] = md === 'DATA' ? DATA_ADIF[dataMode] ?? [dataMode] : [md];
      rec.MODE = m!; if (sm) rec.SUBMODE = sm;
    }
    const opt: Record<string, string | undefined> = {
      RST_SENT: sent, RST_RCVD: rcvd, NAME: f.name, GRIDSQUARE: f.grid, QTH: f.qth, COMMENT: f.notes, // the antenna is left to the server, which knows the one for this band
      MY_RIG: rig.data?.model || rig.data?.name || live.rig,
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

  const stationLabel = live ? `${live.name} · ${live.here?.grid ?? live.grid}` : 'No station';
  // UTC and the date are in the top bar; only local time here
  const localLabel = now.toLocaleTimeString('en-US', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZoneName: 'short' });
  const L = look.data?.found ? look.data : undefined;
  const theirGrid = f.grid.trim() || prev?.fields.GRIDSQUARE || L?.grid || '';
  const dist = live && theirGrid ? path(live.here?.grid ?? live.grid, theirGrid) : undefined;
  const theirName = f.name.trim() || L?.name || prev?.fields.NAME || '';
  const theirQth = f.qth.trim() || (L ? [L.city, L.state, L.state ? '' : L.country].filter(Boolean).join(', ') : '') || prev?.fields.QTH || '';
  const today = now.toISOString().slice(0, 10);
  const freqLabel = fmtFreq(String(mhz));
  const rigName = rig.data?.name ?? live?.rig ?? 'No rig';
  const unreachable = !!rs?.unreachable;
  const checking = !rs && !unreachable;
  const linkText = unreachable ? 'no server' : checking ? 'checking radio' : online ? 'connected' : rs?.status === 'offline' ? 'offline' : rs?.status === 'unconfigured' ? 'no Pi address' : 'manual';
  const linkNote = unreachable ? 'The station server is not answering, so the frequency shown is the last one known.'
    : checking ? 'Checking the radio.'
    : online ? 'Live from the radio. Band, mode and frequency changes tune it.'
    : rs?.status === 'offline' ? 'Radio offline. Check that it is on.'
    : rs?.status === 'unconfigured' ? 'Set the Pi address on the Rigs page to control this radio. Set by hand for now.'
    : rs?.status === 'none' ? 'No active rig. Set by hand.' : 'Manual rig. Set by hand.';
  // Power only when some recent QSO has it, and never on a phone (the LoTW chip must stay in view).
  const showPwr = !narrow && !!recent.data?.rows.some((r) => r.fields.TX_PWR);
  const bigFreq = { fontSize: 52, fontWeight: 500, letterSpacing: '-0.03em', lineHeight: 1.05, color: 'var(--ink)', padding: 0, background: 'transparent' } as const;

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <Link to="/rigs" className="btn" aria-label={`Rig ${rigName}, ${md}, ${linkText}`}>
          <span style={{ width: 8, height: 8, borderRadius: '50%', background: online ? 'var(--green, #34C759)' : '#C7C7CC' }} />
          <span style={{ fontWeight: 600 }}>{rigName}</span>
          <span style={muted}>{md} · {linkText}</span>
          <Icon name="chevron" size={12} color="var(--muted)" width={2.4} />
        </Link>
        <Link to="/stations" className="btn"><Icon name="stations" size={14} color="var(--link)" width={2} />{stationLabel}</Link>
        <Link to="/stations" className="btn"><span style={muted}>Session</span>{live?.antenna ?? 'No antenna set'}<span style={{ color: 'var(--link)' }}>Edit</span></Link>
        <div style={{ flex: 1 }} />
        <div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{localLabel}</div>
      </header>
      {unreachable && <div role="alert" className="chip bad" style={{ height: 'auto', padding: '8px 12px', whiteSpace: 'normal' }}>The station server is not answering. The radio panel shows the last reading; it reconnects on its own.</div>}

      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 560px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 18 }}>

          <section className="card" aria-label="Radio" style={{ padding: '18px 22px' }}><RadioPart style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div style={{ display: 'flex', alignItems: 'flex-end', gap: 14, flexWrap: 'wrap' }}>
              <div style={{ minWidth: 0 }}>
                <div className="lbl" style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  VFO A · {bnd ? band(bnd.adif).toUpperCase() : 'OUT OF BAND'} · {md}
                </div>
                {editing ? (
                  <input className="m" autoFocus aria-label="Frequency in MHz" value={freqText} onChange={(e) => setFreqText(e.target.value)}
                    onBlur={commitFreq} onKeyDown={(e) => { if (e.key === 'Enter') commitFreq(); if (e.key === 'Escape') setEditing(false); }}
                    style={{ ...bigFreq, width: '6em', maxWidth: '100%', border: 0, borderBottom: '2px solid var(--blue)', outline: 'none' }} />
                ) : (
                  <button type="button" className="m" title="Click to type a frequency" aria-label={`Frequency ${freqLabel} MHz, click to change`}
                    onClick={() => { setFreqText(mhz.toFixed(3)); setEditing(true); }}
                    style={{ ...bigFreq, ...(unreachable || checking ? { color: 'var(--muted)' } : {}), border: 0, cursor: 'text', maxWidth: '100%' }}>
                    {freqLabel}
                  </button>
                )}
              </div>
              <div style={{ fontSize: 15, color: 'var(--muted)', paddingBottom: 8 }}>MHz</div>
              <div style={{ flex: 1 }} />
              <div style={{ display: 'grid', gridTemplateColumns: 'auto auto auto auto', gap: '4px 14px', fontSize: 12, paddingBottom: 8 }}>
                <span style={muted}>Power</span><span className="m">{online && rs!.power != null ? `${+rs!.power.toFixed(1)} W` : rig.data?.preset.power ? `${rig.data.preset.power} W` : '?'}</span>
                <span style={muted}>Filter</span><span className="m">{online && rs!.passband ? `${(rs!.passband / 1000).toFixed(1)} kHz` : '?'}</span>
                <span style={muted}>PTT</span><span className="m" style={online && rs!.ptt ? { color: '#C8102E', fontWeight: 700 } : undefined}>{online ? (rs!.ptt ? 'TX' : 'RX') : '?'}</span>
                {/* the meters only mean something while transmitting */}
                {online && rs!.ptt ? <>
                  <span style={muted}>SWR</span><span className="m">{rs!.swr != null ? rs!.swr.toFixed(1) : '?'}</span>
                  <span style={muted}>Out</span><span className="m">{rs!.fwd != null ? `${rs!.fwd} W` : '?'}</span>
                  <span style={muted}>ALC</span><span className="m">{rs!.alc != null ? `${Math.round(rs!.alc * 100)}%` : '?'}</span>
                </> : null}
              </div>
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
              <span className="lbl" style={{ width: 14 }}>S</span>
              <div style={{ flex: 1, display: 'flex', gap: 3 }} aria-hidden="true">
                {Array.from({ length: 20 }, (_, i) => <div key={i} style={{ flex: 1, height: 8, borderRadius: 2, background: online && rs!.strength != null && i < segs(rs!.strength) ? 'var(--blue)' : 'var(--line)' }} />)}
              </div>
              <span className="m" style={{ fontSize: 12, width: 44, textAlign: 'right' }}>{online && rs!.strength != null ? fmtS(rs!.strength) : ''}</span>
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>
              {linkNote}
              {!online && !unreachable && rs?.error && <details style={{ display: 'inline-block', marginLeft: 8 }}><summary style={{ cursor: 'pointer' }}>Details</summary>{rs.error}</details>}
            </div>
            {tuneErr && <div role="alert" style={{ fontSize: 12, color: '#9A3D00', marginTop: -6 }}>Not tuned: {tuneErr}</div>}
            {tuneNote && !tuneErr && <div role="status" style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>{tuneNote}</div>}
            <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
              <div className="seg" role="group" aria-label="Mode">
                {MODES.map((m) => <button key={m} type="button" className={m === md ? 'on' : ''} aria-pressed={m === md} onClick={() => pickMode(m)}>{m}</button>)}
              </div>
              <div className="seg" role="group" aria-label="Band">
                {BANDS.map((b) => <button key={b.label} type="button" className={b === bnd ? 'on' : ''} aria-pressed={b === bnd} onClick={() => pickBand(b.label)}>{b.label}</button>)}
              </div>
              {bnd?.adif === '60M' && (
                // US 60 m: only these places; each sets the dial and the mode together
                <div className="seg" role="group" aria-label="60 m channels">
                  {CHANNELS_60.map((c) => { const on = Math.abs(mhz - c.mhz) < 0.0001 && md === c.mode; return <button key={c.label} type="button" className={on ? 'on' : ''} aria-pressed={on} onClick={() => goTo(c.mhz, c.mode)}>{c.label}</button>; })}
                </div>
              )}
            </div>
          </RadioPart></section>

          <section className="card" aria-label="Log a contact" style={{ padding: '18px 22px', display: 'flex', gap: 20, flexWrap: 'wrap' }}>
            <form onSubmit={submit} style={{ flex: '1 1 380px', minWidth: 0, display: 'grid', gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 12, alignItems: 'start' }}>
              <label style={{ gridColumn: 'span 2', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="lbl">CALLSIGN</span>
                <input className="inp m" autoFocus autoComplete="off" spellCheck={false} value={f.call} onChange={set('call')} style={{ height: 42, fontSize: 20, fontWeight: 600 }} /></label>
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
                {md === 'DATA'
                  ? <select className="inp" aria-label="Data mode" value={dataMode} onChange={(e) => { setDataMode(e.target.value); localStorage.setItem('operate.dataMode', e.target.value); }} style={{ height: 26, width: 'auto', fontSize: 12, padding: '0 6px' }}>
                      {Object.keys(DATA_ADIF).map((m) => <option key={m}>{m}</option>)}
                    </select>
                  : <span className="chip">{md}</span>}
                <span className="chip">{rigName}</span>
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
                <span className="lbl">LOOKUP</span>
                {lookCall.length >= 3 && worked.data && (worked.data.total > 0
                  ? <span className="chip ok">Worked {worked.data.total}×</span>
                  : <span className="chip info">New call</span>)}
              </div>
              {lookCall.length < 3 ? (
                <div style={{ fontSize: 13, color: 'var(--muted)' }}>Type a callsign to see what the log knows about it.</div>
              ) : (
                <>
                  <div style={{ display: 'flex', gap: 10, alignItems: 'center', minWidth: 0 }}>
                    {L?.photo && (
                      <a href={L.photo} target="_blank" rel="noreferrer" title="QRZ photo, full size" style={{ flex: 'none' }}>
                        <img src={L.photo} alt={`${lookCall} on QRZ`} referrerPolicy="no-referrer" loading="lazy"
                          style={{ width: 48, height: 48, objectFit: 'cover', borderRadius: 8, border: '1px solid var(--line2)', display: 'block', background: 'var(--line2)' }} />
                      </a>
                    )}
                    <div style={{ minWidth: 0, display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <div style={{ fontSize: 17, fontWeight: 600, overflowWrap: 'anywhere' }}>{theirName || <CallLink call={lookCall} />}</div>
                      {theirName && <CallLink call={lookCall} style={{ fontSize: 13, color: 'var(--link)' }} />}
                    </div>
                  </div>
                  {theirQth && <div style={{ fontSize: 13, color: 'var(--ink2)', marginTop: -4 }}>{theirQth}</div>}
                  {(theirGrid || prev || L) && (
                    <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr', gap: '5px 12px', fontSize: 12 }}>
                      {L?.licenseClass && <><span style={muted}>License</span><span>{L.licenseClass}{L.licenseStatus && L.licenseStatus !== 'Active' ? ` · ${L.licenseStatus}` : ''}</span></>}
                      {L?.entity && <><span style={muted}>Entity</span><span>{L.entity}{L.cqz ? ` · CQ ${L.cqz}` : ''}</span></>}
                      {theirGrid && <><span style={muted}>Grid</span><span className="m">{theirGrid}</span></>}
                      {dist && <><span style={muted}>Distance</span><span className="m">{dist.km.toLocaleString('en-US')} km</span></>}
                      {dist && <><span style={muted}>Bearing</span><span className="m">{dist.deg}° SP</span></>}
                      {prev && <><span style={muted}>Last</span><span>{band(prev.band)} {mode(prev)}</span></>}
                      {L?.iota && <><span style={muted}>IOTA</span><span className="m">{L.iota}</span></>}
                      {L?.utcOffset !== undefined && <><span style={muted}>Local</span><span className="m">{localTime(L.utcOffset, now)}</span></>}
                    </div>
                  )}
                  {L && qslLine(L.qsl) && (
                    <div style={{ fontSize: 12 }}><span style={muted}>QSL: </span><span style={{ color: L.qsl.paper === false ? '#9A3D00' : 'var(--ink)' }}>{qslLine(L.qsl)}</span></div>
                  )}
                  {L?.address && (
                    <div aria-label="Mailing address" style={{ fontSize: 12, lineHeight: 1.4, color: 'var(--ink2)' }}>
                      {L.address.lines.map((line, i) => <div key={i} style={i === 0 && L.attn ? { color: 'var(--muted)' } : undefined}>{line}</div>)}
                    </div>
                  )}
                  {(L?.email || L?.web) && (
                    <div style={{ fontSize: 12, display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0 }}>
                      {L.email && <a href={`mailto:${L.email}`} style={{ overflowWrap: 'anywhere' }}>{L.email}</a>}
                      {L.web && <a href={L.web} target="_blank" rel="noreferrer" style={{ overflowWrap: 'anywhere' }}>{L.web.replace(/^https?:\/\//, '').replace(/\/$/, '')}</a>}
                    </div>
                  )}
                  <div style={{ fontSize: 12, color: 'var(--muted)' }}>
                    {worked.error ? `Could not check the log: ${worked.error}` : !worked.data ? 'Checking the log…' : prev
                      ? <>Worked {worked.data.total === 1 ? 'once' : `${worked.data.total} times`}, last on <Link to={`/qso/${prev.id}`}>{date(prev.time)}</Link>.</>
                      : 'Never worked from any station.'}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--muted)' }}>
                    {look.error ? 'Lookup unavailable.' : !look.data ? 'Looking up…' : look.data.found ? `From ${lookupSources(look.data)}.` : 'No license record found.'}
                    {' '}<a href={look.data?.qrzUrl ?? qrzUrl(lookCall)} target="_blank" rel="noreferrer">Open on QRZ</a>
                  </div>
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
                <style>{'@media (max-width: 820px) { .op-recent th, .op-recent td { padding: 8px 6px; } }'}</style>
                <table className="op-recent">
                  <thead><tr>{!narrow && <th>UTC</th>}<th>Call</th><th>Band</th><th>Mode</th><th>RST</th>{!narrow && <><th>Rig</th><th>Antenna</th></>}{showPwr && <th>Power</th>}<th>LoTW</th></tr></thead>
                  <tbody>
                    {recent.data.rows.map((r) => {
                      const l = lotw(r);
                      return (
                        <tr key={r.id} className="click" onClick={() => go(`/qso/${r.id}`)}>
                          {!narrow && <td className="m">{date(r.time) === today ? utc(r.time) : <><span style={muted}>{date(r.time)}</span> {utc(r.time)}</>}</td>}
                          <td style={{ color: 'var(--ink)' }}><CallLink call={r.call} /></td>
                          <td>{band(r.band)}</td><td>{mode(r)}</td><td className="m">{rst(r)}</td>
                          {!narrow && <><td>{r.fields.MY_RIG ?? ''}</td><td>{r.fields.MY_ANTENNA ?? ''}</td></>}
                          {showPwr && <td className="m">{r.fields.TX_PWR ? `${Math.round(Number(r.fields.TX_PWR))} W` : ''}</td>}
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

        <aside style={{ flex: narrow ? '1 1 330px' : '0 1 330px', minWidth: 'min(280px, 100%)', display: 'flex', flexDirection: 'column', gap: 18 }}>
          <section className="card" aria-label="Spots" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 6, flexWrap: 'wrap' }}>
              <h2>Spots</h2><span className="chip">Needed only</span><div style={{ flex: 1 }} />
              <Link to="/spots" style={{ fontSize: 13, textDecoration: 'none' }}>All</Link>
            </div>
            {spots.error ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Spot feed unavailable.</div>
              : !spots.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Loading spots…</div>
              : spots.data.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>No needed spots right now.</div>
              : spots.data.map((s) => {
                const w = why(s);
                return (
                  // A row, not a link: the call inside is its own link to QRZ. Online the row tunes, else it opens Spots.
                  <div key={`${s.source}-${s.call}-${s.band}`} role="button" tabIndex={0} className="click" title={online ? `Tune to ${s.call}` : s.comment || s.parkName || ''}
                    onClick={() => pickSpot(s)} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); pickSpot(s); } }}
                    style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '7px 0', borderTop: '1px solid var(--line2)', color: 'var(--ink)', cursor: 'pointer' }}>
                    <span className="m" style={{ fontSize: 12, width: 84, flex: 'none' }}>{spotFreq(s.freq)}</span>
                    <span style={{ fontSize: 13, flex: 1, minWidth: 0 }}><CallLink call={s.call} /></span>
                    <span style={{ fontSize: 12, color: 'var(--muted)' }}>{s.mode}</span>
                    <span className={w.cls}>{w.label}</span>
                  </div>
                );
              })}
          </section>

          <section className="card" aria-label="Conditions" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Conditions</h2><div style={{ flex: 1 }} />
              {solar.data && <span style={{ fontSize: 11, color: 'var(--muted)' }}>N0NBH · {solar.data.updatedText}</span>}</div>
            {!solar.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>{solar.error ? 'No solar data yet.' : 'Loading…'}</div> : (
              <>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3,minmax(0,1fr))', gap: 8 }}>
                  {([['SFI', solar.data.sfi], ['A', solar.data.a], ['K', solar.data.k]] as const).map(([k, v]) => (
                    <div key={k} style={{ background: 'var(--soft)', borderRadius: 10, padding: '8px 10px' }}><div className="lbl">{k}</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{v ?? '?'}</div></div>
                  ))}
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: '6px 10px', fontSize: 12, alignItems: 'center' }}>
                  <span className="lbl" /><span className="lbl">DAY</span><span className="lbl">NIGHT</span>
                  {solar.data.bands.map((b) => (
                    <span key={b.band} style={{ display: 'contents' }}><span>{bandRange(b.band)}</span><span className={conditionCls(b.day)}>{b.day ?? '?'}</span><span className={conditionCls(b.night)}>{b.night ?? '?'}</span></span>
                  ))}
                </div>
              </>
            )}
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
            {pass.data && (() => {
              const a = new Date(pass.data.aos);
              const on = a.getTime() <= now.getTime();
              return (
                <Link to="/satellites" style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)', borderTop: '1px solid var(--line2)', paddingTop: 8 }}>
                  <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 44, flex: '0 0 44px', paddingTop: 1 }}>{on ? 'now' : a.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })}</span>
                  <span style={{ fontSize: 13 }}><span style={{ fontWeight: 600 }}>{pass.data.sat} pass</span><br /><span style={muted}>Max {Math.round(pass.data.maxEl)}° · {pass.data.mode || pass.data.kind}</span></span>
                </Link>
              );
            })()}
            {net.data?.start && (() => {
              const st = new Date(net.data.start!);
              const sameDay = st.toDateString() === now.toDateString();
              return (
                <Link to="/nets" style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)', borderTop: '1px solid var(--line2)', paddingTop: 8 }}>
                  <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 44, flex: '0 0 44px', paddingTop: 1 }}>{sameDay ? net.data!.time : st.toLocaleDateString('en-US', { weekday: 'short' })}</span>
                  <span style={{ fontSize: 13 }}><span style={{ fontWeight: 600 }}>{net.data!.title}</span><br /><span style={muted}>{[net.data!.time + ' local', net.data!.freq, net.data!.mode].filter(Boolean).join(' · ')}</span></span>
                </Link>
              );
            })()}
          </section>
        </aside>
      </div>
    </>
  );
}
