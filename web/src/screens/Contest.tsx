// Contest: the calendar (/api/contests, WA7BNM feed) and contest logging (/api/contest: sessions, dupes, score, band
// map, Cabrillo). F-keys key CW through the active rig over rigctld.
import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { api, ApiError, useLoad, type Contest as ContestItem } from '../api';
import { Icon } from '../components/Icon';
import { CallLink } from '../components/CallLink';
import { confirmAsk, Failed, Loading, Seg, useNarrow } from '../components/ui';
import { n } from '../format';
import { contestApi, sendCw, stopCw, type Check, type ContestDef, type ContestQso, type Session, type SessionView } from '../api/contest';
import { setActiveRig, useActiveRigState, fmtFreq as rigFreq, spotTune } from '../api/rigs';
import { BANDS, bandTarget, sideband } from '../bandplan';
import { useRouter, useQueryState } from '../router';

const localFmt = new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const localTime = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const z = (d: Date) => `${String(d.getUTCHours()).padStart(2, '0')}${String(d.getUTCMinutes()).padStart(2, '0')}Z`;
const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();
/** The browser's zone as a short label (CST, GMT+1), so local times never pass for UTC. */
const zoneLabel = (d: Date) => new Intl.DateTimeFormat(undefined, { timeZoneName: 'short' }).formatToParts(d).find((p) => p.type === 'timeZoneName')?.value ?? '';

