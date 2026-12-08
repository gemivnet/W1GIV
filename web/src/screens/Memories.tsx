// Memories: one channel library, pushed to every radio. Sample data in local state until rig control exists.
import { useRef, useState, type DragEvent } from 'react';
import { PageHeader, Sample, Seg } from '../components/ui';
import { DEFAULT_RADIO, DEFAULT_SELECTED, GROUPS, LIBRARY, MODES, RADIOS, RADIO_KEYS, initialSlots, type MemEntry, type Slot, type SlotState } from '../sample/memories';

const CHIP: Record<SlotState, string> = { Synced: 'chip ok', Changed: 'chip warn', New: 'chip warn', Local: 'chip info', Removed: 'chip bad' };
const PENDING = (s: Slot) => s.st === 'Changed' || s.st === 'New' || s.st === 'Removed';
const blank = { n: '', f: '', mode: 'FM', off: '', tone: '', group: 'Simplex' };

/** Minimal CHIRP CSV reader: Name, Frequency, Duplex, Offset, Tone, rToneFreq, Mode. */
function parseChirp(text: string): Omit<MemEntry, 'id' | 'radios'>[] {
  const lines = text.split(/\r?\n/).filter((l) => l.trim());
  if (lines.length < 2) return [];
  const split = (l: string) => l.split(',').map((c) => c.trim().replace(/^"|"$/g, ''));
  const head = split(lines[0]!).map((h) => h.toLowerCase());
  const col = (row: string[], name: string) => row[head.indexOf(name)] ?? '';
  return lines.slice(1).map(split).flatMap((row) => {
    const f = Number(col(row, 'frequency'));
    if (!f) return [];
    const dup = col(row, 'duplex');
    const off = Number(col(row, 'offset'));
    const tone = col(row, 'tone') ? col(row, 'rtonefreq') : '';
    const mode = col(row, 'mode') === 'NFM' ? 'FM' : col(row, 'mode') || 'FM';
    return [{
      n: col(row, 'name') || `${f.toFixed(3)}`, f: f.toFixed(3), mode,
      off: (dup === '+' || dup === '-') && off ? `${dup === '-' ? '−' : '+'}${off}` : '',
      tone: tone ? Number(tone).toFixed(1) : '', group: dup === '+' || dup === '-' ? 'Repeaters' : 'Simplex',
    }];
  });
}

