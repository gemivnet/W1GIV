// Scanner: a scan runs on the server (/api/scanner), stepping a rig through memory groups or a frequency range over
// rigctld and stopping on signal. This page starts and steers it, shows what it hears and the hit log.
import { useEffect, useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { fmtS, rigsApi, rigControlWhy } from '../api/rigs';
import { running, scannerApi, type ScanHit, type ScannerView } from '../api/scanner';
import { Failed, Loading, Seg, useConfirm, useNotes } from '../components/ui';
import { Link, useRouter } from '../router';

type SortKey = 'at' | 'name' | 'freq' | 'seconds' | 'peak';
const mhz = (hz: number) => (hz / 1e6).toFixed(hz % 1000 ? 4 : 3);
const dur = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
const STATUS: Record<string, { label: string; cls: string }> = {
  scanning: { label: 'Scanning', cls: 'ss-tag ss-info' }, holding: { label: 'Signal', cls: 'ss-tag ss-good' }, paused: { label: 'Paused', cls: 'ss-tag ss-warn' },
  stopped: { label: 'Stopped', cls: 'ss-tag' }, error: { label: 'Stopped on an error', cls: 'ss-tag ss-bad' },
};

function useScanner() {
  const [v, setV] = useState<ScannerView>();
  const [err, setErr] = useState<Error>();
  const load = () => scannerApi.get().then((x) => { setV(x); setErr(undefined); }, (e: Error) => setErr(e));
  const live = running(v?.scan);
  useEffect(() => { void load(); const t = setInterval(load, live ? 700 : 5000); return () => clearInterval(t); }, [live]);
  return { v, err, load };
}

function Setup({ lists, onStarted }: { lists: ScannerView['lists']; onStarted: () => void }) {
  const rigs = useLoad(() => rigsApi.list(), []);
  const [rig, setRig] = useState<number | ''>('');
  const [src, setSrc] = useState<'memories' | 'range'>('memories');
  const [groups, setGroups] = useState<Set<string>>(new Set());
  const [range, setRange] = useState({ from: '146.400', to: '147.600', step: '15', mode: 'FM' });
  const [threshold, setThreshold] = useState(-30);
  const [dwell, setDwell] = useState('250');
  const [hang, setHang] = useState('2');
  const [err, setErr] = useState('');
  const ctl = (rigs.data ?? []).filter((r) => r.control === 'rigctld');
  useEffect(() => { if (rig === '' && ctl.length) setRig((ctl.find((r) => r.active) ?? ctl[0]!).id); }, [ctl.length]);
  const why = ctl.length ? rigControlWhy(ctl.find((r) => r.id === rig)) : '';
  const nothing = src === 'memories' ? groups.size === 0
    : !(Number(range.from) > 0 && Number(range.to) > Number(range.from) && Number(range.step) > 0);
  async function start(e: FormEvent) {
    e.preventDefault();
    try {
      await scannerApi.start({
        rig: rig === '' ? undefined : rig, threshold, dwellMs: Number(dwell), hangS: Number(hang),
        ...(src === 'range' ? { range: { fromHz: Math.round(Number(range.from) * 1e6), toHz: Math.round(Number(range.to) * 1e6), stepHz: Math.round(Number(range.step) * 1000), mode: range.mode } } : { groups: [...groups] }),
      });
      setErr(''); onStarted();
    } catch (x) { setErr((x as Error).message); }
  }
  const lbl = (t: string, el: React.ReactNode, w = 120) => <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: `1 1 ${w}px`, minWidth: 0 }}><span className="ss-label">{t}</span>{el}</label>;
  return (
    <form className="ss-panel" aria-label="Start a scan" onSubmit={start} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2>Start a scan</h2>
        <Seg label="Scan" value={src} options={[{ value: 'memories', label: 'Memory groups' }, { value: 'range', label: 'Frequency range' }]} onChange={setSrc} />
        <div style={{ flex: 1 }} />
        {rigs.error ? <span style={{ fontSize: 12, color: 'var(--muted)' }}>Rigs unavailable</span> : ctl.length === 0 && rigs.data ? (
          <span style={{ fontSize: 12, color: 'var(--muted)' }}>No rig is under rig control. Set one up on the <Link to="/rigs">Rigs</Link> page.</span>
        ) : (
          <select className="ss-input" aria-label="Rig" value={rig} onChange={(e) => setRig(Number(e.target.value))} style={{ width: 'auto' }}>{ctl.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</select>
        )}
      </div>
      {src === 'memories' ? (
        lists.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No memories yet. Add channels on the <Link to="/memories">Memories</Link> page; each group becomes a scan list.</div> : (
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(220px, 1fr))', gap: 8 }}>
            {lists.map((l) => (
              <label className="ss-check" key={l.group} style={{ display: 'flex', gap: 10, alignItems: 'flex-start', padding: '10px 12px', borderRadius: 10, border: '1px solid var(--line)', background: groups.has(l.group) ? 'var(--accent-soft)' : 'var(--surface)', cursor: l.channels ? 'pointer' : 'default', opacity: l.channels ? 1 : 0.55 }}>
                <input type="checkbox" disabled={!l.channels} checked={groups.has(l.group)} onChange={(e) => { const n = new Set(groups); if (e.target.checked) n.add(l.group); else n.delete(l.group); setGroups(n); }} />
                <span style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  <span style={{ fontWeight: 600, fontSize: 13 }}>{l.group || 'Ungrouped'}</span>
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>{l.channels} channel{l.channels === 1 ? '' : 's'} · {mhz(l.lo)} to {mhz(l.hi)}{l.skipped ? ` · ${l.skipped} digital left out` : ''}</span>
                </span>
              </label>
            ))}
          </div>
        )
      ) : (
        <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
          {lbl('From MHz', <input className="ss-input m" value={range.from} onChange={(e) => setRange({ ...range, from: e.target.value })} />)}
          {lbl('To MHz', <input className="ss-input m" value={range.to} onChange={(e) => setRange({ ...range, to: e.target.value })} />)}
          {lbl('Step kHz', <input className="ss-input m" value={range.step} onChange={(e) => setRange({ ...range, step: e.target.value })} />, 90)}
          {lbl('Mode', <select className="ss-input" value={range.mode} onChange={(e) => setRange({ ...range, mode: e.target.value })}>{['FM', 'AM', 'USB', 'LSB', 'CW', 'WFM'].map((m) => <option key={m}>{m}</option>)}</select>, 90)}
        </div>
      )}
      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-end' }}>
        {lbl(`Stop at ${fmtS(threshold)} (${threshold < 0 ? `${-threshold} dB below S9` : threshold > 0 ? `${threshold} dB over S9` : 'S9'})`, <input type="range" min={-54} max={30} step={6} value={threshold} onChange={(e) => setThreshold(Number(e.target.value))} />, 220)}
        {lbl('Listen per channel (ms)', <input className="ss-input m" value={dwell} onChange={(e) => setDwell(e.target.value)} />, 110)}
        {lbl('Hang time (s)', <input className="ss-input m" value={hang} onChange={(e) => setHang(e.target.value)} />, 90)}
        <button className="ss-btn ss-btn-primary" type="submit" disabled={ctl.length === 0 || !!why || nothing}>Start scanning</button>
      </div>
      {why && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{why}</div>}
      <div style={{ fontSize: 12, color: 'var(--muted)' }}>The scan runs on the server and keeps going with this page closed. It retunes the radio, so stop it before you operate.</div>
      {err && <div role="alert" className="ss-tag ss-bad" style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{err}</div>}
    </form>
  );
}

