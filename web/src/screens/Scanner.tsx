// Scanner: what the scan is hearing now, the hit log and the scan lists. Sample data until the SDR / rig backend exists.
import { useEffect, useMemo, useState } from 'react';
import { Sample, Seg } from '../components/ui';
import { CHANNELS, HITS, LISTS, SOURCES, SPEC_BARS, SPEC_START, SPEC_STEP, SPEC_TICKS, spectrum, type Hit, type ScanList } from '../sample/scanner';

type SortKey = 't' | 'ch' | 'f' | 'd' | 'src';
const secs = (d: string) => d.split(':').reduce((a, x) => a * 60 + Number(x), 0);
const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
const SORTS: { key: SortKey; label: string }[] = [{ key: 't', label: 'Local' }, { key: 'ch', label: 'Channel' }, { key: 'f', label: 'Freq' }, { key: 'd', label: 'Length' }, { key: 'src', label: 'Source' }];

export default function Scanner() {
  const [src, setSrc] = useState(SOURCES[0]!.key);
  const [lists, setLists] = useState<ScanList[]>(LISTS);
  const [hits, setHits] = useState<Hit[]>(HITS);
  const [cur, setCur] = useState(0);
  const [elapsed, setElapsed] = useState(12);
  const [hold, setHold] = useState(false);
  const [rec, setRec] = useState(false);
  const [locked, setLocked] = useState<Set<string>>(new Set());
  const [playing, setPlaying] = useState<number | null>(null);
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: 't', desc: true });
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState({ n: '', sub: '' });

  const enabled = new Set(lists.filter((l) => l.on).map((l) => l.id));
  const scannable = CHANNELS.map((c, i) => ({ c, i })).filter(({ c }) => enabled.has(c.list) && !locked.has(c.ch));
  const now = scannable.find((x) => x.i === cur) ?? scannable[0];
  const ch = now?.c;
  const list = ch && lists.find((l) => l.id === ch.list);

  useEffect(() => {
    if (hold || !ch) return;
    const t = setInterval(() => setElapsed((s) => s + 1), 1000);
    return () => clearInterval(t);
  }, [hold, ch?.ch]);

  const spec = useMemo(spectrum, []);
  const hot = ch ? Math.floor((Number(ch.f) - SPEC_START) / SPEC_STEP + 1e-6) : -1;

  function logHit() {
    if (!ch) return;
    const t = new Date().toTimeString().slice(0, 8);
    setHits((h) => [{ id: Date.now(), t, ch: ch.ch, f: ch.f, d: clock(elapsed), src }, ...h]);
  }
  function next(skipLocked?: string) {
    const pool = scannable.filter(({ c }) => c.ch !== skipLocked);
    if (!pool.length) return;
    const after = pool.find((x) => x.i > (now?.i ?? -1)) ?? pool[0]!;
    setCur(after.i); setElapsed(0); setHold(false);
  }
  function skip() { logHit(); next(); }
  function lockOut() {
    if (!ch) return;
    logHit();
    setLocked((s) => new Set(s).add(ch.ch));
    next(ch.ch);
  }
  function toggleSort(key: SortKey) { setSort((s) => (s.key === key ? { key, desc: !s.desc } : { key, desc: key === 't' })); }
  function addList() {
    if (!draft.n.trim()) return;
    setLists([...lists, { id: `l${Date.now()}`, n: draft.n.trim(), sub: draft.sub.trim() || 'From Memories', c: 0, on: true }]);
    setDraft({ n: '', sub: '' }); setAdding(false);
  }

  const sorted = [...hits].sort((a, b) => {
    const k = sort.key;
    const va = k === 'd' ? secs(a.d) : k === 'f' ? Number(a.f) : a[k];
    const vb = k === 'd' ? secs(b.d) : k === 'f' ? Number(b.f) : b[k];
    const c = va < vb ? -1 : va > vb ? 1 : 0;
    return sort.desc ? -c : c;
  });
  const note = SOURCES.find((s) => s.key === src)!.note;

  return (
    <>
      {/* Not PageHeader: the source control sits right after the title, as on the canvas. */}
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Scanner</h1>
        <Seg label="Source" value={src} options={SOURCES.map((s) => s.key)} onChange={setSrc} />
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>{note}</span>
        <div style={{ flex: 1 }} />
        <Sample what="Scanner" />
        <button className="btn" onClick={() => setAdding(true)}>New scan list</button>
      </header>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="card" aria-label="Now hearing" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
            {ch ? (
              <div style={{ display: 'flex', alignItems: 'flex-end', gap: 16, flexWrap: 'wrap' }}>
                <div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ width: 8, height: 8, borderRadius: '50%', background: hold ? '#E8A400' : '#28A745' }} />
                    <span className="lbl" aria-live="polite">{hold ? 'HOLD' : 'ACTIVE'} · {clock(elapsed)} · {list?.n.toUpperCase()} LIST{rec ? ' · RECORDING' : ''}</span>
                  </div>
                  <div style={{ fontSize: 30, fontWeight: 700, letterSpacing: '-0.02em', marginTop: 4 }}>{ch.ch}</div>
                  <div className="m" style={{ fontSize: 20, color: 'var(--ink2)' }}>{ch.f} MHz · {ch.mode}</div>
                </div>
                <div style={{ flex: 1 }} />
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button className="btn" aria-pressed={hold} onClick={() => setHold(!hold)}>{hold ? 'Resume' : 'Hold'}</button>
                  <button className="btn" onClick={skip}>Skip</button>
                  <button className="btn" onClick={lockOut}>Lock out</button>
                  <button className={rec ? 'btn br' : 'btn bp'} aria-pressed={rec} onClick={() => setRec(!rec)}>{rec ? 'Stop recording' : 'Record'}</button>
                </div>
              </div>
            ) : (
              <div style={{ fontSize: 14, color: 'var(--muted)' }}>Nothing to scan. Turn on a scan list{locked.size ? ' or clear the lockouts' : ''}.</div>
            )}
            {locked.size > 0 && (
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', fontSize: 12, color: 'var(--muted)', marginTop: -4 }}>
                <span>Locked out: {[...locked].join(', ')}</span>
                <button className="btn" style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => setLocked(new Set())}>Clear lockouts</button>
              </div>
            )}
            <div aria-hidden="true" style={{ position: 'relative', height: 110, borderRadius: 10, background: '#F4F7FB', border: '1px solid #E5EAF2', overflow: 'hidden' }}>
              <div style={{ position: 'absolute', left: 0, right: 0, bottom: 0, height: '100%', display: 'flex', alignItems: 'flex-end', gap: 2, padding: '0 6px' }}>
                {spec.map((b, i) => (
                  <div key={i} style={{ flex: 1, height: `${b.h}%`, background: i === hot ? '#0071E3' : b.peak ? '#7FB2F0' : '#D3DFEE', borderRadius: '1px 1px 0 0' }} />
                ))}
              </div>
            </div>
            <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)', marginTop: -8 }}>
              {SPEC_TICKS.map((t) => <span key={t}>{t}</span>)}
            </div>
            {ch && (hot < 0 || hot >= SPEC_BARS) && <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>{ch.f} MHz is outside this window.</div>}
          </section>

          <section className="card" aria-label="Activity" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', padding: '12px 16px 6px', gap: 8, flexWrap: 'wrap' }}>
              <h2>Activity</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Every hit is timestamped and recorded</span>
            </div>
            <div style={{ overflowX: 'auto' }}>
              <table>
                <thead><tr>
                  {SORTS.map((s) => (
                    <th key={s.key} aria-sort={sort.key === s.key ? (sort.desc ? 'descending' : 'ascending') : undefined} style={{ padding: 0 }}>
                      <button type="button" onClick={() => toggleSort(s.key)} style={{ all: 'unset', cursor: 'pointer', display: 'block', padding: '8px 12px' }}>
                        {s.label}{sort.key === s.key ? (sort.desc ? ' ↓' : ' ↑') : ''}
                      </button>
                    </th>
                  ))}
                  <th />
                </tr></thead>
                <tbody>
                  {sorted.map((h) => (
                    <tr key={h.id}>
                      <td className="m">{h.t}</td><td style={{ fontWeight: 500 }}>{h.ch}</td><td className="m">{h.f}</td><td className="m">{h.d}</td>
                      <td style={{ color: 'var(--muted)' }}>{h.src}</td>
                      <td>
                        <button className="btn" style={{ height: 28, padding: '0 10px' }} aria-label={`${playing === h.id ? 'Stop' : 'Play'} recording of ${h.ch} at ${h.t}`} aria-pressed={playing === h.id}
                          onClick={() => setPlaying(playing === h.id ? null : h.id)}>
                          {playing === h.id
                            ? <svg width="10" height="10" viewBox="0 0 24 24" fill="var(--ink)" aria-hidden="true"><path d="M5 5h14v14H5z" /></svg>
                            : <svg width="10" height="10" viewBox="0 0 24 24" fill="var(--ink)" aria-hidden="true"><path d="M6 4l14 8-14 8z" /></svg>}
                          {playing === h.id ? 'Stop' : 'Play'}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </section>
        </div>

        <style>{`@media (max-width: 820px) { .sc-lists { flex: 1 1 100% !important; } }`}</style>
        <section className="card sc-lists" aria-label="Scan lists" style={{ flex: '0 1 340px', minWidth: 'min(290px, 100%)', padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 4 }}>
          <div style={{ display: 'flex', alignItems: 'center', marginBottom: 6 }}><h2>Scan lists</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>From Memories</span></div>
          {adding && (
            <form onSubmit={(e) => { e.preventDefault(); addList(); }} style={{ display: 'flex', flexDirection: 'column', gap: 8, padding: '10px 0', borderTop: '1px solid var(--line2)' }}>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">NAME</span><input className="inp" autoFocus value={draft.n} onChange={(e) => setDraft({ ...draft, n: e.target.value })} /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">DESCRIPTION</span><input className="inp" value={draft.sub} onChange={(e) => setDraft({ ...draft, sub: e.target.value })} /></label>
              <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                <button type="button" className="btn" onClick={() => setAdding(false)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={!draft.n.trim()}>Add list</button>
              </div>
            </form>
          )}
          {lists.map((l) => (
            <label key={l.id} style={{ display: 'flex', alignItems: 'center', gap: 10, minHeight: 44, borderTop: '1px solid var(--line2)', fontSize: 13 }}>
              <input type="checkbox" checked={l.on} onChange={() => setLists(lists.map((x) => (x.id === l.id ? { ...x, on: !x.on } : x)))} />
              <div style={{ flex: 1 }}><div style={{ fontWeight: 600 }}>{l.n}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{l.sub}</div></div>
              <span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{l.c} ch</span>
            </label>
          ))}
          <div style={{ marginTop: 10, background: '#F5F5F7', borderRadius: 10, padding: '10px 12px', fontSize: 12, color: 'var(--ink2)', lineHeight: 1.5 }}>Rig-driven lists are written to the radio's own scan banks. SDR lists scan here and leave your rigs free.</div>
        </section>
      </div>
    </>
  );
}