function span(c: ContestItem): { local: string; utc: string } {
  if (!c.start) return { local: '', utc: c.when };
  const s = new Date(c.start), e = c.end ? new Date(c.end) : undefined;
  const local = `${e ? `${localFmt.format(s)} to ${sameDay(s, e) ? localTime.format(e) : localFmt.format(e)}` : localFmt.format(s)} ${zoneLabel(s)}`;
  const utc = `${z(s)}${e ? `–${z(e)}` : ''}, ${s.toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })}${e && e.toISOString().slice(0, 10) !== s.toISOString().slice(0, 10) ? ` to ${e.toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })}` : ''}`;
  return { local, utc };
}
function left(end: string | undefined, now: number) {
  if (!end) return '';
  const m = Math.max(0, Math.round((Date.parse(end) - now) / 60000));
  return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} m left` : `${m} m left`;
}
function until(start: string, now: number) {
  const m = Math.max(0, Math.round((Date.parse(start) - now) / 60000));
  if (m < 60) return `in ${m} m`;
  if (m < 48 * 60) return `in ${Math.round(m / 60)} h`;
  return `in ${Math.round(m / 1440)} days`;
}

/** Open this contest's log, or the form for a new one filled in from its title. */
function StartLog({ title }: { title: string }) {
  const { go } = useRouter();
  return <button type="button" className="ss-btn" style={{ height: 28, fontSize: 12, padding: '0 9px' }} aria-label={`Log ${title}`} onClick={() => {
    go(`/contest?start=${encodeURIComponent(title)}`);
    setTimeout(() => document.getElementById('contest-log')?.scrollIntoView({ behavior: 'smooth', block: 'start' }), 50);
  }}>Log it</button>;
}

function ContestRow({ c, now, live }: { c: ContestItem; now: number; live?: boolean }) {
  const t = span(c);
  return (
    <li style={{ display: 'flex', alignItems: 'flex-start', gap: 10, padding: '9px 0', borderTop: '1px solid var(--line)' }}>
      <div style={{ flex: 1, minWidth: 0 }}>
        <a href={c.link} target="_blank" rel="noopener noreferrer" style={{ fontSize: 13, fontWeight: 600, textDecoration: 'none', display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          {c.title}<Icon name="external" size={12} width={2} />
        </a>
        <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 2 }}>
          {t.local && <span>{t.local}</span>}{t.local && <span aria-hidden="true"> · </span>}<span className="m" style={{ whiteSpace: 'nowrap' }}>{t.utc}</span>
        </div>
      </div>
      {live ? <span className="ss-tag ss-good">{left(c.end, now) || 'On now'}</span> : c.start ? <span className="ss-tag">{until(c.start, now)}</span> : null}
      <StartLog title={c.title} />
    </li>
  );
}

function Calendar() {
  const cal = useLoad(() => api.contests());
  const [now, setNow] = useState(Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 60_000); return () => clearInterval(t); }, []);
  const [major, setMajor] = useState(true);
  const narrow = useNarrow();
  const all = (cal.data ?? []).filter((c) => !major || c.major);
  const hidden = (cal.data?.length ?? 0) - all.length;
  const onNow = all.filter((c) => c.start && c.end && Date.parse(c.start) <= now && now < Date.parse(c.end));
  const next = all.filter((c) => !c.start || Date.parse(c.start) > now)
    .sort((a, b) => (a.start ? Date.parse(a.start) : Infinity) - (b.start ? Date.parse(b.start) : Infinity));

  return (
    <section className="ss-panel" aria-label="Contest calendar" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <h2>Contest calendar</h2>
        <Seg label="Contests" value={major ? 'Major' : 'All'} options={['Major', 'All'] as const} onChange={(v) => setMajor(v === 'Major')} />
        {major && hidden > 0 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{hidden} smaller {hidden === 1 ? 'contest' : 'contests'} hidden</span>}
        <div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>Next 8 days from the <a href="https://www.contestcalendar.com/" target="_blank" rel="noopener noreferrer">WA7BNM Contest Calendar</a></span>
      </div>
      {cal.error ? <Failed error={`contest calendar unavailable (${cal.error})`} retry={cal.reload} /> : !cal.data ? <Loading what="Loading the contest calendar" /> : (
        <div style={{ display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          <div style={{ flex: '1 1 300px', minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 2 }}><span className="ss-label">On now</span><span className="ss-tag ss-good" style={{ height: 18, fontSize: 11 }}>{onNow.length}</span></div>
            {onNow.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '9px 0', borderTop: '1px solid var(--line)' }}>Nothing running right now.</div> : (
              <ul style={{ listStyle: 'none', margin: 0, padding: 0 }}>{onNow.map((c) => <ContestRow key={c.link + c.title} c={c} now={now} live />)}</ul>
            )}
          </div>
          <div style={{ flex: '2 1 420px', minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 2 }}><span className="ss-label">Coming up</span><span className="ss-tag" style={{ height: 18, fontSize: 11 }}>{next.length}</span></div>
            {next.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)', padding: '9px 0', borderTop: '1px solid var(--line)' }}>No contests listed for the next few days.</div> : (
              <ul style={{ listStyle: 'none', margin: 0, padding: 0, ...(narrow ? {} : { maxHeight: 340, overflowY: 'auto' as const }) }}>{next.map((c) => <ContestRow key={c.link + c.title} c={c} now={now} />)}</ul>
            )}
          </div>
        </div>
      )}
    </section>
  );
}

const bandOfKhz = (khz: number) => BANDS.find((b) => khz / 1000 >= b.lo && khz / 1000 <= b.hi)?.adif;
const DIGITAL = ['RTTY', 'FT8', 'FT4', 'PSK31', 'JS8', 'MFSK'];
/** The radio's mode as a logged one; 'DATA' when it is on a data mode, which could be any of several. */
const hamMode = (m?: string) => (!m ? 'CW' : m.startsWith('CW') ? 'CW' : m.startsWith('RTTY') ? 'RTTY' : m.startsWith('PKT') ? 'DATA' : m.startsWith('AM') ? 'AM' : m.includes('FM') ? 'FM' : m);
const isPhone = (m: string) => ['USB', 'LSB', 'SSB', 'FM', 'AM'].includes(m);
const rstOf = (m: string) => (isPhone(m) ? '59' : '599');
const stampZ = (iso: string) => `${new Date(iso).toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric', timeZone: 'UTC' })} ${hhmmZ(iso)} UTC`;
const hhmmZ = (iso: string) => iso.slice(11, 16);
const exch = (d: ContestDef, x: Record<string, string>, side: 'sent' | 'rcvd') => d[side].map((f) => x[f.key]).filter(Boolean).join(' ');

/** CW messages for the F-keys. {MY} own call, {CALL} the call in the entry, {EXCH} the sent exchange. */
const KEYS: [string, string, string][] = [['F1', 'CQ', 'CQ TEST {MY} {MY}'], ['F2', 'Exchange', '{CALL} {EXCH}'], ['F3', 'TU', 'TU {MY}'], ['F4', 'My call', '{MY}'],
  ['F5', 'His call', '{CALL}'], ['F6', 'Repeat', '{EXCH} {EXCH}'], ['F7', 'AGN?', 'AGN?'], ['F8', 'QRZ?', 'QRZ?']];

function NewSession({ onMade, startTitle }: { onMade: (s: Session) => void; startTitle?: string }) {
  const defs = useLoad(() => contestApi.defs(), []);
  const sug = useLoad(() => contestApi.suggest(), []);
  const [def, setDef] = useState('');
  const [title, setTitle] = useState('');
  const [sent, setSent] = useState<Record<string, string>>({});
  // Spots are on across the app, so a new log starts Assisted: hiding them is the operator's choice, never a surprise
  const [cat, setCat] = useState<Record<string, string>>({ operator: 'SINGLE-OP', power: 'LOW', mode: 'MIXED', assisted: 'ASSISTED' });
  const [cabName, setCabName] = useState('');
  const [err, setErr] = useState('');
  // The contest on now picks the rules and, when its title names one (", SSB", "RTTY"), the mode
  useEffect(() => {
    const first = sug.data?.[0];
    if (!startTitle && !def && first) { setDef(first.def); setTitle(first.title); if (first.mode) setCat((c) => ({ ...c, mode: first.mode! })); }
  }, [sug.data, def]);
  // A contest picked in the calendar
  useEffect(() => {
    if (!startTitle) return;
    setTitle(startTitle); setSent({}); setErr('');
    contestApi.match(startTitle).then((m) => { setDef(m.def); setCat((c) => ({ ...c, mode: m.mode ?? 'MIXED' })); }, () => setDef('GENERIC'));
  }, [startTitle]);
  const cal = useLoad(() => api.contests(), []);
  const begins = cal.data?.find((c) => c.title === title && c.start && (!c.end || Date.parse(c.end) > Date.now()))?.start;
  const nameOk = !cabName || /^[A-Z0-9-]{1,32}$/.test(cabName);
  const d = defs.data?.find((x) => x.id === (def || 'GENERIC'));
  const fields = d?.sent.filter((f) => f.kind !== 'rst' && f.kind !== 'serial') ?? [];
  // Readable labels; the value sent is the Cabrillo CATEGORY-* keyword.
  const sel = (k: string, opts: [string, string][]) => (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">{k[0]!.toUpperCase() + k.slice(1)}</span>
      <select className="ss-input" value={cat[k] ?? ''} onChange={(e) => setCat({ ...cat, [k]: e.target.value })}>{opts.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
  );
  async function start(e: FormEvent) {
    e.preventDefault();
    if (!d) return;
    const blank = fields.filter((f) => !f.optional && !sent[f.key]?.trim());
    if (blank.length) { setErr(`Type what you send: ${blank.map((f) => f.label.toLowerCase()).join(', ')}.`); return; }
    if (!nameOk) { setErr('The Cabrillo contest name is letters, digits and hyphens, at most 32 characters.'); return; }
    try { onMade(await contestApi.create({ def: d.id, title: title || d.name, sent, category: cat, ...(cabName ? { cabrillo: cabName } : {}) })); } catch (x) { setErr((x as Error).message); }
  }
  return (
    <form className="ss-panel" aria-label="Start a contest" onSubmit={start} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><h2>{startTitle ? `Log ${startTitle}` : 'Log a contest'}</h2>
        {!startTitle && sug.data?.length ? <span style={{ fontSize: 12, color: 'var(--muted)' }}>On now or soon: {sug.data.map((x) => (x.sessions > 1 ? `${x.title}, ${x.sessions} sessions` : x.title)).join('; ')}</span> : null}</div>
      {defs.error ? <Failed error={defs.error} retry={defs.reload} /> : !defs.data ? <Loading /> : (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(180px,1fr))', gap: 12 }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Contest rules</span>
              <select className="ss-input" value={def || 'GENERIC'} onChange={(e) => { setDef(e.target.value); setSent({}); }}>{defs.data.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</select></label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Name</span>
              <input className="ss-input" value={title} placeholder={d?.name} onChange={(e) => setTitle(e.target.value)} /></label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Cabrillo contest name</span>
              <input className="ss-input m" value={cabName} placeholder="Automatic" aria-invalid={!nameOk} maxLength={32}
                title="Leave it empty and the name follows the contest and the mode you work. Type the sponsor's name for a state QSO party (OH-QSO-PARTY)."
                onChange={(e) => setCabName(e.target.value.toUpperCase().replace(/\s+/g, '-'))} /></label>
            {fields.map((f) => (
              <label key={f.key} style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">You send: {f.label}</span>
                <input className="ss-input m" value={sent[f.key] ?? ''} onChange={(e) => setSent({ ...sent, [f.key]: e.target.value.toUpperCase() })} /></label>
            ))}
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(150px,1fr))', gap: 12 }}>
            {sel('operator', [['SINGLE-OP', 'Single operator'], ['MULTI-OP', 'Multi operator'], ['CHECKLOG', 'Check log only']])}
            {sel('power', [['LOW', 'Low power'], ['HIGH', 'High power'], ['QRP', 'QRP']])}
            {sel('mode', [['MIXED', 'Follow the QSOs'], ['CW', 'CW'], ['PH', 'Phone'], ['DG', 'Digital']])}
            {sel('assisted', [['ASSISTED', 'Assisted'], ['NON-ASSISTED', 'Not assisted']])}
          </div>
          {d?.note && <div className={d.generic ? 'soft' : undefined} style={d.generic ? { fontSize: 13, padding: '8px 12px' } : { fontSize: 12, color: 'var(--muted)' }}>{d.generic && <b>Generic scoring. </b>}{d.note}</div>}
          {begins && Date.parse(begins) > Date.now() && <div className="soft" style={{ fontSize: 13, padding: '8px 12px' }}>It starts {stampZ(begins)}, {until(begins, Date.now())}. You can set the log up now; a QSO before then would not count.</div>}
          {err && <div role="status" className="ss-tag ss-bad" style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{err}</div>}
          <div><button className="ss-btn ss-btn-primary" type="submit">Start logging</button></div>
        </>
      )}
    </form>
  );
}

function Logger({ id, onEnded }: { id: number; onEnded: () => void }) {
  const [view, setView] = useState<SessionView>();
  const [err, setErr] = useState('');
  const reload = () => contestApi.get(id).then((v) => { setView(v); setErr(''); }, (e: Error) => setErr(e.message));
  useEffect(() => { void reload(); }, [id]);
  const rs = useActiveRigState();
  const online = rs?.status === 'online';
  const [manBand, setManBand] = useState('20M');
  const [manMode, setManMode] = useState('CW');
  const [manFreq, setManFreq] = useState('');
  // the hand-set band must be one this contest uses (a VHF contest starts on 6 m, not 20 m)
  useEffect(() => { const bs = view?.def.bands; if (bs && !bs.includes(manBand)) setManBand(bs.includes('20M') ? '20M' : bs[0]!); }, [view?.def.bands, manBand]);
  const freq = online && rs!.freq ? rs!.freq / 1000 : manFreq ? Number(manFreq) : null;
  const band = (freq && bandOfKhz(freq)) || manBand;
  const [dataMode, setDataMode] = useState('');
  const digital = (view?.def.modes ?? []).filter((m) => DIGITAL.includes(m));
  const radioMode = online ? hamMode(rs!.mode) : manMode;
  // the radio says only "data": the one digital mode the contest has, else the one picked here (never a guess)
  const mode = radioMode !== 'DATA' ? radioMode : digital.length === 1 ? digital[0]! : digital.includes(dataMode) ? dataMode : 'DATA';
  useEffect(() => { const ms = view?.def.modes; if (ms && !ms.includes(manMode)) setManMode(ms[0]!); }, [view?.def.modes, manMode]);
  const [call, setCall] = useState('');
  const [rcvd, setRcvd] = useState<Record<string, string>>({});
  const [editing, setEditing] = useState<ContestQso | null>(null);
  const [chk, setChk] = useState<Check>();
  const [msg, setMsg] = useState('');
  const callRef = useRef<HTMLInputElement>(null);
  const C = call.trim().toUpperCase();

  // What the call check filled in: when the call changes, those values go (a busted call's zone must not stay)
  const prefilled = useRef<Record<string, string>>({});
  const dropPrefill = (r: Record<string, string>) => {
    const n = { ...r };
    for (const [k, v] of Object.entries(prefilled.current)) if (n[k] === v) delete n[k];
    prefilled.current = {};
    return n;
  };
  useEffect(() => {
    if (C.length < 3) { setChk(undefined); if (!editing) setRcvd(dropPrefill); return; }
    const t = setTimeout(() => contestApi.check(id, C, band, mode).then((c) => {
      if (!editing) setRcvd((r) => {
        const n = dropPrefill(r), took: Record<string, string> = {};
        for (const [k, v] of Object.entries(c.prefill)) if (!n[k]) { n[k] = v; took[k] = v; }
        prefilled.current = took;
        return n;
      });
    }, () => setChk(undefined)), 250);
    return () => clearTimeout(t);
  }, [C, band, mode, id, editing]);
  // and again with what has been typed so far: dupe, new multipliers, and anything that cannot be right
  const typed = JSON.stringify(rcvd);
  useEffect(() => {
    if (C.length < 3) { setChk(undefined); return; }
    let live = true;
    const t = setTimeout(() => contestApi.check(id, C, band, mode, rcvd, freq).then((c) => { if (live) setChk(c); }, () => { if (live) setChk(undefined); }), 250);
    return () => { live = false; clearTimeout(t); };
  }, [C, band, mode, id, typed, freq]); // eslint-disable-line react-hooks/exhaustive-deps
  // refused once with a reason: Enter again on the same entry logs it as it is
  const [asked, setAsked] = useState('');

  // Not assisted means no spotting help: no band map (the Spots page and the alerts follow the same setting)
  const assisted = view?.session.category.assisted === 'ASSISTED';
  const bm = useLoad(() => (assisted ? contestApi.bandMap(id, band) : Promise.resolve([])), [id, band, assisted]);
  useEffect(() => { const t = setInterval(bm.reload, 30_000); return () => clearInterval(t); }, [bm.reload]);

  if (err && !view) return <Failed error={err} retry={reload} />;
  if (!view) return <Loading what="Loading the contest log" />;
  const { session: s, def: d, stats } = view;
  const rf = d.rcvd;
  const sentNow = { ...s.sent, ...Object.fromEntries(d.sent.filter((f) => f.kind === 'serial').map((f) => [f.key, String(view.nextSerial)])), ...Object.fromEntries(d.sent.filter((f) => f.kind === 'rst').map((f) => [f.key, mode === 'CW' ? '5NN' : rstOf(mode)])) };
  const sentText = exch(d, sentNow, 'sent');

  /** A band map spot: into the entry, and the radio tuned to it when it answers. */
  function pickSpot(b: { call: string; freq: number; mode: string }) {
    setCall(b.call); setRcvd({}); prefilled.current = {};
    if (online) {
      const t = spotTune(b.freq, b.mode);
      // on RTTY or a data mode already: which of the two this operator uses is set, so only the frequency moves
      const keep = /^(PKT|RTTY)/.test(rs!.mode ?? '') && t.mode === 'PKTUSB';
      void setActiveRig({ freq: t.freq, ...(t.mode && !keep && t.mode !== rs!.mode ? { mode: t.mode } : {}) }).catch((x: Error) => setMsg(`Not tuned: ${x.message}`));
    }
    callRef.current?.focus();
  }

  function clear() { setCall(''); setRcvd({}); prefilled.current = {}; setEditing(null); setChk(undefined); callRef.current?.focus(); }
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!C) return;
    if (mode === 'DATA' && !editing) { setMsg(digital.length ? 'Not logged: the radio is on a data mode. Pick which one above.' : `Not logged: the radio is on a data mode, and this contest is ${d.modes.includes('CW') && d.modes.includes('USB') ? 'CW and phone' : d.modes.includes('CW') ? 'CW' : 'phone'} only.`); return; }
    const entry = JSON.stringify([C, band, mode, rcvd]);
    try {
      if (editing) {
        const r = await contestApi.edit(id, editing.id, { call: C, rcvd });
        setMsg(`QSO ${editing.n} fixed. Main logbook: ${r.mainLog}.${r.qso.problems.length ? ` Check it: ${r.qso.problems.join('; ')}.` : ''}`);
      } else {
        const q = await contestApi.log(id, { call: C, freq, band, mode, rcvd, ...(asked === entry ? { force: true } : {}) });
        setMsg(`${q.call} logged${q.dupe ? ' as a dupe, 0 points' : `, ${q.points} pts`}${q.newMults.length ? `, new mult ${q.newMults.map((m) => m.replace(/^[^:]*:/, '')).join(', ')}` : ''}${q.out ? `. It does not count: ${q.out}` : ''}.`);
      }
      setAsked(''); clear(); void reload(); bm.reload();
    } catch (x) {
      if (x instanceof ApiError && (x.body as { confirm?: boolean } | undefined)?.confirm) { setAsked(entry); setMsg(`Not logged yet: ${x.message}. Press Enter again to log it anyway.`); return; } setMsg(`Not logged: ${(x as Error).message}`); }
  }
  function fkey(k: string, text: string) {
    if (!online) { setMsg(`${k}: the active rig is not under rig control, so nothing was keyed.`); return; }
    if (mode !== 'CW') { setMsg(`${k}: the radio is in ${mode}; the F-keys key CW only.`); return; }
    const t = text.replace(/\{MY\}/g, s.callsign).replace(/\{CALL\}/g, C || '').replace(/\{EXCH\}/g, sentText.replace(/^599 /, '5NN ')).replace(/\s+/g, ' ').trim();
    if (!t) return;
    sendCw(t).then(() => setMsg(`${k}: sent "${t}".`), (x: Error) => setMsg(`${k}: ${x.message}`));
  }
  function onKey(e: React.KeyboardEvent) {
    const m = /^F([1-8])$/.exec(e.key);
    if (m) { e.preventDefault(); if (e.repeat) return; /* a held key sends once */ const k = KEYS[Number(m[1]) - 1]!; fkey(k[0], k[2]); }
    if (e.key === 'Escape') { if (online && mode === 'CW') void stopCw().catch(() => {}); clear(); }
  }
  async function setHelp(v: 'Hidden' | 'Shown') {
    if (v === 'Shown' && !assisted && !(await confirmAsk({ title: 'Show spots?', body: 'Using them puts your entry in the Assisted category.', action: 'Show spots' }))) return;
    try { await contestApi.update(id, { category: { ...s.category, assisted: v === 'Shown' ? 'ASSISTED' : 'NON-ASSISTED' } }); await reload(); } catch (x) { setMsg(`Not saved: ${(x as Error).message}`); }
  }
  async function end() {
    if (!(await confirmAsk({ title: `End ${s.title}?`, body: 'The log stays and can still be exported.', action: 'End contest' }))) return;
    await contestApi.update(id, { end: true }); onEnded();
  }
  const inp: React.CSSProperties = { height: 52, fontSize: 22, fontWeight: 600, borderRadius: 10, padding: '0 12px' };
  const wait = s.from ? Date.parse(s.from) - Date.now() : 0;
  const blank = d.sent.filter((f) => f.kind !== 'rst' && f.kind !== 'serial' && !f.optional && !s.sent[f.key]);
  const offBand = online && !!freq && !d.bands.includes(bandOfKhz(freq) ?? '');
  /** The contest's first band, staying in the radio's kind of operating (the dial only moves; nothing is sent). */
  function goBand() {
    const b = BANDS.find((x) => x.adif === d.bands[0]);
    if (!b) return;
    const t = bandTarget(b, mode === 'CW' || !d.modes.includes('USB') ? (d.modes.includes('CW') ? 'CW' : 'DATA') : sideband(b.lo));
    void setActiveRig({ freq: Math.round(t.mhz * 1e6), mode: t.mode === 'DATA' ? 'PKTUSB' : t.mode }).catch((x: Error) => setMsg(`Not tuned: ${x.message}`));
  }
  const maxRate = Math.max(1, ...stats.hourly.map((h) => h.qsos));
  const dupe = chk?.dupe;

  return (
    <div onKeyDown={onKey} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <span className="ss-btn" style={{ cursor: 'default' }}><span style={{ fontWeight: 600 }}>{s.title}</span>
          <span style={{ color: 'var(--muted)' }}>{[s.category.operator, s.category.power, s.category.mode].filter(Boolean).map((x) => x.toLowerCase().replace(/-/g, ' ')).join(' · ')}</span></span>
        <span className={s.endedAt ? 'ss-tag' : 'ss-tag ss-good'}>{s.endedAt ? 'Ended' : 'Logging'}</span>
        <div style={{ flex: 1 }} />
        <span className="ss-tag m">{online ? `${rigFreq(rs!.freq ?? 0)} · ${mode}` : 'Rig not connected: band and mode set here'}</span>
        <a className="ss-btn" href={contestApi.cabrilloUrl(id)} download title={`CONTEST: ${s.cabrillo}`}>Export Cabrillo</a>
        {!s.endedAt && <button className="ss-btn" type="button" onClick={() => void end()}>End contest</button>}
      </div>

      {wait > 0 && !s.endedAt && <div className="soft" role="status" style={{ fontSize: 13, padding: '10px 14px' }}><b>Not started.</b> {s.title} starts {stampZ(s.from!)}, {until(s.from!, Date.now())}. A QSO before then does not count.</div>}
      {s.to && Date.parse(s.to) <= Date.now() && !s.endedAt && <div className="soft" role="status" style={{ fontSize: 13, padding: '10px 14px' }}><b>It is over.</b> {s.title} ended {stampZ(s.to)}. Export the Cabrillo file, then press End contest.</div>}
      {blank.length > 0 && !s.endedAt && <SentForm id={id} session={s} fields={blank} done={reload} />}
      {offBand && !s.endedAt && (
        <div className="soft" role="status" style={{ fontSize: 13, padding: '10px 14px', display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
          <span style={{ flex: '1 1 220px' }}><b>The radio is on {band.toLowerCase()}.</b> This contest uses {d.bands.map((b) => b.toLowerCase()).join(', ')}.</span>
          <button type="button" className="ss-btn" onClick={goBand}>Go to {d.bands[0]!.toLowerCase()}</button>
        </div>
      )}
      {d.generic && <div className="soft" style={{ fontSize: 13, padding: '10px 14px' }}><b>Generic scoring.</b> {d.note}</div>}

      <div className="ct-stats" style={{ display: 'grid', gridTemplateColumns: 'repeat(5,minmax(0,1fr))', gap: 12 }}>
        <div className="ss-panel" style={{ padding: '12px 14px' }}><div className="ss-label">QSOs</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{n(stats.qsos)}</div></div>
        <div className="ss-panel" style={{ padding: '12px 14px' }}><div className="ss-label">Mults</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{d.multName ? stats.mults : '·'}</div></div>
        <div className="ss-panel" style={{ padding: '12px 14px' }}><div className="ss-label">{d.generic ? 'Points (generic)' : 'Claimed score'}</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{n(stats.score)}</div></div>
        <div className="ss-panel" style={{ padding: '12px 14px' }}><div className="ss-label">Rate · last 10</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{stats.rate10}<span style={{ fontSize: 13, color: 'var(--muted)', fontWeight: 500 }}> /hr</span></div></div>
        <div className="ss-panel" style={{ padding: '12px 14px' }}><div className="ss-label">Rate · last 60</div><div className="m" style={{ fontSize: 26, fontWeight: 600 }}>{stats.rate60}<span style={{ fontSize: 13, color: 'var(--muted)', fontWeight: 500 }}> /hr</span></div></div>
      </div>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          <form className="ss-panel" aria-label="Entry" onSubmit={submit} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            {!online && (
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
                <select className="ss-input" aria-label="Band" value={manBand} onChange={(e) => setManBand(e.target.value)} style={{ width: 'auto' }}>{d.bands.map((b) => <option key={b} value={b}>{b.toLowerCase()}</option>)}</select>
                <select className="ss-input" aria-label="Mode" value={manMode} onChange={(e) => setManMode(e.target.value)} style={{ width: 'auto' }}>{d.modes.filter((m) => m !== 'SSB').map((m) => <option key={m}>{m}</option>)}</select>
                <input className="ss-input m" aria-label="Frequency in kHz" placeholder="kHz (optional)" value={manFreq} onChange={(e) => setManFreq(e.target.value.replace(/[^\d.]/g, ''))} style={{ width: 140 }} />
              </div>
            )}
            {radioMode === 'DATA' && digital.length > 1 && (
              <label style={{ display: 'flex', gap: 8, alignItems: 'center', fontSize: 13, flexWrap: 'wrap' }}>The radio is on a data mode. Which one?
                <select className="ss-input" value={mode === 'DATA' ? '' : mode} onChange={(e) => setDataMode(e.target.value)} style={{ width: 'auto' }}><option value="">Pick one</option>{digital.map((m) => <option key={m}>{m}</option>)}</select></label>
            )}
            <div className="ct-entry" style={{ display: 'grid', gridTemplateColumns: `2fr ${rf.map(() => '1fr').join(' ')}`, gap: 12 }}>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0 }}><span className="ss-label">Call</span>
                <input ref={callRef} className="ss-input m" autoFocus autoComplete="off" spellCheck={false} value={call} onChange={(e) => setCall(e.target.value.toUpperCase().replace(/\s/g, ''))}
                  style={{ ...inp, ...(dupe ? { borderColor: 'var(--warn-ink)', boxShadow: '0 0 0 3px var(--warn-soft)' } : {}) }} /></label>
              {rf.map((f) => (
                <label key={f.key} style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0 }}><span className="ss-label">{f.label}</span>
                  <input className="ss-input m" autoComplete="off" value={rcvd[f.key] ?? ''} placeholder={f.kind === 'rst' ? rstOf(mode) : chk?.hints?.[f.key] ? `${chk.hints[f.key]}?` : ''}
                    title={chk?.hints?.[f.key] ? 'A guess from the call area. Type the zone they send.' : undefined}
                    onChange={(e) => setRcvd({ ...rcvd, [f.key]: e.target.value.toUpperCase() })} style={inp} /></label>
              ))}
            </div>
            {dupe ? (
              <div role="status" style={{ display: 'flex', alignItems: 'center', gap: 10, background: 'var(--warn-soft)', borderRadius: 10, padding: '10px 12px', fontSize: 13, color: 'var(--warn-ink)' }}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="var(--warn-ink)" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M12 3l10 18H2z M12 10v5 M12 18h.01" /></svg>
                <span><span style={{ fontWeight: 600 }}>Dupe.</span> <CallLink call={C} /> worked on {dupe.band.toLowerCase()} {dupe.mode} at {hhmmZ(dupe.ts)} UTC. Press Enter to log anyway (0 points).</span>
              </div>
            ) : chk && C.length >= 3 ? (
              <div role="status" className="soft" style={{ padding: '10px 12px', fontSize: 13 }}>
                {[chk.entity, chk.points ? `${chk.points} pts` : '', chk.newMults.length ? `new mult ${chk.newMults.join(', ')}` : '', chk.worked.length ? `worked on ${chk.worked.map((w) => w.band.toLowerCase()).join(', ')}` : ''].filter(Boolean).join(' · ') || 'Not worked yet.'}
              </div>
            ) : null}
            {chk && chk.problems.length > 0 && C.length >= 3 && <div role="alert" style={{ background: 'var(--warn-soft)', borderRadius: 10, padding: '10px 12px', fontSize: 13, color: 'var(--warn-ink)' }}><b>Check:</b> {chk.problems.join('; ')}.</div>}
            {msg && <div role="status" aria-live="polite" style={{ fontSize: 13, color: msg.startsWith('Not logged') ? 'var(--warn-ink)' : 'var(--ink-2)' }}>{msg}</div>}
            {editing && <div style={{ fontSize: 12, color: 'var(--muted)' }}>Fixing QSO {editing.n}. Enter saves, Esc cancels.</div>}
            <button type="submit" hidden>Log</button>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              {KEYS.map(([k, label, text]) => (
                <button key={k} type="button" className="ss-btn fk" title={text} onClick={() => fkey(k, text)}><span className="ss-label">{k}</span><span style={{ fontSize: 13, fontWeight: 500 }}>{label}</span></button>
              ))}
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>You send: <span className="m">{sentText || 'nothing set'}</span>. F-keys key CW on the radio, Esc stops and clears.</div>
          </form>

          <section className="ss-panel" aria-label="Contest log" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', padding: '12px 14px 6px', gap: 8, flexWrap: 'wrap' }}><h2>Log</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Also written to the main logbook, tagged {s.cabrillo}</span></div>
            {view.qsos.length === 0 ? <div className="ss-empty">No QSOs yet. Type a call and press Enter.</div> : (
              <div style={{ overflowX: 'auto', maxHeight: 520, overflowY: 'auto' }}><table className="ss-table ct-t">
                <thead><tr><th>#</th><th>UTC</th><th>Call</th><th>Freq</th><th>Mode</th><th>Sent</th><th>Rcvd</th><th>Mult</th><th>Pts</th><th></th></tr></thead>
                <tbody>
                  {view.qsos.slice(0, 200).map((q) => (
                    <tr key={q.id} style={{ opacity: q.dupe || q.out ? 0.85 : 1 }}>
                      <td className="m" style={{ color: 'var(--muted)' }}>{q.n}</td><td className="m">{hhmmZ(q.ts)}</td><td><CallLink call={q.call} /></td>
                      <td className="m">{q.freq ? rigFreq(q.freq * 1000) : q.band.toLowerCase()}</td><td>{q.mode}</td><td className="m">{exch(d, q.sent, 'sent')}</td><td className="m">{exch(d, q.rcvd, 'rcvd')}</td>
                      <td>{q.out ? <span className="ss-tag ss-warn" title={`Does not count: ${q.out}`}>{q.out.startsWith('deleted') ? 'Deleted' : 'No credit'}</span> : q.problems.length ? <span className="ss-tag ss-warn" title={q.problems.join('; ')} style={{ marginRight: 3 }}>Check</span> : null}{q.dupe ? <span className="ss-tag">Dupe</span> : q.newMults.map((m) => <span key={m} className="ss-tag ss-info" style={{ marginRight: 3 }}>{m.replace(/^[^:]*:/, '')}</span>)}</td><td className="m">{q.points}</td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <button className="ss-btn" type="button" title={q.out?.startsWith('deleted') ? 'Deleted in the logbook. Fix, then Enter, puts it back.' : undefined} style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => { setEditing(q); setCall(q.call); setRcvd(q.rcvd); callRef.current?.focus(); }}>Fix</button>{' '}
                        <button className="ss-btn" type="button" style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => void (async () => { if (await confirmAsk({ title: `Delete ${q.call} (QSO ${q.n})?`, action: 'Delete', danger: true })) await contestApi.remove(id, q.id).then((r) => { setMsg(r.mainLog.startsWith('kept') ? `QSO ${q.n} deleted from the contest log. The main logbook ${r.mainLog.replace('kept: ', 'keeps it: ')}.` : `QSO ${q.n} deleted.`); return reload(); }); })()}>Delete</button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table></div>
            )}
          </section>
        </div>

        <div style={{ flex: '0 1 340px', minWidth: 'min(290px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="ss-panel" aria-label="Rate" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>QSOs per hour</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>UTC</span></div>
            <div role="img" aria-label={`QSOs per hour: ${stats.hourly.map((h) => `${h.hour}Z ${h.qsos}`).join(', ')}`} style={{ display: 'flex', alignItems: 'flex-end', gap: 5, height: 100 }}>
              {stats.hourly.map((h, i) => <div key={h.hour} title={`${h.hour}Z: ${h.qsos}`} style={{ flex: 1, height: Math.max(2, Math.round((h.qsos / maxRate) * 92)), borderRadius: '3px 3px 0 0', background: i === stats.hourly.length - 1 ? 'var(--accent-ink)' : 'var(--worked)' }} />)}
            </div>
            <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}>{[0, 3, 6, 9, 11].map((i) => <span key={i}>{stats.hourly[i]!.hour}</span>)}</div>
          </section>

          <section className="ss-panel" aria-label="Band map" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 2 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 6, flexWrap: 'wrap' }}><h2>{assisted ? `Band map · ${band.toLowerCase()}` : 'Spotting help'}</h2><div style={{ flex: 1 }} />
              {s.endedAt ? <span className="ss-tag">{assisted ? 'Assisted' : 'Not assisted'}</span> : <Seg label="Spotting help" value={assisted ? 'Shown' : 'Hidden'} options={['Hidden', 'Shown'] as const} onChange={(v) => void setHelp(v)} />}</div>
            <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: assisted ? 4 : 0 }}>{assisted ? 'Your entry is in the Assisted category.' : 'Your entry is not assisted, so the band map, the Spots page and spot alerts stay hidden. Show them and the entry becomes Assisted.'}</div>
            {!assisted ? null : bm.error ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Spots unavailable.</div> : !bm.data ? <Loading /> : bm.data.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No spots on {band.toLowerCase()} right now.</div> : bm.data.map((b) => (
              // A row, not a button: the call inside is its own QRZ link. The row puts the call in the entry and tunes.
              <div key={b.call} role="button" tabIndex={0} onClick={() => pickSpot(b)} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); pickSpot(b); } }}
                style={{ display: 'flex', alignItems: 'center', gap: 10, height: 30, borderTop: '1px solid var(--line)', fontSize: 13, color: 'var(--ink)', opacity: b.tag === 'Dupe' ? 0.75 : 1, cursor: 'pointer' }}>
                <span className="m" style={{ fontSize: 12, color: 'var(--muted)', width: 62 }}>{(b.freq / 1000).toFixed(3)}</span>
                <span style={{ flex: 1, minWidth: 0 }}><CallLink call={b.call} freq={b.freq / 1000} mode={b.mode} /></span>
                <span className={b.tag === 'Mult' ? 'ss-tag ss-info' : b.tag === 'New' ? 'ss-tag ss-good' : 'ss-tag'}>{b.tag}</span>
              </div>
            ))}
          </section>

          {d.multName && (
            <section className="ss-panel" aria-label="Needed" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
              <h2>{view.needed ? 'Mults still needed' : 'Multipliers'}</h2>
              {view.needed ? (
                view.needed.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Every one worked.</div>
                  : <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>{view.needed.map((m) => <span key={m} className="ss-tag">{m}</span>)}</div>
              ) : <div style={{ fontSize: 13, color: 'var(--muted)' }}>{d.multName}: {stats.mults} so far. The list is open ended, so there is no needed list.</div>}
            </section>
          )}
        </div>
      </div>
    </div>
  );
}