function NowHearing({ v, reload }: { v: ScannerView; reload: () => void }) {
  const s = v.scan!;
  const [err, setErr] = useState('');
  const act = (p: Promise<unknown>) => p.then(() => { setErr(''); reload(); }, (e: Error) => setErr(e.message));
  const st = STATUS[s.status] ?? STATUS.stopped!;
  const live = running(s);
  const held = s.since ? Math.round((Date.now() - Date.parse(s.since)) / 1000) : 0;
  // one bar per channel (a long range is folded into at most 120 bars, each its loudest channel)
  const per = Math.max(1, Math.ceil(s.channels.length / 120));
  const bars = Array.from({ length: Math.ceil(s.channels.length / per) }, (_, i) => {
    const chunk = s.channels.slice(i * per, (i + 1) * per);
    const db = Math.max(-60, ...chunk.map((c) => s.levels[c.freq]?.db ?? -60));
    return { db, hot: chunk.some((c) => c.freq === s.current?.freq), locked: chunk.every((c) => s.lockouts.includes(c.freq)), label: chunk[0]!.name };
  });
  return (
    <section className="ss-panel" aria-label="Now hearing" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2>Now hearing</h2><span className={st.cls}>{st.label}</span>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{s.label} · {s.channels.length} channels · stop at {fmtS(s.threshold)}</span>
        <div style={{ flex: 1 }} />
        {live && (s.status === 'paused' ? <button className="ss-btn" type="button" onClick={() => act(scannerApi.resume())}>Resume</button> : <button className="ss-btn" type="button" onClick={() => act(scannerApi.pause())}>Hold</button>)}
        {live && <button className="ss-btn" type="button" onClick={() => act(scannerApi.skip())}>Skip</button>}
        {live && <button className="ss-btn" type="button" onClick={() => act(scannerApi.lockout())}>Lock out</button>}
        {live ? <button className="ss-btn ss-btn-primary" type="button" onClick={() => act(scannerApi.stop())}>Stop</button> : null}
      </div>
      {s.current && (
        <div style={{ display: 'flex', alignItems: 'baseline', gap: 14, flexWrap: 'wrap' }}>
          {s.source === 'range' ? <span className="m" style={{ fontSize: 26, fontWeight: 700 }}>{mhz(s.current.freq)} MHz</span> : <>
            <span style={{ fontSize: 26, fontWeight: 700 }}>{s.current.name}</span>
            <span className="m" style={{ fontSize: 20, color: 'var(--ink-2)' }}>{mhz(s.current.freq)} MHz</span>
          </>}
          <span className="ss-tag">{s.current.mode}</span>
          {s.level !== null && <span className="m" style={{ fontSize: 14 }}>{fmtS(s.level)}</span>}
          {s.status === 'holding' && <span className="m" style={{ fontSize: 14, color: 'var(--muted)' }}>for {dur(held)}</span>}
        </div>
      )}
      {(s.tx || s.note) && live && <div role="status" className={s.tx ? 'ss-tag ss-warn' : 'ss-tag'} style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{s.tx ? `Holding while you transmit.${s.note ? ` ${s.note}` : ''}` : s.note}</div>}
      {(s.untunable?.length ?? 0) > 0 && (() => {
        const out = s.untunable!.filter((u) => u.why === 'coverage'), ref = s.untunable!.filter((u) => u.why === 'refused');
        const names = (l: typeof out) => l.slice(0, 6).map((u) => u.name).join(', ') + (l.length > 6 ? ` and ${l.length - 6} more` : '');
        return <div role="status" style={{ fontSize: 12, color: 'var(--muted)' }}>
          {out.length > 0 && <div>Left out, outside this radio's coverage: {names(out)}.</div>}
          {ref.length > 0 && <div>Locked out, the radio would not tune them: {names(ref)}.</div>}
        </div>;
      })()}
      {s.error && <div role="alert" className="ss-tag ss-bad" style={{ height: 'auto', padding: '5px 10px', whiteSpace: 'normal', alignSelf: 'flex-start' }}>{s.error}</div>}
      <div role="img" aria-label={`Signal per channel, ${bars.length} bars`} style={{ display: 'flex', alignItems: 'flex-end', gap: 2, height: 90, borderBottom: '1px solid var(--line)' }}>
        {bars.map((b, i) => (
          <div key={i} title={`${b.label}: ${b.db <= -60 ? 'not read yet' : fmtS(b.db)}${b.locked ? ' · locked out' : ''}`}
            style={{ flex: 1, minWidth: 1, height: `${Math.max(3, Math.round(((b.db + 60) / 90) * 100))}%`, borderRadius: '2px 2px 0 0', background: b.locked ? 'var(--line)' : b.hot ? 'var(--accent-ink)' : b.db >= s.threshold ? 'var(--data-green)' : 'var(--worked)' }} />
        ))}
      </div>
      <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', fontSize: 12, color: 'var(--muted)' }}>
        <span>{s.steps} steps · {s.hits} hits since {new Date(s.startedAt).toLocaleTimeString()}</span>
        {s.lockouts.length > 0 && <span>{s.lockouts.length} locked out: {s.lockouts.slice(0, 6).map(mhz).join(', ')}{s.lockouts.length > 6 ? '…' : ''} <button type="button" onClick={() => act(scannerApi.clearLockouts())} className="linkbtn" aria-label="Clear the lockouts">Clear</button></span>}
      </div>
      {err && <div role="alert" style={{ fontSize: 12, color: 'var(--warn-ink)' }}>{err}</div>}
    </section>
  );
}

function Hits({ hits, scanning, onClear }: { hits: ScanHit[]; scanning: boolean; onClear: () => void }) {
  const confirm = useConfirm(), say = useNotes();
  const { go } = useRouter();
  /** Put the radio on what was heard and open the log form there. Listening only: nothing is keyed. */
  const tune = async (h: ScanHit) => {
    try {
      await rigsApi.set(h.rig, { freq: h.freq, mode: h.mode });
      say(`Radio on ${mhz(h.freq)} MHz ${h.mode}.`, { tone: 'ok' });
      go(`/?freq=${h.freq / 1e6}&mode=${encodeURIComponent(h.mode)}`);
    } catch (e) { say((e as Error).message, { tone: 'bad' }); }
  };
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: 'at', desc: true });
  const sorted = [...hits].sort((a, b) => { const va = a[sort.key] ?? 0, vb = b[sort.key] ?? 0; const c = va < vb ? -1 : va > vb ? 1 : 0; return sort.desc ? -c : c; });
  const th = (key: SortKey, label: string) => (
    <th aria-sort={sort.key === key ? (sort.desc ? 'descending' : 'ascending') : 'none'}>
      <button type="button" onClick={() => setSort((s) => (s.key === key ? { key, desc: !s.desc } : { key, desc: key === 'at' || key === 'seconds' }))} style={{ border: 0, background: 'none', padding: 0, font: 'inherit', color: 'inherit', cursor: 'pointer' }}>{label}{sort.key === key ? (sort.desc ? ' ↓' : ' ↑') : ''}</button>
    </th>
  );
  return (
    <section className="ss-panel" aria-label="Activity" style={{ overflow: 'hidden' }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px' }}><h2>Activity</h2><div style={{ flex: 1 }} />
        {hits.length > 0 && <button className="ss-btn" type="button" style={{ height: 28 }} onClick={() => void confirm({ title: 'Clear the activity log?', body: `${hits.length} stop${hits.length === 1 ? '' : 's'} on a signal will be forgotten. The log of contacts is not touched.`, action: 'Clear', danger: true }).then((yes) => { if (yes) onClear(); })}>Clear</button>}</div>
      {hits.length === 0 ? <div className="ss-empty">Nothing heard yet. Each stop on a signal is logged here with how long it lasted.</div> : (
        <div style={{ overflowX: 'auto', maxHeight: 480, overflowY: 'auto' }}><table className="ss-table">
          <thead><tr>{th('at', 'Local')}{th('name', 'Channel')}{th('freq', 'MHz')}<th>Mode</th>{th('seconds', 'Length')}{th('peak', 'Peak')}<th><span className="ss-sr">Action</span></th></tr></thead>
          <tbody>{sorted.map((h) => (
            <tr key={h.id}><td className="m">{new Date(h.at).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' })}</td>
              <td style={{ fontWeight: 600 }}>{h.name}</td><td className="m">{mhz(h.freq)}</td><td>{h.mode}</td><td className="m">{dur(h.seconds)}</td><td className="m">{h.peak === null ? '' : fmtS(h.peak)}</td>
              <td style={{ textAlign: 'right' }}><button className="ss-btn" type="button" style={{ height: 26, fontSize: 12, padding: '0 9px' }} disabled={scanning} title={scanning ? 'Stop the scan first: it would move the radio away again' : 'Tunes the radio there and opens the log form. It does not transmit.'} aria-label={`Work ${h.name}`} onClick={() => void tune(h)}>Work</button></td></tr>
          ))}</tbody>
        </table></div>
      )}
    </section>
  );
}

export default function Scanner() {
  const { v, err, load } = useScanner();
  const [setup, setSetup] = useState(false);
  const say = useNotes();
  const live = running(v?.scan);
  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Scanner</h1>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>Steps the radio over rig control and stops where it hears something</span>
        <div style={{ flex: 1 }} />
        {v?.scan && !live && !setup && <button className="ss-btn ss-btn-primary" type="button" onClick={() => setSetup(true)}>New scan</button>}
      </header>
      {err && !v ? <div className="ss-panel"><Failed error={err.message} retry={load} /></div> : !v ? <div className="ss-panel"><Loading /></div> : (
        <>
          {(!v.scan || setup) && !live && <Setup lists={v.lists} onStarted={() => { setSetup(false); void load(); }} />}
          {v.scan && <NowHearing v={v} reload={load} />}
          <Hits hits={v.hits} scanning={live} onClear={() => void scannerApi.clearHits().then(() => { say('Activity log cleared.', { tone: 'ok' }); return load(); }, (e: Error) => say(e.message, { tone: 'bad' }))} />
        </>
      )}
    </>
  );
}
