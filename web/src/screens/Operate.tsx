// Operate: the main station screen. REAL: header, Recent, log form (now or another time), worked-before, lookup (/api/lookup), next net, spots (/api/spots), conditions
// (/api/solar), next contest and satellite pass. The radio panel is live through rigctld when the active rig answers, else set by hand.
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api, useLoad, type ApiError, type EntryCheck, type Qso } from '../api';
import { liveStation, useApp } from '../app';
import { noSpottingHelp } from '../components/spots/contestGuard';
import { Link, useRouter } from '../router';
import { Icon } from '../components/Icon';
import { Failed, Loading, Seg, useNarrow } from '../components/ui';
import { date, freq as fmtFreq, lotw, mode, rst, utc } from '../format';
import { BANDS, CHANNELS_60, MODES, bandTarget, type ModeKey } from '../bandplan';
import { parseMhz, rigsApi, setActiveRig, useActiveRigState, fmtS, type RigState } from '../api/rigs';
import { spotsApi, spotFreq, usePoll, why } from '../api/spots';
import { solarApi, conditionCls, bandRange } from '../api/solar';
import { useNextPass } from '../api/sats';
import { localTime, lookupApi, lookupSources, qslLine } from '../api/lookup';
import { CallLink, qrzUrl } from '../components/CallLink';
import { StatusIcon } from '../components/StatusIcon';
import { RadioPart } from '../components/RadioGate';
import { nextFollowedNet } from '../api/nets';
import { gridToLatLon, miles, pathTo } from '../geo';
import { AddQso } from '../components/log/AddQso';
import { useDraft } from '../components/log/draft';
import { bandName as band } from '../components/log/list';
import { Duplicates } from '../components/log/Duplicates';
import { MineFields } from '../components/log/fields';
import { fromHamlib, targetFrom, targetOf, type Target } from '../components/log/target';

const bandOf = (mhz: number) => BANDS.find((b) => mhz >= b.lo && mhz <= b.hi);
const defRst = (m: ModeKey) => (m === 'CW' ? '599' : m === 'DATA' ? '' : '59');
/** The panel's buttons as hamlib mode names. */
const toHamlib = (m: ModeKey) => (m === 'DATA' ? 'PKTUSB' : m);
/** S meter: dB over S9 to lit segments out of 20 (S1-S9 fill 12, +60 dB fills the rest). */
const segs = (db: number) => Math.max(0, Math.min(20, db <= 0 ? Math.round(((db + 54) / 54) * 12) : 12 + Math.round((db / 60) * 8)));

/** Distance and short-path bearing between two locators. */
function path(from: string, to: string) {
  const a = gridToLatLon(from), b = gridToLatLon(to);
  return a && b ? pathTo(a, b) : undefined;
}

function useNow() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => { const t = setInterval(() => setNow(new Date()), 1000); return () => clearInterval(t); }, []);
  return now;
}

/** Data modes to log; the server files each under its ADIF mode and submode. */
const DATA_MODES = ['FT8', 'FT4', 'RTTY', 'PSK31', 'JS8', 'OLIVIA', 'JT65', 'MSK144', 'Q65'];
const EMPTY = { call: '', name: '', grid: '', qth: '', notes: '' };
const muted = { color: 'var(--muted)' };