/** What you send, when the log was started without it: the exchange is worth nothing with a hole in it. */
function SentForm({ id, session, fields, done }: { id: number; session: Session; fields: ContestDef['sent']; done: () => void }) {
  const [v, setV] = useState<Record<string, string>>({});
  const [err, setErr] = useState('');
  const full = fields.every((f) => v[f.key]?.trim());
  return (
    <form className="soft" aria-label="What you send" style={{ fontSize: 13, padding: '10px 14px', display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}
      onSubmit={(e) => { e.preventDefault(); if (full) contestApi.update(id, { sent: { ...session.sent, ...v } }).then(done, (x: Error) => setErr(x.message)); }}>
      <span><b>What do you send?</b> This log has no {fields.map((f) => f.label.toLowerCase()).join(', ')} yet.</span>
      {fields.map((f) => <input key={f.key} className="ss-input m" aria-label={f.label} placeholder={f.label} value={v[f.key] ?? ''} onChange={(e) => setV({ ...v, [f.key]: e.target.value.toUpperCase() })} style={{ width: 110 }} />)}
      <button className="ss-btn" disabled={!full}>Save</button>
      {err && <span role="alert">{err}</span>}
    </form>
  );
}

function Logging({ onLogging }: { onLogging: (on: boolean) => void }) {
  const list = useLoad(() => contestApi.sessions(), []);
  const [start, setStart] = useQueryState('start', '');
  const [pick, setPick] = useState<number | null>(null);
  const [fresh, setFresh] = useState(false);
  const active = useMemo(() => list.data?.find((s) => !s.endedAt), [list.data]);
  useEffect(() => { if (start) setPick(null); }, [start]);
  // Picked in the calendar: its own running log if there is one, else a new log
  const same = start ? list.data?.find((s) => !s.endedAt && s.title === start) : undefined;
  const id = pick ?? (start ? same?.id ?? null : fresh ? null : active?.id ?? null);
  useEffect(() => { onLogging(id !== null && !list.data?.find((s) => s.id === id)?.endedAt); }, [id, list.data]); // eslint-disable-line react-hooks/exhaustive-deps
  if (list.error) return <Failed error={list.error} retry={list.reload} />;
  if (!list.data) return <Loading />;
  const past = list.data.filter((s) => s.endedAt);
  return (
    <>
      <div id="contest-log" style={{ display: 'flex', flexDirection: 'column', gap: 16, scrollMarginTop: 70 }}>
      {start && !id && active && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13, display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}><span style={{ flex: '1 1 220px' }}>Your {active.title} log is still running.</span><button type="button" className="ss-btn" onClick={() => setStart('')}>Back to it</button></div>}
      {id ? <Logger key={id} id={id} onEnded={() => { setPick(null); setFresh(true); setStart(''); list.reload(); }} />
        : <NewSession key={start} startTitle={start || undefined} onMade={(s) => { setFresh(false); setPick(s.id); setStart(''); list.reload(); }} />}
      </div>
      {past.length > 0 && (
        <section className="ss-panel" aria-label="Earlier contests" style={{ padding: '12px 16px', display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
          <span className="ss-label">Earlier</span>
          {past.slice(0, 8).map((s) => <button key={s.id} type="button" className="ss-btn" onClick={() => { setStart(''); setPick(s.id); }} style={{ height: 28, fontSize: 12 }}>{s.title} · {s.startedAt.slice(0, 10)} · {s.qsos ?? 0} QSOs</button>)}
          {id && <button type="button" className="ss-btn" onClick={() => { setStart(''); setPick(null); setFresh(true); }} style={{ height: 28, fontSize: 12 }}>New contest</button>}
        </section>
      )}
    </>
  );
}

export default function Contest() {
  // while a log is open the calendar is out of the way
  const [logging, setLogging] = useState(false);
  const [cal, setCal] = useState(false);
  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Contest</h1><div style={{ flex: 1 }} />
        {logging && <button type="button" className="ss-btn" aria-expanded={cal} onClick={() => setCal(!cal)}>{cal ? 'Hide the calendar' : 'Contest calendar'}</button>}
      </header>
      {(!logging || cal) && <Calendar />}
      <Logging onLogging={setLogging} />
      <style>{`
        .ct-t th { padding: 7px 12px; } .ct-t td { padding: 7px 12px; }
        @media (max-width: 1000px) { .ct-stats { grid-template-columns: repeat(3, minmax(0, 1fr)) !important; } }
        @media (max-width: 560px) { .ct-stats { grid-template-columns: repeat(2, minmax(0, 1fr)) !important; } .ct-entry { grid-template-columns: minmax(0,1fr) minmax(0,1fr) !important; } .ct-entry > label:first-child { grid-column: 1 / -1; } }
      `}</style>
    </>
  );
}