export default function Memories() {
  const [lib, setLib] = useState<MemEntry[]>(LIBRARY);
  const [slots, setSlots] = useState<Record<string, Slot[]>>(initialSlots);
  const [lastRead, setLastRead] = useState<Record<string, string>>(() => Object.fromEntries(RADIOS.map((r) => [r.key, r.lastRead])));
  const [radio, setRadio] = useState(DEFAULT_RADIO);
  const [group, setGroup] = useState('All');
  const [selId, setSel] = useState<string | null>(DEFAULT_SELECTED);
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState(blank);
  const [note, setNote] = useState('');
  const [dropping, setDropping] = useState(false);
  const file = useRef<HTMLInputElement>(null);

  const r = RADIOS.find((x) => x.key === radio)!;
  const rs = slots[radio] ?? [];
  const pending = rs.filter(PENDING).length;
  const used = rs.filter((s) => s.st !== 'Removed').length;
  const rows = group === 'All' ? lib : lib.filter((e) => e.group === group);
  const sel = lib.find((e) => e.id === selId);
  const inRadios = (e: MemEntry) => (RADIO_KEYS.every((k) => e.radios.includes(k)) ? `All ${RADIO_KEYS.length}` : e.radios.join(', '));

  function assign(id: string, key = radio) {
    const e = lib.find((x) => x.id === id);
    if (!e) return;
    const cur = slots[key] ?? [];
    const existing = cur.find((s) => s.entry === id);
    if (existing && existing.st !== 'Removed') { setNote(`${e.n} is already in ${RADIOS.find((x) => x.key === key)!.name} on channel ${String(existing.ch).padStart(3, '0')}.`); return; }
    const taken = new Set(cur.filter((s) => s.st !== 'Removed' || s.entry === id).map((s) => s.ch));
    let ch = existing?.ch ?? 1;
    if (!existing) while (taken.has(ch)) ch++;
    const slot: Slot = { ch, entry: id, n: e.n, f: e.f, st: existing ? 'Changed' : 'New' };
    setSlots({ ...slots, [key]: [...cur.filter((s) => s.ch !== ch), slot].sort((a, b) => a.ch - b.ch) });
    setLib(lib.map((x) => (x.id === id && !x.radios.includes(key) ? { ...x, radios: [...x.radios, key] } : x)));
    setNote('');
  }
  function remove(id: string) {
    setLib(lib.filter((e) => e.id !== id));
    setSlots(Object.fromEntries(Object.entries(slots).map(([k, list]) => [k, list.map((s) => (s.entry === id ? { ...s, st: 'Removed' as const } : s))])));
    if (selId === id) setSel(null);
  }
  function add() {
    const f = Number(draft.f);
    if (!draft.n.trim() || !f) return;
    const id = `m${Date.now()}`;
    const off = draft.off.trim().replace(/^-/, '−');
    setLib([...lib, { id, n: draft.n.trim(), f: f.toFixed(3), mode: draft.mode, off, tone: draft.tone.trim(), group: draft.group, radios: [] }]);
    setSel(id); setAdding(false); setDraft(blank);
    if (group !== 'All' && group !== draft.group) setGroup('All');
  }
  async function importCsv(f: File) {
    const got = parseChirp(await f.text());
    const stamp = Date.now();
    setLib((x) => [...x, ...got.map((e, i) => ({ ...e, id: `c${stamp}-${i}`, radios: [] }))]);
    setNote(got.length ? `${f.name}: ${got.length} entries added to the library.` : `${f.name}: no channels found. Expected a CHIRP CSV export.`);
    if (file.current) file.current.value = '';
  }
  function write() {
    setSlots({ ...slots, [radio]: rs.filter((s) => s.st !== 'Removed').map((s) => (s.st === 'Changed' || s.st === 'New' ? { ...s, st: 'Synced' } : s)) });
    setLastRead({ ...lastRead, [radio]: 'just now' });
  }
  function onDrop(e: DragEvent) {
    e.preventDefault(); setDropping(false);
    const id = e.dataTransfer.getData('text/plain');
    if (id) assign(id);
  }

  const groupLinks = [['All', lib.length] as const, ...GROUPS.map((g) => [g, lib.filter((e) => e.group === g).length] as const)];
  const shownSlots = [...rs, ...(used < r.capacity ? [{ ch: Math.max(0, ...rs.map((s) => s.ch)) + 1, n: 'Empty', f: '', st: '' as const }] : [])];

  return (
    <>
      <PageHeader title="Memories" sub="One library, pushed to every radio">
        <Sample what="Radio memory sync" />
        <input ref={file} type="file" accept=".csv,text/csv" hidden onChange={(e) => e.target.files?.[0] && importCsv(e.target.files[0])} />
        <button className="btn" onClick={() => file.current?.click()}>Import CHIRP CSV</button>
        <button className="btn bp" onClick={() => setAdding(true)}>New entry</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <nav aria-label="Library groups" style={{ flex: '0 0 180px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="lbl" style={{ padding: '0 10px 6px' }}>LIBRARY</span>
          {groupLinks.map(([g, c]) => (
            <a key={g} href={`#${g.toLowerCase()}`} aria-current={g === group ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setGroup(g); }}
              style={{ display: 'flex', alignItems: 'center', height: 32, padding: '0 10px', borderRadius: 7, textDecoration: 'none', color: 'var(--ink)', fontSize: 13, fontWeight: g === group ? 600 : 500, background: g === group ? '#E3E3E8' : 'transparent' }}>
              <span style={{ flex: 1 }}>{g}</span><span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{c}</span>
            </a>
          ))}
        </nav>

        <section className="card" aria-label="Library entries" style={{ flex: '1 1 480px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>{group === 'All' ? 'All entries' : group}</h2><div style={{ flex: 1 }} />
            <span style={{ fontSize: 12, color: 'var(--muted)' }}>Drag rows onto a radio to assign</span>
          </div>
          {adding && (
            <form onSubmit={(e) => { e.preventDefault(); add(); }} style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'flex-end', padding: '8px 14px 12px', borderBottom: '1px solid var(--line2)' }}>
              <label style={{ flex: '2 1 160px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">NAME</span><input className="inp" autoFocus value={draft.n} onChange={(e) => setDraft({ ...draft, n: e.target.value })} /></label>
              <label style={{ flex: '1 1 90px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">FREQ (MHZ)</span><input className="inp m" inputMode="decimal" value={draft.f} onChange={(e) => setDraft({ ...draft, f: e.target.value })} placeholder="146.520" /></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">MODE</span>
                <select className="inp" value={draft.mode} onChange={(e) => setDraft({ ...draft, mode: e.target.value })}>{MODES.map((m) => <option key={m}>{m}</option>)}</select></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">OFFSET</span><input className="inp m" value={draft.off} onChange={(e) => setDraft({ ...draft, off: e.target.value })} placeholder="+0.6" /></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">TONE</span><input className="inp m" value={draft.tone} onChange={(e) => setDraft({ ...draft, tone: e.target.value })} placeholder="100.0" /></label>
              <label style={{ flex: '1 1 110px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">GROUP</span>
                <select className="inp" value={draft.group} onChange={(e) => setDraft({ ...draft, group: e.target.value })}>{GROUPS.map((g) => <option key={g}>{g}</option>)}</select></label>
              <button type="button" className="btn" onClick={() => { setAdding(false); setDraft(blank); }}>Cancel</button>
              <button type="submit" className="btn bp" disabled={!draft.n.trim() || !Number(draft.f)}>Add</button>
            </form>
          )}
          {sel && (
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', margin: '4px 14px 8px', background: '#F3F8FE', border: '1px solid #D6E8FB', borderRadius: 10, padding: '5px 6px 5px 12px', fontSize: 13 }}>
              <span style={{ fontWeight: 600, flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{sel.n}</span>
              <button className="btn" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => assign(sel.id)}>Add to {r.key}</button>
              <button className="btn br" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => remove(sel.id)}>Remove</button>
              <button className="btn" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => setSel(null)}>Clear</button>
            </div>
          )}
          <div style={{ overflowX: 'auto' }}>
            {rows.length === 0 ? <div className="empty">No entries in {group}.</div> : (
              <table>
                <thead><tr><th>Name</th><th>Freq</th><th>Mode</th><th>Offset</th><th>Tone</th><th>In radios</th></tr></thead>
                <tbody>
                  {rows.map((e) => (
                    <tr key={e.id} className="click" draggable aria-selected={e.id === selId} tabIndex={0}
                      onDragStart={(ev) => { ev.dataTransfer.setData('text/plain', e.id); ev.dataTransfer.effectAllowed = 'copy'; }}
                      onClick={() => setSel(e.id === selId ? null : e.id)}
                      onKeyDown={(ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); setSel(e.id === selId ? null : e.id); } }}
                      style={{ background: e.id === selId ? '#F3F8FE' : 'transparent' }}>
                      <td style={{ fontWeight: 500 }}>{e.n}</td><td className="m">{e.f}</td><td>{e.mode}</td><td className="m">{e.off}</td><td className="m">{e.tone}</td>
                      <td style={{ color: 'var(--muted)', fontSize: 12 }}>{inRadios(e)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </section>

        <section className="card" aria-label="Radio memory" onDragOver={(e) => { e.preventDefault(); setDropping(true); }} onDragLeave={() => setDropping(false)} onDrop={onDrop}
          style={{ flex: '0 1 380px', minWidth: 'min(320px, 100%)', padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12, outline: dropping ? '2px dashed var(--blue)' : undefined, outlineOffset: -4 }}>
          <Seg label="Radio" value={radio} options={RADIO_KEYS} onChange={setRadio} />
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <h2>{r.name}</h2><div style={{ flex: 1 }} />
            {pending ? <span className="chip warn">{pending} pending</span> : <span className="chip ok">In sync</span>}
          </div>
          <div style={{ fontSize: 12, color: 'var(--muted)' }}>Last read from radio {lastRead[radio]} · {r.capacity} channels · {used} used</div>
          <div style={{ display: 'flex', flexDirection: 'column' }}>
            {shownSlots.map((s) => (
              <div key={s.ch} style={{ display: 'flex', alignItems: 'center', gap: 10, height: 34, borderTop: '1px solid var(--line2)', fontSize: 13 }}>
                <span className="m" style={{ width: 26, color: 'var(--muted)', fontSize: 12 }}>{String(s.ch).padStart(3, '0')}</span>
                <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', fontWeight: 500, color: s.n === 'Empty' && !s.st ? 'var(--muted)' : 'var(--ink)', textDecoration: s.st === 'Removed' ? 'line-through' : undefined }}>{s.n}</span>
                <span className="m" style={{ fontSize: 12, color: 'var(--ink2)' }}>{s.f}</span>
                {s.st ? <span className={CHIP[s.st]} style={{ width: 64, justifyContent: 'center' }}>{s.st}</span> : <span style={{ width: 64 }} />}
              </div>
            ))}
          </div>
          <div style={{ display: 'flex', gap: 8 }}>
            <button className="btn" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setLastRead({ ...lastRead, [radio]: 'just now' })}>Read from radio</button>
            <button className="btn bp" style={{ flex: 1, justifyContent: 'center' }} disabled={!pending} onClick={write}>{pending ? `Write ${pending} change${pending === 1 ? '' : 's'}` : 'Nothing to write'}</button>
          </div>
        </section>
      </div>
    </>
  );
}