export default function Operate() {
  const { stations, refresh } = useApp();
  const { go, path: here, replace } = useRouter();
  const live = liveStation(stations);
  const now = useNow();
  const narrow = useNarrow();

  // Radio panel: frequency in MHz, mode and band feed the log form. `known`: the radio or the operator set it (the
  // number the page starts with is neither, and must not end up in the log). What the radio said counts only while
  // it answers: once it is off, its last frequency is not where the next contact was made.
  const [known, setKnown] = useState<false | 'radio' | 'hand'>(false);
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
    if (st.freq) { setMhz(Math.round(st.freq) / 1e6); setKnown('radio'); }
    const m = fromHamlib(st.mode);
    if (m) setMd(m);
  };
  const rsRef = useRef(rs);
  rsRef.current = rs;
  useEffect(() => { if (online) follow(rs); else setKnown((k) => (k === 'radio' ? false : k)); }, [online, rs?.freq, rs?.mode]);
  const byHand = online ? 'radio' : 'hand';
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
  const [f, setF] = useDraft('operate.form', () => EMPTY);
  // which fields the lookup filled in: kept with the form, or a kept form's old name and grid stay when the call changes
  const [autoKept, keepAuto] = useDraft<Partial<Record<'name' | 'grid' | 'qth', string>>>('operate.auto', () => ({}));
  const auto = useRef(autoKept);
  useEffect(() => { if (JSON.stringify(auto.current) !== JSON.stringify(autoKept)) keepAuto({ ...auto.current }); });
  const [dataMode, setDataMode] = useState(() => localStorage.getItem('operate.dataMode') ?? 'FT8');
  const [sent, setSent] = useDraft<string>('operate.sent', () => defRst('USB'));
  const [rcvd, setRcvd] = useDraft<string>('operate.rcvd', () => defRst('USB'));
  // with no call typed there is no report to keep
  useEffect(() => { if (!f.call) { setSent(defRst('USB')); setRcvd(defRst('USB')); } }, []);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; text: string; id?: number }>();
  const [mhzText, setMhzText] = useState<string>();
  const [when, setWhen] = useDraft<'now' | 'past'>('operate.when', () => 'now');
  // rig, power and antenna for QSOs logged now; they stay for the next one
  const [mine, setMine] = useDraft('operate.mine', () => ({ rig: '', power: '', antenna: '' }));
  const [mineOpen, setMineOpen] = useState(false);
  // A QSO made on another radio (a tube rig) than the one the computer reads: that one's frequency and mode are typed
  const otherRig = online && !!mine.rig && mine.rig !== (rig.data?.model || rig.data?.name);
  const [hand, setHand] = useState<{ mhz: number | null; md: ModeKey }>({ mhz: null, md: 'USB' });
  const logMhz = otherRig ? hand.mhz : known ? mhz : null;
  const logMd = otherRig ? hand.md : md;
  const logBand = logMhz === null ? undefined : bandOf(logMhz);
  // the usual report follows the mode, however it changed (the radio's own knob too), until one is typed
  const reported = useRef(logMd);
  useEffect(() => {
    const was = defRst(reported.current), is = defRst(logMd);
    reported.current = logMd;
    if (was !== is) { setSent((x) => (x === was ? is : x)); setRcvd((x) => (x === was ? is : x)); }
  }, [logMd]);
  const [pastOpen, setPastOpen] = useState(when === 'past'); // opened once: it keeps what was typed when switched away
  const [pastCall, setPastCall] = useState('');
  // "Work this station", from another page or a spot: the call goes in the form, the frequency waits for its button
  const [wanted, setTarget] = useDraft<(NonNullable<Target['tune']> & { call?: string }) | undefined>('operate.target', () => undefined);
  // a frequency belongs to the station it was for: another call in the form has nothing to do with it
  const target = wanted && (!wanted.call || wanted.call === f.call.trim()) ? wanted : undefined;
  const [aside, setAside] = useDraft<{ f: typeof EMPTY; sent: string; rcvd: string } | undefined>('operate.aside', () => undefined);
  /** Something in the form was typed, not filled in from a spot. */
  const typed = useRef(!!f.call || !!f.notes);
  // a form left half filled in is for a contact going on now: after ten minutes it is set aside, not under Enter
  const [touched, setTouched] = useDraft<number>('operate.at', () => Date.now());
  useEffect(() => { if (f.call && Date.now() - touched > 600_000) { setAside({ f, sent, rcvd }); setF(EMPTY); auto.current = {}; typed.current = false; } }, []);
  useEffect(() => { setTouched(Date.now()); }, [f]);
  const set = (k: keyof typeof EMPTY) => (e: { target: { value: string } }) => {
    typed.current = true;
    setF((cur) => {
      if (k !== 'call') return { ...cur, [k]: e.target.value };
      const call = e.target.value.toUpperCase().replace(/\s/g, '');
      const next = { ...cur, call };
      // what the lookup filled in for the old call goes; what was typed by hand stays
      if (call !== cur.call) for (const x of ['name', 'grid', 'qth'] as const) if (auto.current[x] !== undefined && cur[x] === auto.current[x]) next[x] = '';
      return next;
    });
  };

  function pickMode(m: ModeKey) {
    // in a 60 m channel the dial moves with the mode: CW on the channel center, voice and data 1.5 kHz below it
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
    setMhz(mhzTo); setMd(m); setKnown(byHand);
    tune({ freq: Math.round(mhzTo * 1e6), mode: toHamlib(m) });
  }
  function pickBand(label: string) {
    const b = BANDS.find((x) => x.label === label)!;
    if (bnd === b && known) return;
    // keep the kind of operating: CW stays CW, data goes to the FT8 dial, phone to the band's sideband
    const t = bandTarget(b, md);
    goTo(t.mhz, t.mode);
  }
  function commitFreq() {
    const v = parseMhz(freqText);
    if (v !== null) { setMhz(v); setKnown(byHand); tune({ freq: Math.round(v * 1e6) }); }
    setEditing(false);
  }

  // Recent contacts from the live station
  const recent = useLoad(() => (live ? api.qsos({ station: live.id, limit: 6 }) : Promise.resolve({ rows: [] as Qso[], total: 0 })), [live?.id]);

  // Worked before: the typed call, across every station
  const [lookCall, setLookCall] = useState('');
  const callNow = when === 'now' ? f.call : pastCall;
  useEffect(() => { const t = setTimeout(() => setLookCall(callNow.trim()), 300); return () => clearTimeout(t); }, [callNow]);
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
  const spots = usePoll(async () => ((await noSpottingHelp()) ? null : spotsApi.list({ needed: true, limit: 6 })), [], 30_000);
  const solar = usePoll(() => solarApi.get(), [], 600_000);
  const pass = useNextPass({ minEl: 15, kinds: ['FM', 'Linear'] });

  // Up next: the next contest that has not started
  const contests = useLoad(() => api.contests());
  const nextContest = contests.data
    ?.filter((c) => c.major && c.start && Date.parse(c.start) > now.getTime())
    .sort((a, b) => Date.parse(a.start!) - Date.parse(b.start!))[0];

  /** Put a station in the log form. A contact being typed by hand for someone else is set aside, never lost. */
  function fill(t: Target) {
    setWhen('now'); setNote(undefined);
    if (t.data && DATA_MODES.includes(t.data)) setDataMode(t.data);
    if (!t.call || t.call === f.call) return;
    if (typed.current && f.call) setAside({ f, sent, rcvd });
    typed.current = false;
    auto.current = t.grid ? { grid: t.grid } : {};
    setF({ ...EMPTY, call: t.call, grid: t.grid });
  }
  useEffect(() => {
    const t = targetFrom(here.split('?')[1] ?? '');
    if (!t) return;
    fill(t); setTarget(t.tune && { ...t.tune, call: t.call || undefined });
    replace('/');
  }, [here]);
  function tuneTo(t: NonNullable<Target['tune']>) {
    if (t.mode) { goTo(t.mhz, t.mode); return; }
    setMhz(t.mhz); setKnown(byHand); tune({ freq: Math.round(t.mhz * 1e6) });
  }
  // without a radio to tune there is nothing to press: the frequency goes into the form
  const offAir = !!rs && !rs.unreachable && rs.status !== 'online';
  useEffect(() => { if (target && offAir) { tuneTo(target); setTarget(undefined); } }, [target, offAir]);
  const tuned = !!target && Math.abs(mhz - target.mhz) < 0.00005 && (!target.mode || target.mode === md);
  // tuned there once: where the radio goes from then on is the operator's business
  useEffect(() => { if (tuned && online) setTarget(undefined); }, [tuned, online]);

  // The radio is somewhere else than the link said: which of the two to log is not for Enter to guess
  const apart = !!target && !otherRig && logMhz !== null && (Math.abs(mhz - target.mhz) > 0.003 || (!!target.mode && target.mode !== md));

  /** A spot row: fill the log form, and tune the radio when it answers. */
  function pickSpot(s: { call: string; freq: number; mode: string }) {
    const t = targetOf(s.call, s.freq, s.mode);
    fill(t); setTarget(undefined);
    if (t.tune) tuneTo(t.tune);
  }

  function clear() { typed.current = false; setF(EMPTY); setSent(defRst(md)); setRcvd(defRst(md)); }

  // What logging this now would do, from the server: the station by its own date rules, and a likely duplicate
  const modeName = logMd === 'DATA' ? dataMode : logMd;
  const entry = {
    call: f.call.trim(), when: 'now', freq: logMhz?.toFixed(6), mode: modeName, rstSent: sent, rstRcvd: rcvd, name: f.name, grid: f.grid, qth: f.qth,
    comment: f.notes, power: mine.power, rig: mine.rig || rig.data?.model || rig.data?.name, antenna: mine.antenna, // no antenna: the server knows the one for this band
  };
  const [check, setCheck] = useState<EntryCheck>();
  const checkKey = JSON.stringify([lookCall, logMhz === null ? '' : logBand?.label ?? 'out', modeName, stations.length, mine.rig]);
  useEffect(() => {
    if (when !== 'now') return;
    let on = true;
    api.checkEntry({ ...entry, call: lookCall }).then((c) => { if (on) setCheck({ ...c, duplicates: lookCall.length >= 3 ? c.duplicates : [] }); }, () => { if (on) setCheck(undefined); });
    return () => { on = false; };
  }, [checkKey, when]);
  const dup = check && f.call.trim() && check.rec.CALL === f.call.trim() ? check.duplicates : [];

  async function submit(e: FormEvent | null, duplicateOk = false) {
    e?.preventDefault();
    if (!f.call.trim() || busy) return;
    if (logMhz === null) { setNote({ ok: false, text: 'Not logged: give the frequency first, since the radio does not say.' }); return; }
    if (apart) { setNote({ ok: false, text: `Not logged: ${f.call.trim()} was to be worked on ${target!.label}, and the radio is on ${fmtFreq(String(mhz))} ${md}. Tune there, or dismiss that frequency to log where the radio is.` }); return; }
    setBusy(true); setNote(undefined);
    try {
      // the server stamps the time and the station; `station` is the one on screen, so it can refuse a surprise
      const r = await api.addEntry({ ...entry, station: check?.station?.id, duplicateOk });
      setNote({ ok: true, id: r.id, text: `Logged ${r.qso.call} at ${utc(r.qso.time)} UTC, ${band(r.qso.band)} ${mode(r.qso)}, to ${r.station?.name ?? r.qso.station}.` });
      clear(); setTarget(undefined);
      recent.reload();
      refresh();
    } catch (err) {
      const b = (err as ApiError).body as (EntryCheck & { duplicate?: boolean }) | undefined;
      if (b?.rec) setCheck(b);
      if (!b?.duplicate) setNote({ ok: false, text: `Not logged: ${(err as Error).message}` });
    } finally { setBusy(false); }
  }

  const stationLabel = live ? `${live.name} · ${live.here?.grid ?? live.grid}` : 'No station';
  // where this QSO really goes: the server decides by its own local day
  const logTo = check?.station ? `${check.station.name} · ${check.station.grid}` : stationLabel;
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
  const linkText = unreachable ? 'no server' : checking ? 'checking radio' : online ? 'connected' : rs?.status === 'offline' ? 'offline' : rs?.status === 'unconfigured' ? 'no address' : 'manual';
  const linkNote = unreachable ? 'The station server is not answering, so the frequency shown is the last one known.'
    : checking ? 'Checking the radio.'
    : online ? 'Live from the radio. Band, mode and frequency changes tune it.'
    : rs?.status === 'offline' ? 'Radio offline. Check that it is on.'
    : rs?.status === 'unconfigured' ? "Set the radio's address on the Rigs page to control this radio. Set by hand for now."
    : rs?.status === 'none' ? 'No active rig. Set by hand.' : 'Manual rig. Set by hand.';
  // Power only when some recent QSO has it, and never on a phone (the LoTW chip must stay in view).
  const showPwr = !narrow && !!recent.data?.rows.some((r) => r.fields.TX_PWR);
  const bigFreq = { fontSize: 52, fontWeight: 500, letterSpacing: '-0.03em', lineHeight: 1.05, color: 'var(--ink)', padding: 0, background: 'transparent' } as const;

  return (
    <>
      <h1 style={{ position: 'absolute', width: 1, height: 1, overflow: 'hidden', clipPath: 'inset(50%)' }}>Operate</h1>
      <header style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <Link to="/rigs" className="ss-btn" aria-label={`Rig ${rigName}, ${md}, ${linkText}`}>
          <span style={{ width: 8, height: 8, borderRadius: '50%', background: online ? 'var(--good-ink)' : 'var(--line-strong)' }} />
          <span style={{ fontWeight: 600 }}>{rigName}</span>
          <span style={muted}>{md} · {linkText}</span>
        </Link>
        <Link to="/stations" className="ss-btn"><Icon name="stations" size={14} color="var(--accent-ink)" width={2} />{stationLabel}</Link>
        <Link to="/stations" className="ss-btn"><span style={muted}>Session</span>{live?.antenna ?? 'No antenna set'}<span style={{ color: 'var(--accent-ink)' }}>Edit</span></Link>
        <div style={{ flex: 1 }} />
        <div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{localLabel}</div>
      </header>
      {unreachable && <div role="alert" className="ss-tag ss-bad" style={{ height: 'auto', padding: '8px 12px', whiteSpace: 'normal' }}>The station server is not answering. The radio panel shows the last reading; it reconnects on its own.</div>}

      <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 560px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 18 }}>

          <section className="ss-panel" aria-label="Radio" style={{ padding: '18px 22px' }}><RadioPart style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div style={{ display: 'flex', alignItems: 'flex-end', gap: 14, flexWrap: 'wrap' }}>
              <div style={{ minWidth: 0 }}>
                <div className="ss-label" style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  VFO A · {bnd ? band(bnd.adif) : 'Out of band'} · {md}
                </div>
                {editing ? (
                  <input className="m" autoFocus aria-label="Frequency in MHz" value={freqText} onChange={(e) => setFreqText(e.target.value)}
                    onBlur={commitFreq} onKeyDown={(e) => { if (e.key === 'Enter') commitFreq(); if (e.key === 'Escape') setEditing(false); }}
                    style={{ ...bigFreq, width: '6em', maxWidth: '100%', border: 0, borderBottom: '2px solid var(--accent-ink)', outline: 'none' }} />
                ) : (
                  <button type="button" className="m" title="Click to type a frequency" aria-label={`Frequency ${freqLabel} MHz, click to change`}
                    onClick={() => { setFreqText(mhz.toFixed(3)); setEditing(true); }}
                    style={{ ...bigFreq, ...(unreachable || checking || !known ? { color: 'var(--muted)' } : {}), border: 0, cursor: 'text', maxWidth: '100%' }}>
                    {freqLabel}
                  </button>
                )}
              </div>
              <div style={{ fontSize: 15, color: 'var(--muted)', paddingBottom: 8 }}>MHz</div>
              <div style={{ flex: 1 }} />
              <div style={{ display: 'grid', gridTemplateColumns: 'auto auto auto auto', gap: '4px 14px', fontSize: 12, paddingBottom: 8 }}>
                <span style={muted}>Power</span><span className="m">{online && rs!.power != null ? `${+rs!.power.toFixed(1)} W` : rig.data?.preset.power ? `${rig.data.preset.power} W` : '?'}</span>
                <span style={muted}>Filter</span><span className="m">{online && rs!.passband ? `${(rs!.passband / 1000).toFixed(1)} kHz` : '?'}</span>
                <span style={muted}>PTT</span><span className="m" style={online && rs!.ptt ? { color: 'var(--bad-ink)', fontWeight: 700 } : undefined}>{online ? (rs!.ptt ? 'TX' : 'RX') : '?'}</span>
                {/* the meters only mean something while transmitting */}
                {online && rs!.ptt ? <>
                  <span style={muted}>SWR</span><span className="m">{rs!.swr != null ? rs!.swr.toFixed(1) : '?'}</span>
                  <span style={muted}>Out</span><span className="m">{rs!.fwd != null ? `${rs!.fwd} W` : '?'}</span>
                  <span style={muted}>ALC</span><span className="m">{rs!.alc != null ? `${Math.round(rs!.alc * 100)}%` : '?'}</span>
                </> : null}
              </div>
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
              <span className="ss-label" style={{ width: 14 }}>S</span>
              <div style={{ flex: 1, display: 'flex', gap: 3 }} aria-hidden="true">
                {Array.from({ length: 20 }, (_, i) => <div key={i} style={{ flex: 1, height: 8, borderRadius: 2, background: online && rs!.strength != null && i < segs(rs!.strength) ? 'var(--accent-ink)' : 'var(--line)' }} />)}
              </div>
              <span className="m" style={{ fontSize: 12, width: 44, textAlign: 'right' }}>{online && rs!.strength != null ? fmtS(rs!.strength) : ''}</span>
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>
              {linkNote}
              {!online && !unreachable && rs?.error && <details style={{ display: 'inline-block', marginLeft: 8 }}><summary style={{ cursor: 'pointer' }}>Details</summary>{rs.error}</details>}
            </div>
            {tuneErr && <div role="alert" style={{ fontSize: 12, color: 'var(--warn-ink)', marginTop: -6 }}>Not tuned: {tuneErr}</div>}
            {tuneNote && !tuneErr && <div role="status" style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>{tuneNote}</div>}
            <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
              <div className="ss-seg" role="group" aria-label="Mode">
                {MODES.map((m) => <button key={m} type="button" className={m === md ? 'on' : ''} aria-pressed={m === md} onClick={() => pickMode(m)}>{m}</button>)}
              </div>
              <div className="ss-seg" role="group" aria-label="Band">
                {BANDS.map((b) => <button key={b.label} type="button" className={b === bnd ? 'on' : ''} aria-pressed={b === bnd} onClick={() => pickBand(b.label)}>{b.label.replace(' ', '')}</button>)}
              </div>
              {bnd?.adif === '60M' && (
                // US 60 m: only these places; each sets the dial and the mode together
                <div className="ss-seg" role="group" aria-label="60m channels">
                  {CHANNELS_60.map((c) => { const on = Math.abs(mhz - c.mhz) < 0.0001 && md === c.mode; return <button key={c.label} type="button" className={on ? 'on' : ''} aria-pressed={on} onClick={() => goTo(c.mhz, c.mode)}>{c.label}</button>; })}
                </div>
              )}
            </div>
          </RadioPart></section>

          <section className="ss-panel" aria-label="Log a contact" style={{ padding: '18px 22px', display: 'flex', gap: '14px 20px', flexWrap: 'wrap' }}>
            <div style={{ flexBasis: '100%', display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <h2>Log a contact</h2><div style={{ flex: 1 }} />
              <Seg label="When" value={when} options={[{ value: 'now', label: 'Now' }, { value: 'past', label: 'Another time' }]} onChange={(w) => { setWhen(w); if (w === 'past') setPastOpen(true); }} />
            </div>
            {pastOpen && <div style={{ flex: '1 1 380px', minWidth: 0, display: when === 'past' ? undefined : 'none' }}>
              <AddQso draft="operate.past" onCall={setPastCall} onSaved={() => { recent.reload(); refresh(); }}
                suggest={L && look.data?.for === pastCall.trim() ? { name: L.name, grid: L.grid, qth: [L.city, L.state, L.state ? '' : L.country].filter(Boolean).join(', '), state: L.dxcc === 291 || L.dxcc === 1 ? L.state : undefined } : undefined} />
            </div>}
            <form hidden={when === 'past'} onSubmit={(e) => void submit(e)} style={{ ...(when === 'past' ? { display: 'none' } : { display: 'grid' }), flex: '1 1 380px', minWidth: 0, gridTemplateColumns: 'repeat(4,minmax(0,1fr))', gap: 12, alignItems: 'start' }}>
              {target && !tuned && !offAir && (
                <div style={{ gridColumn: 'span 4', display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap', background: 'var(--warn-soft)', border: '2px solid var(--warn-ink)', borderRadius: 10, padding: '12px 14px', fontSize: 15 }}>
                  <button type="button" className="ss-btn ss-btn-primary" style={{ height: 38, fontSize: 15 }} disabled={!online} onClick={() => tuneTo(target)}>Tune to {target.label}</button>
                  <span>{online ? <>The radio is on <b>{freqLabel} {md}</b>.{apart ? ' Nothing is logged until you tune or dismiss this.' : ''}</> : 'Waiting for the radio.'}</span><div style={{ flex: 1 }} />
                  <button type="button" className="ss-btn" style={{ height: 26 }} onClick={() => setTarget(undefined)}>Dismiss</button>
                </div>
              )}
              {aside && (
                <div style={{ gridColumn: 'span 4', display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap', fontSize: 13 }}>
                  <span style={muted}>What you had typed for {aside.f.call} was set aside.</span>
                  <button type="button" className="ss-btn" style={{ height: 26 }} onClick={() => { setF(aside.f); setSent(aside.sent); setRcvd(aside.rcvd); typed.current = true; auto.current = {}; setAside(undefined); }}>Put it back</button>
                  <button type="button" className="ss-btn" style={{ height: 26 }} onClick={() => setAside(undefined)}>Drop it</button>
                </div>
              )}
              <label style={{ gridColumn: 'span 2', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Callsign</span>
                <input className="ss-input m" autoFocus autoComplete="off" spellCheck={false} value={f.call} onChange={set('call')} style={{ height: 42, fontSize: 20, fontWeight: 600 }} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Sent</span>
                <input className="ss-input m" value={sent} onChange={(e) => setSent(e.target.value)} style={{ height: 42, fontSize: 16 }} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Rcvd</span>
                <input className="ss-input m" value={rcvd} onChange={(e) => setRcvd(e.target.value)} style={{ height: 42, fontSize: 16 }} /></label>
              <label style={{ gridColumn: 'span 2', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Name</span><input className="ss-input" value={f.name} onChange={set('name')} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Grid</span><input className="ss-input m" value={f.grid} onChange={set('grid')} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">QTH</span><input className="ss-input" value={f.qth} onChange={set('qth')} /></label>
              <label style={{ gridColumn: 'span 4', display: 'flex', flexDirection: 'column', gap: 5 }}><span className="ss-label">Notes</span><input className="ss-input" placeholder="Anything worth remembering" value={f.notes} onChange={set('notes')} /></label>
              {mineOpen && <MineFields v={mine} set={(p) => setMine((x) => ({ ...x, ...p }))} defaults={{ rig: rig.data?.model || rig.data?.name || check?.defaults.rig || '', antenna: check?.defaults.antenna ?? '' }} />}
              <div style={{ gridColumn: 'span 4', display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                {online && !otherRig ? <span className="ss-tag m">{freqLabel}</span>
                  // no radio to read: the frequency and mode are set right here (the radio panel may be greyed out, or show another radio)
                  : <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 12 }}>
                      <input className="ss-input m" aria-label="Frequency in MHz" placeholder="MHz" inputMode="decimal" value={mhzText ?? (logMhz === null ? '' : String(logMhz))}
                        onChange={(e) => { setMhzText(e.target.value); const v = parseMhz(e.target.value); if (otherRig) { setHand((h) => ({ ...h, mhz: v })); return; } if (v !== null) setMhz(v); setKnown(v !== null ? 'hand' : false); }} onBlur={() => setMhzText(undefined)}
                        style={{ height: 28, width: 96, fontSize: 13, ...(logMhz !== null ? {} : { borderColor: 'var(--warn-ink)' }) }} />
                      <select className="ss-input" aria-label="Mode to log" value={logMd} onChange={(e) => { const m = e.target.value as ModeKey; if (otherRig) setHand((h) => ({ ...h, md: m })); else pickMode(m); }} style={{ height: 28, width: 'auto', fontSize: 12, padding: '0 28px 0 6px' }}>
                        {MODES.map((m) => <option key={m}>{m}</option>)}
                      </select>
                    </span>}
                <span className="ss-tag">{logMhz === null ? 'No frequency yet' : logBand ? band(logBand.adif) : 'Out of band'}</span>
                {logMd === 'DATA'
                  ? <select className="ss-input" aria-label="Data mode" value={dataMode} onChange={(e) => { setDataMode(e.target.value); localStorage.setItem('operate.dataMode', e.target.value); }} style={{ height: 26, width: 'auto', fontSize: 12, padding: '0 28px 0 6px' }}>
                      {DATA_MODES.map((m) => <option key={m}>{m}</option>)}
                    </select>
                  : online && !otherRig && <span className="ss-tag">{md}</span>}
                <button type="button" className="ss-btn ss-btn-sm" style={{ height: 26 }} aria-expanded={mineOpen} onClick={() => setMineOpen(!mineOpen)}>{[mine.rig || rigName, mine.power && `${mine.power} W`, mine.antenna].filter(Boolean).join(' · ')}<Icon name="chevron" size={10} color="var(--muted)" width={2.4} /></button>
                <span className="ss-tag" title="Where this QSO is logged">{logTo}</span>
                <div style={{ flex: 1 }} />
                <button className="ss-btn" type="button" onClick={() => { clear(); setNote(undefined); setTarget(undefined); }}>Clear</button>
                <button className="ss-btn ss-btn-primary" type="submit" disabled={busy || !f.call.trim() || dup.length > 0}>{busy ? 'Logging…' : 'Log QSO'}<span style={{ opacity: 0.75 }} aria-hidden="true">⏎</span></button>
              </div>
              {dup.length > 0 && <div style={{ gridColumn: 'span 4' }}><Duplicates list={dup}>
                <button type="button" className="ss-btn" disabled={busy} onClick={() => void submit(null, true)}>Log it again as a new contact</button>
              </Duplicates></div>}
              {check?.warnings.map((w) => <div key={w} style={{ gridColumn: 'span 4', fontSize: 12, color: 'var(--warn-ink)' }}>{w}</div>)}
              {note && (
                <div role="status" className={note.ok ? 'ss-tag ss-good' : 'ss-tag ss-bad'} style={{ gridColumn: 'span 4', height: 'auto', minHeight: 28, padding: '5px 10px', whiteSpace: 'normal', justifySelf: 'start' }}>{note.text}{note.id !== undefined && <Link to={`/qso/${note.id}`}>Open it</Link>}</div>
              )}
            </form>
            <div aria-live="polite" style={{ flex: '0 1 250px', minWidth: 0, background: 'var(--sunken)', borderRadius: 12, padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 9 }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                <span className="ss-label">Lookup</span>
                {lookCall.length >= 3 && worked.data && (worked.data.total > 0
                  ? <span className="ss-tag ss-good">Worked {worked.data.total}×</span>
                  : <span className="ss-tag ss-info">Never contacted</span>)}
              </div>
              {lookCall.length < 3 ? (
                <div style={{ fontSize: 13, color: 'var(--muted)' }}>Type a callsign to see what the log knows about it.</div>
              ) : (
                <>
                  <div style={{ display: 'flex', gap: 10, alignItems: 'center', minWidth: 0 }}>
                    {L?.photo && (
                      <a href={L.photo} target="_blank" rel="noreferrer" title="QRZ photo, full size" style={{ flex: 'none' }}>
                        <img src={L.photo} alt={`${lookCall} on QRZ`} referrerPolicy="no-referrer" loading="lazy"
                          style={{ width: 48, height: 48, objectFit: 'cover', borderRadius: 8, border: '1px solid var(--line)', display: 'block', background: 'var(--line)' }} />
                      </a>
                    )}
                    <div style={{ minWidth: 0, display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <div style={{ fontSize: 17, fontWeight: 600, overflowWrap: 'anywhere' }}>{theirName || <CallLink call={lookCall} />}</div>
                      {theirName && <CallLink call={lookCall} style={{ fontSize: 13, color: 'var(--accent-ink)' }} />}
                    </div>
                  </div>
                  {theirQth && <div style={{ fontSize: 13, color: 'var(--ink-2)', marginTop: -4 }}>{theirQth}</div>}
                  {(theirGrid || prev || L) && (
                    <div style={{ display: 'grid', gridTemplateColumns: 'auto 1fr', gap: '5px 12px', fontSize: 12 }}>
                      {L?.licenseClass && <><span style={muted}>License</span><span>{L.licenseClass}{L.licenseStatus && L.licenseStatus !== 'Active' ? ` · ${L.licenseStatus}` : ''}</span></>}
                      {L?.entity && <><span style={muted}>Entity</span><span>{L.entity}{L.cqz ? ` · CQ ${L.cqz}` : ''}</span></>}
                      {theirGrid && <><span style={muted}>Grid</span><span className="m">{theirGrid}</span></>}
                      {dist && <><span style={muted}>Distance</span><span className="m">{miles(dist.km)}</span></>}
                      {dist && <><span style={muted}>Bearing</span><span className="m">{Math.round(dist.bearing)}° SP</span></>}
                      {prev && <><span style={muted}>Last</span><span>{band(prev.band)} {mode(prev)}</span></>}
                      {L?.iota && <><span style={muted}>IOTA</span><span className="m">{L.iota}</span></>}
                      {L?.utcOffset !== undefined && <><span style={muted}>Local</span><span className="m">{localTime(L.utcOffset, now)}</span></>}
                    </div>
                  )}
                  {L && qslLine(L.qsl) && (
                    <div style={{ fontSize: 12 }}><span style={muted}>QSL: </span><span style={{ color: L.qsl.paper === false ? 'var(--warn-ink)' : 'var(--ink)' }}>{qslLine(L.qsl)}</span></div>
                  )}
                  {L?.address && (
                    <div aria-label="Mailing address" style={{ fontSize: 12, lineHeight: 1.4, color: 'var(--ink-2)' }}>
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
                      ? <>Worked <Link to={`/logbook?q=${encodeURIComponent(lookCall)}`}>{worked.data.total === 1 ? 'once' : `${worked.data.total} times`}</Link>, last on <Link to={`/qso/${prev.id}`}>{date(prev.time)}</Link>.</>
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

          <section className="ss-panel" aria-label="Recent contacts" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', padding: '14px 16px 6px' }}><h2>Recent</h2><div style={{ flex: 1 }} /><Link to={live ? `/logbook?station=${encodeURIComponent(live.id)}` : '/logbook'} style={{ fontSize: 13, textDecoration: 'none' }}>Open logbook</Link></div>
            {recent.error ? <Failed error={recent.error} retry={recent.reload} /> : !recent.data ? <Loading /> : recent.data.rows.length === 0 ? (
              <div className="ss-empty">{live ? 'Nothing logged from this station yet.' : 'No live station profile.'}</div>
            ) : (
              <div style={{ overflowX: 'auto' }}>
                <style>{'@media (max-width: 820px) { .op-recent th, .op-recent td { padding: 8px 6px; } }'}</style>
                <table className="ss-table op-recent">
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
                          <td><StatusIcon service="LoTW" state={l} /></td>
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
          <section className="ss-panel" aria-label="Spots" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 6, flexWrap: 'wrap' }}>
              <h2>Spots</h2><span className="ss-tag">Needed only</span><div style={{ flex: 1 }} />
              <Link to="/spots" style={{ fontSize: 13, textDecoration: 'none' }}>All</Link>
            </div>
            {spots.error ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Spot feed unavailable.</div>
              : spots.data === null ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Hidden while you log a contest as not assisted.</div>
              : !spots.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Loading spots…</div>
              : spots.data.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>No needed spots right now.</div>
              : spots.data.map((s) => {
                const w = why(s);
                return (
                  // The frequency is the button, the call its own link; a click anywhere else on the row is the button too.
                  <div key={`${s.source}-${s.call}-${s.band}`} className="click" onClick={() => pickSpot(s)}
                    style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '7px 0', borderTop: '1px solid var(--line)', color: 'var(--ink)', cursor: 'pointer' }}>
                    <button type="button" className="m" aria-label={online ? `Tune to ${s.call} on ${spotFreq(s.freq)} and put the call in the log form` : `Put ${s.call} in the log form`} onClick={(e) => { e.stopPropagation(); pickSpot(s); }}
                      style={{ fontSize: 12, width: 84, flex: 'none', border: 0, background: 'none', padding: 0, textAlign: 'left', color: 'var(--accent-ink)', cursor: 'pointer' }}>{spotFreq(s.freq)}</button>
                    {/* the call and the mode never shrink; a long reason wraps onto two lines instead of sliding over them */}
                    <span style={{ fontSize: 13, flex: '1 0 auto' }}><CallLink call={s.call} freq={s.freq / 1000} mode={s.mode} /></span>
                    <span style={{ fontSize: 12, color: 'var(--muted)', flex: 'none' }}>{s.mode}</span>
                    <span className={w.cls} style={{ whiteSpace: 'normal', height: 'auto', minHeight: 22, padding: '3px 8px', lineHeight: 1.3, textAlign: 'right' }}>{w.label}</span>
                  </div>
                );
              })}
          </section>

          <section className="ss-panel" aria-label="Conditions" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Conditions</h2><div style={{ flex: 1 }} />
              {solar.data && <span style={{ fontSize: 11, color: 'var(--muted)' }}><a href="https://www.hamqsl.com/solar.html" target="_blank" rel="noreferrer" style={{ color: 'inherit' }}>N0NBH, hamqsl.com</a> · {solar.data.updatedText}</span>}</div>
            {!solar.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>{solar.error ? 'No solar data yet.' : 'Loading…'}</div> : (
              <>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3,minmax(0,1fr))', gap: 8 }}>
                  {([['SFI', solar.data.sfi], ['A', solar.data.a], ['K', solar.data.k]] as const).map(([k, v]) => (
                    <div key={k} style={{ background: 'var(--sunken)', borderRadius: 10, padding: '8px 10px' }}><div className="ss-label">{k}</div><div className="m" style={{ fontSize: 20, fontWeight: 600 }}>{v ?? '?'}</div></div>
                  ))}
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: '6px 10px', fontSize: 12, alignItems: 'center' }}>
                  <span className="ss-label" /><span className="ss-label">Day</span><span className="ss-label">Night</span>
                  {solar.data.bands.map((b) => (
                    <span key={b.band} style={{ display: 'contents' }}><span>{bandRange(b.band)}</span><span className={conditionCls(b.day)}>{b.day ?? '?'}</span><span className={conditionCls(b.night)}>{b.night ?? '?'}</span></span>
                  ))}
                </div>
              </>
            )}
          </section>

          <section className="ss-panel" aria-label="Up next" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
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
                <Link to="/satellites" style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)', borderTop: '1px solid var(--line)', paddingTop: 8 }}>
                  <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 44, flex: '0 0 44px', paddingTop: 1 }}>{on ? 'now' : a.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })}</span>
                  <span style={{ fontSize: 13 }}><span style={{ fontWeight: 600 }}>{pass.data.sat} pass</span><br /><span style={muted}>Max {Math.round(pass.data.maxEl)}° · {pass.data.mode || pass.data.kind}</span></span>
                </Link>
              );
            })()}
            {net.data?.start && (() => {
              const st = new Date(net.data.start!);
              const sameDay = st.toDateString() === now.toDateString();
              return (
                <Link to="/nets" style={{ display: 'flex', gap: 10, textDecoration: 'none', color: 'var(--ink)', borderTop: '1px solid var(--line)', paddingTop: 8 }}>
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
