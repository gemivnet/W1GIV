// Memories: one channel library (database), planned per radio, CHIRP CSV in and out through the backend.
// Write to radio / Read from radio run as a job on the server over rigctld (radio-memories.ts).
import { useEffect, useRef, useState, type DragEvent, type FormEvent } from 'react';
import { useLoad } from '../api';
import { PageHeader, Seg, Loading, Failed, useConfirm, useNarrow, useNotes } from '../components/ui';
import { useQueryState } from '../router';
import { channelLabel, parseMhz, radioApi, rigsApi, rigControlWhy, fmtMhz, fmtOffset, toneText, distText, dcs3, CROSS_MODES, type Memory, type MemoryInput, type RadioJob, type Rig, type Channel } from '../api/rigs';

// Categories in the order the page lists them; any other category follows
const GROUPS = ['Repeaters', 'Simplex', 'Ham HF', 'HF nets', 'Satellites', 'Public safety', 'Interop', 'Public service', 'Federal', 'Utilities',
  'Airports', 'Military air', 'Air shows', 'HF air', 'HF military', 'HF marine', 'Railroad', 'Marine', 'Weather', 'Time signals', 'GMRS/FRS', 'MURS',
  'Business', 'Venues', 'Media', 'Events', 'Broadcast AM', 'Broadcast FM', 'Broadcast TV', 'Shortwave', 'Data', 'Nets'];
// NFM is 12.5 kHz FM (most public safety and rail); DV is D-STAR; C4FM, DMR, P25 and NXDN are listen-with-the-right-radio modes;
// DATA and ATSC are not voice (a scan skips them)
const MODES = ['FM', 'NFM', 'AM', 'NAM', 'USB', 'LSB', 'CW', 'CWR', 'RTTY', 'DV', 'C4FM', 'DMR', 'P25', 'NXDN', 'WFM', 'DATA', 'ATSC'];
const TONE_MODES = [['', 'None'], ['Tone', 'Tone (send)'], ['TSQL', 'Tone squelch'], ['DTCS', 'DCS'], ['Cross', 'Cross']] as const;
const DUPLEX = [['', 'Simplex or offset'], ['split', 'Split (own TX)'], ['off', 'Receive only']] as const;
interface Draft {
  n: string; f: string; mode: string; off: string; tone: string; group: string;
  toneMode: string; ctone: string; dtcs: string; rxDtcs: string; pol: string; cross: string; duplex: string; tx: string;
  dataMode: boolean; filter: string; tstep: string; skip: string; dv: string; ur: string; r1: string; r2: string; lat: string; lon: string; site: string; notes: string;
}
const blank: Draft = { n: '', f: '', mode: 'FM', off: '', tone: '', group: 'Simplex', toneMode: '', ctone: '', dtcs: '', rxDtcs: '', pol: '', cross: '', duplex: '', tx: '', dataMode: false, filter: '', tstep: '', skip: '', dv: '', ur: '', r1: '', r2: '', lat: '', lon: '', site: '', notes: '' };
const toDraft = (m: Memory): Draft => ({
  n: m.name, f: fmtMhz(m.freq, m.freq % 1000 ? 4 : 3), mode: m.mode, off: !m.offset || m.duplex === 'split' ? '' : Math.abs(m.offset) >= 100e6 ? String(m.offset) : String(m.offset / 1e6),
  tone: m.tone?.toFixed(1) ?? '', group: m.group, toneMode: m.toneMode, ctone: m.ctone?.toFixed(1) ?? '', dtcs: dcs3(m.dtcs), rxDtcs: dcs3(m.rxDtcs), pol: m.dtcsPolarity, cross: m.crossMode,
  duplex: m.duplex === 'split' || m.duplex === 'off' ? m.duplex : '', tx: m.duplex === 'split' ? fmtMhz(m.freq + m.offset, 4) : '',
  dataMode: m.dataMode, filter: m.filter?.toString() ?? '', tstep: m.tstep?.toString() ?? '', skip: m.skip, dv: m.dvCode?.toString() ?? '', ur: m.urcall, r1: m.rpt1call, r2: m.rpt2call,
  lat: m.lat?.toString() ?? '', lon: m.lon?.toString() ?? '', site: m.site, notes: m.notes,
});
const numOr = (t: string) => (t.trim() ? Number(t.replace(',', '.')) : null);
const fromDraft = (d: Draft): MemoryInput => ({
  name: d.n.trim(), freq: Math.round((parseMhz(d.f) ?? NaN) * 1e6), mode: d.mode,
  // as typed: the server reads the unit (under 100 is MHz, like +0.6 or 5; under 100000 kHz, like 600)
  offset: d.duplex === 'split' ? 0 : Number(d.off.replace('−', '-').replace(',', '.').replace(/\s/g, '') || 0),
  ...(d.duplex === 'split' ? { txFreq: Math.round((parseMhz(d.tx) ?? NaN) * 1e6) } : {}),
  duplex: d.duplex === 'split' || d.duplex === 'off' ? d.duplex : '',
  toneMode: d.toneMode as Memory['toneMode'], tone: numOr(d.tone), ctone: numOr(d.ctone),
  dtcs: d.dtcs.trim() || null, rxDtcs: d.rxDtcs.trim() || null, dtcsPolarity: d.pol, crossMode: d.toneMode === 'Cross' ? d.cross : '',
  dataMode: d.dataMode, filter: numOr(d.filter), tstep: numOr(d.tstep), skip: d.skip as Memory['skip'], dvCode: numOr(d.dv),
  urcall: d.ur, rpt1call: d.r1, rpt2call: d.r2, lat: numOr(d.lat), lon: numOr(d.lon), site: d.site, notes: d.notes, group: d.group,
});
const SORTS = [['cat', 'Category'], ['near', 'Nearest'], ['freq', 'Frequency'], ['name', 'Name']] as const;
const VFILTER = [['all', 'All'], ['none', 'Not checked'], ['rx', 'Heard'], ['txrx', 'Worked'], ['scan', 'Scanner heard']] as const;
const verifiedText = (m: Memory) => (m.verified?.state === 'txrx' ? 'Worked' : m.verified?.state === 'rx' ? 'Heard' : '');
const day = (iso: string) => iso.slice(0, 10);
const radioLabel = (r: Rig) => r.model || r.name;
const fld = (w: string) => ({ flex: `0 1 ${w}`, display: 'flex', flexDirection: 'column' as const, gap: 4 });

/** Write the plan into the radio or read its memories, over rigctld. Disabled with the reason when the radio has no link. */
function RadioLink({ r, planned, onImported }: { r: Rig; planned: number; onImported: (msg: string) => void }) {
  const [job, setJob] = useState<RadioJob | null>(null);
  const [err, setErr] = useState('');
  const running = job?.status === 'running';
  useEffect(() => { setJob(null); setErr(''); void radioApi.job(r.id).then((x) => setJob(x.job), () => {}); }, [r.id]);
  useEffect(() => {
    if (!running) return;
    const t = setInterval(() => void radioApi.job(r.id).then((x) => setJob(x.job), () => {}), 500);
    return () => clearInterval(t);
  }, [running, r.id]);
  const why = rigControlWhy(r);
  const go = (f: (id: number) => Promise<RadioJob>) => { setErr(''); f(r.id).then(setJob, (e: Error) => setErr(e.message)); };
  const failed = job?.kind === 'write' ? job.results.filter((x) => !x.ok) : [];
  const warned = job?.kind === 'write' ? job.results.filter((x) => x.ok && x.warnings.length) : [];
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <button className="btn" style={{ flex: 1, justifyContent: 'center' }} disabled={!!why || running} onClick={() => go(radioApi.read)}>Read from radio</button>
        <button className="btn bp" style={{ flex: 1, justifyContent: 'center' }} disabled={!!why || running || !planned} onClick={() => go(radioApi.write)}>Write to radio</button>
      </div>
      {why && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{why} Export for CHIRP works without it.</div>}
      {err && <div role="alert" style={{ fontSize: 12, color: '#9A3D00' }}>{err}</div>}
      {job && (
        <div role="status" className="soft" style={{ padding: '8px 10px', fontSize: 12, display: 'flex', flexDirection: 'column', gap: 4 }}>
          {running ? (
            <>
              <span>{job.kind === 'write' ? 'Writing' : 'Reading'} channel {job.done + 1} of {job.total}</span>
              <div style={{ height: 4, background: 'var(--line2)', borderRadius: 2 }}><div style={{ height: 4, width: `${(job.done / job.total) * 100}%`, background: 'var(--blue)', borderRadius: 2 }} /></div>
            </>
          ) : job.status === 'error' ? <span style={{ color: '#9A3D00' }}>Stopped after {job.done} of {job.total}: {job.error}</span>
            : job.kind === 'write' ? <span>Wrote {job.results.filter((x) => x.ok).length} of {job.total} channels, {job.results.filter((x) => x.verified).length} read back and checked. Names stay as they were: hamlib cannot set them.</span>
            : <span>Read {job.read.length} channels with something in them out of {job.total}.</span>}
          {job.note && <span style={{ color: 'var(--muted)' }}>{job.note}</span>}
          {job.restore && !job.restore.ok && !job.error?.includes('VFO') && <span style={{ color: '#9A3D00' }}>The VFO was not fully put back: {job.restore.warnings.join('; ') || 'check the radio'}.</span>}
          {job.restore?.ok && job.restore.warnings.length > 0 && <span style={{ color: 'var(--muted)' }}>VFO put back, with warnings: {job.restore.warnings.join('; ')}.</span>}
          {job.kind === 'write' && job.results.filter((x) => x.ok && x.previous !== undefined).map((x) => (
            <span key={`p${x.channel}`} className="m" style={{ color: 'var(--ink2)' }}>{String(x.channel).padStart(3, '0')} {x.name} · {x.previous ? `replaced: ${fmtMhz(x.previous.freq, 3)} ${x.previous.mode}` : 'was empty'}</span>
          ))}
          {failed.map((x) => <span key={x.channel} style={{ color: '#9A3D00' }}>{String(x.channel).padStart(3, '0')} {x.name}: {x.error}</span>)}
          {warned.map((x) => <span key={x.channel} style={{ color: 'var(--muted)' }}>{String(x.channel).padStart(3, '0')} {x.name}: {x.warnings.join(', ')}</span>)}
          {job.kind === 'read' && job.status === 'done' && job.read.length > 0 && (
            <>
              {job.read.slice(0, 8).map((c) => <span key={c.channel} className="m">{String(c.channel).padStart(3, '0')} {fmtMhz(c.freq, 4)} {c.mode}{c.offset ? ` ${fmtOffset(c.offset)}` : ''}{c.tone ? ` ${c.toneMode} ${c.tone.toFixed(1)}` : ''}</span>)}
              {job.read.length > 8 && <span style={{ color: 'var(--muted)' }}>and {job.read.length - 8} more</span>}
              <button className="btn" style={{ alignSelf: 'flex-start', height: 26, fontSize: 12 }} onClick={() => radioApi.importRead(r.id).then((x) => onImported(`Added ${x.added} channels from ${radioLabel(r)} to the library and its plan${x.skipped ? `; ${x.skipped} were already planned` : ''}.`), (e: Error) => setErr(e.message))}>Add to the library</button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

export default function Memories() {
  const mems = useLoad(rigsApi.memories);
  const rigs = useLoad(rigsApi.list);
  const [radio, setRadio] = useQueryState('radio', '');
  const [group, setGroup] = useQueryState('group', 'All');
  const confirm = useConfirm(), say = useNotes();
  const [selId, setSel] = useState<number | null>(null);
  const [form, setForm] = useState<{ id: number | null; d: Draft } | null>(null);
  const [dropping, setDropping] = useState(false);
  const [q, setQ] = useState('');
  const [sort, setSort] = useQueryState('sort', 'cat');
  const [vf, setVf] = useQueryState('verified', 'all');
  const [more, setMore] = useState(false);
  const [rename, setRename] = useState<{ id: number; v: string } | null>(null);
  const file = useRef<HTMLInputElement>(null);
  const narrow = useNarrow();

  if (mems.error || rigs.error) return <><PageHeader title="Memories" /><Failed error={(mems.error ?? rigs.error)!} retry={() => { mems.reload(); rigs.reload(); }} /></>;
  if (!mems.data || !rigs.data) return <><PageHeader title="Memories" /><Loading /></>;
  const lib = mems.data;
  // Only radios that have memory channels: a rig with no channel count (an HF rig, an SDR) has nothing to plan.
  const radios = rigs.data.filter((r) => r.kind !== 'accessory' && (r.channels ?? 0) > 0);
  const r = radios.find((x) => String(x.id) === radio) ?? radios.find((x) => x.active) ?? radios[0];
  const nameOf = (id: number) => { const x = rigs.data!.find((y) => y.id === id); return x ? radioLabel(x) : `#${id}`; };
  const slots = r ? lib.flatMap((m) => m.radios.filter((s) => s.rig === r.id).map((s) => ({ ch: s.channel, c: s, m }))).sort((a, b) => a.ch - b.ch) : [];
  const settingKeys = r ? Object.keys(r.profile.settings) : [];
  const rigName = (id: number | null) => (id === null ? '' : nameOf(id));
  const inGroup = group === 'All' ? lib : lib.filter((e) => e.group === group);
  const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const matched = words.length ? inGroup.filter((e) => { const t = `${e.name} ${fmtMhz(e.freq, 4)} ${e.mode} ${e.site} ${e.notes}`.toLowerCase(); return words.every((w) => t.includes(w)); }) : inGroup;
  const kept = matched.filter((e) => vf === 'all' || (vf === 'none' ? !e.verified : vf === 'scan' ? !!e.heard && !e.verified : e.verified?.state === vf));
  const rows = sort === 'cat' ? kept : [...kept].sort((a, b) => (sort === 'near' ? (a.distanceMi ?? Infinity) - (b.distanceMi ?? Infinity) : sort === 'freq' ? a.freq - b.freq : a.name.localeCompare(b.name)));
  const sel = lib.find((e) => e.id === selId);
  const groups = [...new Set([...GROUPS.filter((g) => lib.some((e) => e.group === g)), ...lib.map((e) => e.group).filter(Boolean)])];
  const inRadios = (e: Memory) => (radios.length > 1 && radios.every((x) => e.radios.some((s) => s.rig === x.id)) ? `All ${radios.length}` : e.radios.map((s) => `${nameOf(s.rig)} ${s.label}`).join(', '));

  async function act(fn: () => Promise<unknown>, done?: string) {
    try { await fn(); if (done) say(done, { tone: 'ok' }); mems.reload(); return true; } catch (e) { say((e as Error).message, { tone: 'bad' }); return false; }
  }
  function assign(id: number) {
    if (!r) return;
    const e = lib.find((x) => x.id === id);
    const have = e?.radios.find((s) => s.rig === r.id);
    if (have) { say(`${e!.name} is already in ${radioLabel(r)} on channel ${have.label}.`); return; }
    void act(async () => { const s = await rigsApi.assign(id, r.id); say(`${e?.name} put on ${radioLabel(r)} channel ${s.label}${s.name ? ` as "${s.name}"` : ''}${s.rxOnly ? ', receive only on this radio' : ''}.`); });
  }
  async function addGroup(radio: Rig) {
    await act(async () => {
      const x = await rigsApi.planGroup(radio.id, group);
      const list = (l: string[]) => l.slice(0, 5).join(', ') + (l.length > 5 ? ` and ${l.length - 5} more` : '');
      const parts = [
        `${x.added} ${group} entries put on ${radioLabel(radio)}${x.already ? `, ${x.already} were already on it` : ''}.`,
        x.outside.length ? `Outside what it receives: ${list(x.outside)}.` : '',
        x.mode.length ? `Its memories cannot hold: ${list(x.mode)}.` : '',
        x.full.length ? `No channels left for: ${list(x.full)}.` : '',
      ];
      say(parts.filter(Boolean).join(' '), { tone: x.outside.length || x.mode.length || x.full.length ? 'warn' : 'ok' });
    });
  }
  async function mark(e: Memory, state: '' | 'rx' | 'txrx') {
    await act(async () => { await rigsApi.setVerified(e.id, state, r?.id ?? null); }, state ? `${e.name} marked ${state === 'txrx' ? 'worked' : 'heard'}${r ? ` on ${radioLabel(r)}` : ''}.` : `${e.name}: mark cleared.`);
  }
  async function channelSet(e: Memory, c: Channel, v: { name?: string; settings?: Record<string, string> }) {
    if (!r) return;
    await act(async () => { await rigsApi.updateChannel(e.id, r.id, v); });
  }
  async function save(ev: FormEvent) {
    ev.preventDefault();
    if (!form) return;
    const body = fromDraft(form.d);
    await act(async () => {
      const m = form.id ? await rigsApi.updateMemory(form.id, body) : await rigsApi.createMemory(body);
      setSel(m.id); setForm(null); say(`${m.name} saved.`, { tone: 'ok' });
      if (group !== 'All' && group !== m.group) setGroup('All');
    });
  }
  async function remove(e: Memory) {
    // the server reads a small offset as MHz or kHz, so one under 100 kHz could not be put back as it was: ask first
    const canUndo = !e.offset || Math.abs(e.offset) >= 100_000;
    if (!canUndo && !(await confirm({ title: `Delete ${e.name}?`, body: "It goes from the library and from every radio's channel plan. This cannot be undone.", action: 'Delete', danger: true }))) return;
    if (!(await act(() => rigsApi.removeMemory(e.id)))) return;
    setSel(null);
    say(`${e.name} deleted from the library and every radio's plan.`, canUndo ? { undo: async () => {
      const { id: _id, radios: at, verified: _v, heard: _h, distanceMi: _d, bearing: _b, category: _c, ...rest } = e;
      const m = await rigsApi.createMemory(rest);
      for (const s of at) await rigsApi.assign(m.id, s.rig, s.channel, { name: s.name, settings: s.settings });
      mems.reload();
      return `${e.name} is back.`;
    } } : {});
  }
  async function importCsv(f: File) {
    const text = await f.text();
    if (file.current) file.current.value = '';
    await act(async () => {
      const res = await rigsApi.importChirp(text);
      const moved = res.moved ?? [], rejected = res.rejected ?? [];
      const parts = [
        res.rows ? `${f.name}: ${res.added} entries added to the library${res.skipped ? `, ${res.skipped} already there` : ''}.` : rejected.length ? `${f.name}: no usable channels.` : `${f.name}: no channels found. Expected a CHIRP CSV export.`,
        moved.length ? `Moved to a free channel (their Location was taken or not valid): ${moved.map((m) => `${m.name} ${m.location ?? 'none'} to ${String(m.channel).padStart(3, '0')}`).join(', ')}.` : '',
        rejected.length ? `Not imported: ${rejected.join('; ')}.` : '',
      ];
      say(parts.filter(Boolean).join(' '), { tone: rejected.length ? 'warn' : 'ok' });
    });
  }
  function onDrop(e: DragEvent) {
    e.preventDefault(); setDropping(false);
    const id = Number(e.dataTransfer.getData('text/plain'));
    if (id) assign(id);
  }

  const groupLinks = [['All', lib.length] as const, ...groups.map((g) => [g, lib.filter((e) => e.group === g).length] as const)];
  const valid = form && form.d.n.trim() && (parseMhz(form.d.f) ?? 0) > 0;
  const nextFree = (() => { let c = 1; const t = new Set(slots.map((s) => s.ch)); while (t.has(c)) c++; return c; })();
  const set = (k: keyof Draft) => (e: { target: { value: string } }) => form && setForm({ ...form, d: { ...form.d, [k]: e.target.value } });

  return (
    <>
      <PageHeader title="Memories" sub="One library, pushed to every radio">
        <input ref={file} aria-label="CHIRP CSV file to import" type="file" accept=".csv,text/csv" hidden onChange={(e) => e.target.files?.[0] && importCsv(e.target.files[0])} />
        <button className="btn" onClick={() => file.current?.click()}>Import CHIRP CSV</button>
        <a className="btn" href={rigsApi.chirpUrl()} download style={{ textDecoration: 'none' }}>Export CHIRP CSV</a>
        <button className="btn bp" onClick={() => setForm({ id: null, d: blank })}>New entry</button>
      </PageHeader>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <nav aria-label="Library categories" style={{ flex: narrow ? '1 1 100%' : '0 0 180px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="lbl" style={{ padding: '0 10px 6px' }}>CATEGORIES</span>
          {groupLinks.map(([g, c]) => (
            <a key={g} href={`#${g.toLowerCase()}`} aria-current={g === group ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setGroup(g); }}
              style={{ display: 'flex', alignItems: 'center', height: narrow ? 44 : 32, padding: '0 10px', margin: 0, borderRadius: 7, textDecoration: 'none', color: 'var(--ink)', fontSize: 13, fontWeight: g === group ? 600 : 500, background: g === group ? '#E3E3E8' : 'transparent' }}>
              <span style={{ flex: 1 }}>{g}</span><span className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{c}</span>
            </a>
          ))}
        </nav>

        <section className="card" aria-label="Library entries" style={{ flex: '1 1 480px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>{group === 'All' ? 'All entries' : group}</h2><div style={{ flex: 1 }} />
            <input className="inp" type="search" aria-label="Search the library" placeholder="Search name, MHz, place, notes" value={q} onChange={(e) => setQ(e.target.value)} style={{ flex: '0 1 220px', height: 30 }} />
            <select className="inp" aria-label="Sort" value={sort} onChange={(e) => setSort(e.target.value)} style={{ height: 30, flex: '0 0 auto', width: 'auto' }}>{SORTS.map(([v, l]) => <option key={v} value={v}>Sort: {l}</option>)}</select>
            <select className="inp" aria-label="Verified" value={vf} onChange={(e) => setVf(e.target.value)} style={{ height: 30, flex: '0 0 auto', width: 'auto' }}>{VFILTER.map(([v, l]) => <option key={v} value={v}>{v === 'all' ? 'Verified: all' : l}</option>)}</select>
            {r && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{narrow ? `Tap a row, then use Add to ${radioLabel(r)}` : `Drag rows onto a radio, or select a row and use Add to ${radioLabel(r)}`}</span>}
          </div>
          {form && (
            <form onSubmit={save} style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'flex-end', padding: '8px 14px 12px', borderBottom: '1px solid var(--line2)' }}>
              <label style={{ flex: '2 1 160px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">NAME</span><input className="inp" autoFocus value={form.d.n} onChange={set('n')} /></label>
              <label style={{ flex: '1 1 90px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">FREQ (MHZ)</span><input className="inp m" inputMode="decimal" value={form.d.f} onChange={set('f')} placeholder="146.520" /></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">MODE</span>
                <select className="inp" value={form.d.mode} onChange={set('mode')}>{[...new Set([form.d.mode, ...MODES])].map((m) => <option key={m}>{m}</option>)}</select></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">OFFSET</span><input className="inp m" value={form.d.off} onChange={set('off')} placeholder="+0.6" /></label>
              <label style={{ flex: '0 1 80px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">TONE</span><input className="inp m" value={form.d.tone} onChange={set('tone')} placeholder="100.0" /></label>
              <label style={{ flex: '1 1 110px', display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">CATEGORY</span>
                <input className="inp" list="mem-groups" value={form.d.group} onChange={set('group')} />
                <datalist id="mem-groups">{[...new Set([...GROUPS, ...groups])].map((g) => <option key={g} value={g} />)}</datalist></label>
              <button type="button" className="btn" aria-expanded={more} onClick={() => setMore(!more)}>{more ? 'Fewer fields' : 'All fields'}</button>
              {more && (
                <div style={{ flex: '1 1 100%', display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'flex-end' }}>
                  <label style={fld('120px')}><span className="lbl">TONE MODE</span><select className="inp" value={form.d.toneMode} onChange={set('toneMode')}>{TONE_MODES.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
                  <label style={fld('80px')}><span className="lbl">RX TONE</span><input className="inp m" value={form.d.ctone} onChange={set('ctone')} placeholder="same" /></label>
                  <label style={fld('70px')}><span className="lbl">DCS</span><input className="inp m" value={form.d.dtcs} onChange={set('dtcs')} placeholder="023" /></label>
                  <label style={fld('70px')}><span className="lbl">RX DCS</span><input className="inp m" value={form.d.rxDtcs} onChange={set('rxDtcs')} placeholder="same" /></label>
                  <label style={fld('70px')}><span className="lbl">POLARITY</span><select className="inp" value={form.d.pol} onChange={set('pol')}>{['', 'NN', 'NR', 'RN', 'RR'].map((v) => <option key={v} value={v}>{v || 'NN'}</option>)}</select></label>
                  {form.d.toneMode === 'Cross' && <label style={fld('120px')}><span className="lbl">CROSS MODE</span><select className="inp" value={form.d.cross} onChange={set('cross')}>{['', ...CROSS_MODES].map((v) => <option key={v} value={v}>{v || 'Pick one'}</option>)}</select></label>}
                  <label style={fld('140px')}><span className="lbl">DUPLEX</span><select className="inp" value={form.d.duplex} onChange={set('duplex')}>{DUPLEX.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
                  {form.d.duplex === 'split' && <label style={fld('100px')}><span className="lbl">TX FREQ (MHZ)</span><input className="inp m" value={form.d.tx} onChange={set('tx')} /></label>}
                  <label style={fld('70px')}><span className="lbl">STEP KHZ</span><input className="inp m" value={form.d.tstep} onChange={set('tstep')} placeholder="5" /></label>
                  <label style={fld('70px')}><span className="lbl">FILTER</span><select className="inp" value={form.d.filter} onChange={set('filter')}>{['', '1', '2', '3'].map((v) => <option key={v} value={v}>{v ? `FIL${v}` : 'Default'}</option>)}</select></label>
                  <label style={fld('90px')}><span className="lbl">SKIP</span><select className="inp" value={form.d.skip} onChange={set('skip')}>{[['', 'Scan it'], ['S', 'Skip'], ['P', 'Priority']].map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
                  <label style={{ display: 'flex', alignItems: 'center', gap: 6, height: 34, fontSize: 13 }}><input type="checkbox" checked={form.d.dataMode} onChange={(e) => setForm({ ...form, d: { ...form.d, dataMode: e.target.checked } })} />Data mode</label>
                  {form.d.mode === 'DV' && <>
                    <label style={fld('60px')}><span className="lbl">DV CODE</span><input className="inp m" value={form.d.dv} onChange={set('dv')} placeholder="0" /></label>
                    <label style={fld('90px')}><span className="lbl">UR</span><input className="inp m" value={form.d.ur} onChange={set('ur')} placeholder="CQCQCQ" /></label>
                    <label style={fld('90px')}><span className="lbl">RPT1</span><input className="inp m" value={form.d.r1} onChange={set('r1')} /></label>
                    <label style={fld('90px')}><span className="lbl">RPT2</span><input className="inp m" value={form.d.r2} onChange={set('r2')} /></label>
                  </>}
                  <label style={fld('90px')}><span className="lbl">LAT</span><input className="inp m" value={form.d.lat} onChange={set('lat')} /></label>
                  <label style={fld('90px')}><span className="lbl">LON</span><input className="inp m" value={form.d.lon} onChange={set('lon')} /></label>
                  <label style={fld('160px')}><span className="lbl">SITE</span><input className="inp" value={form.d.site} onChange={set('site')} placeholder="what the position is" /></label>
                  <label style={{ ...fld('260px'), flex: '1 1 260px' }}><span className="lbl">NOTES</span><input className="inp" value={form.d.notes} onChange={set('notes')} /></label>
                </div>
              )}
              <button type="button" className="btn" onClick={() => setForm(null)}>Cancel</button>
              <button type="submit" className="btn bp" disabled={!valid}>{form.id ? 'Save' : 'Add'}</button>
            </form>
          )}
          {sel && (
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', margin: '4px 14px 8px', background: '#F3F8FE', border: '1px solid #D6E8FB', borderRadius: 10, padding: '5px 6px 5px 12px', fontSize: 13 }}>
              <span style={{ fontWeight: 600, flex: narrow ? '1 1 100%' : 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', paddingTop: narrow ? 3 : 0 }}>{sel.name}</span>
              {r && <button className="btn" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => assign(sel.id)}>Add to {radioLabel(r)}</button>}
              <button className="btn" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => setForm({ id: sel.id, d: toDraft(sel) })}>Edit</button>
              <button className="btn br" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => remove(sel)}>Remove</button>
              <button className="btn" style={{ height: 26, fontSize: 12, padding: '0 10px' }} onClick={() => setSel(null)}>Clear</button>
              <div style={{ flex: '1 1 100%', display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', fontSize: 12 }}>
                <span className="lbl">VERIFIED</span>
                <span>{sel.verified ? `${verifiedText(sel)}${sel.verified.rig !== null ? ` on ${rigName(sel.verified.rig)}` : ''}, ${day(sel.verified.at)}` : 'Not checked'}</span>
                <button className="btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => void mark(sel, 'rx')}>Heard{r ? ` on ${radioLabel(r)}` : ''}</button>
                <button className="btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => void mark(sel, 'txrx')}>Worked{r ? ` on ${radioLabel(r)}` : ''}</button>
                {sel.verified && <button className="btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => void mark(sel, '')}>Clear mark</button>}
                {sel.heard && !sel.verified && <span className="chip info">Scanner heard activity {day(sel.heard.at)} on {rigName(sel.heard.rig)}</span>}
              </div>
              <div style={{ flex: '1 1 100%', fontSize: 12, color: 'var(--ink2)', paddingBottom: 3, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                {[sel.group, sel.site && `${sel.site}${sel.distanceMi !== null ? `, ${distText(sel)}` : ''}`, toneText(sel) && `Tone ${toneText(sel)}`,
                  sel.duplex === 'split' ? `Split, TX ${fmtMhz(sel.freq + sel.offset, 4)}` : sel.duplex === 'off' ? 'Receive only' : '',
                  sel.tstep ? `Step ${sel.tstep} kHz` : '', sel.filter ? `FIL${sel.filter}` : '', sel.dataMode ? 'Data mode' : '', sel.skip === 'S' ? 'Skipped in scans' : sel.skip === 'P' ? 'Priority' : '',
                  sel.urcall || sel.rpt1call ? `UR ${sel.urcall} RPT1 ${sel.rpt1call} RPT2 ${sel.rpt2call}` : '', sel.notes].filter(Boolean).join(' · ')}
              </div>
            </div>
          )}
          <div style={{ overflowX: 'auto' }}>
            {rows.length === 0 ? <div className="empty">{!lib.length ? 'The library is empty. Add an entry or import a CHIRP CSV.' : words.length ? `Nothing in ${group === 'All' ? 'the library' : group} matches "${q.trim()}".` : `No entries in ${group}.`}</div> : (
              <table>
                <thead><tr><th>Name</th><th>Freq</th><th>Mode</th><th>Offset</th><th>Tone</th><th>Distance</th><th>In radios</th></tr></thead>
                <tbody>
                  {rows.map((e) => (
                    <tr key={e.id} className="click" draggable aria-selected={e.id === selId} tabIndex={0}
                      onDragStart={(ev) => { ev.dataTransfer.setData('text/plain', String(e.id)); ev.dataTransfer.effectAllowed = 'copy'; }}
                      onClick={() => setSel(e.id === selId ? null : e.id)}
                      onKeyDown={(ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); setSel(e.id === selId ? null : e.id); } }}
                      style={{ background: e.id === selId ? '#F3F8FE' : 'transparent' }}>
                      <td style={{ fontWeight: 500 }}>{e.name}{e.verified ? <span className="chip ok" style={{ marginLeft: 6, fontSize: 11 }}>{verifiedText(e)}</span> : e.heard ? <span className="chip" style={{ marginLeft: 6, fontSize: 11 }} title="The scanner stopped on it: mark it Heard if it was">Scanner heard</span> : null}</td><td className="m">{fmtMhz(e.freq, e.freq % 1000 ? 4 : 3)}</td><td>{e.mode}</td><td className="m">{e.duplex === 'off' ? 'RX only' : e.duplex === 'split' ? 'Split' : fmtOffset(e.offset)}</td><td className="m">{toneText(e)}</td>
                      <td className="m" style={{ fontSize: 12, whiteSpace: 'nowrap' }} title={e.site}>{distText(e)}</td>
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
          {!r ? <div className="empty">No radio with memory channels yet. Set the channel count for a radio on the Rigs page.</div> : (
            <>
              <Seg label="Radio" value={String(r.id)} options={radios.map((x) => ({ value: String(x.id), label: radioLabel(x) }))} onChange={setRadio} />
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <h2>{r.name}</h2><div style={{ flex: 1 }} />
                <span className="chip info">{slots.length} used</span>
              </div>
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>{r.channels ? `${r.channels} channels` : 'Channels'}{r.profile.banks ? ` in ${r.profile.bankWord ? `${r.profile.bankWord}s` : 'banks'} ${r.profile.banks.split(',')[0]} to ${r.profile.banks.split(',').pop()}, ${r.profile.bankSize} each` : ''} · {slots.length} used{r.profile.nameLen ? ` · names up to ${r.profile.nameLen} characters` : r.profile.nameLen === 0 ? ' · no names' : ''}</div>
              <div style={{ display: 'flex', flexDirection: 'column' }}>
                {slots.map((s) => (
                  <div key={s.ch} style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap', minHeight: narrow ? 50 : 34, borderTop: '1px solid var(--line2)', fontSize: 13, padding: '3px 0' }}>
                    <span className="m" style={{ width: 30, color: 'var(--muted)', fontSize: 12 }}>{s.c.label}</span>
                    {rename?.id === s.m.id ? (
                      <form style={{ flex: 1, display: 'flex', gap: 4 }} onSubmit={(ev) => { ev.preventDefault(); void channelSet(s.m, s.c, { name: rename.v.trim() }).then(() => setRename(null)); }}>
                        <input className="inp" autoFocus aria-label="Channel name" value={rename.v} maxLength={r.profile.nameLen || undefined} onChange={(ev) => setRename({ id: s.m.id, v: ev.target.value })} style={{ height: 26, flex: 1 }} />
                        <button className="btn" type="submit" style={{ height: 26, fontSize: 12 }}>Save</button>
                      </form>
                    ) : (
                      <button className="m" title={`${s.m.name}: rename the channel name`} onClick={() => setRename({ id: s.m.id, v: s.c.shown })}
                        style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontWeight: 500, textAlign: 'left', background: 'none', border: 0, padding: 0, color: 'var(--ink)', cursor: 'text' }}>{s.c.shown}</button>
                    )}
                    <span className="m" style={{ fontSize: 12, color: 'var(--ink2)' }}>{fmtMhz(s.m.freq, s.m.freq % 1000 ? 4 : 3)}</span>
                    {s.c.rxOnly && <span className="chip" title={s.c.warnings.join('; ')}>RX only</span>}
                    {s.c.noTone && <span className="chip warn" title={s.c.warnings.join('; ')}>No tone</span>}
                    {s.c.misfit && <span className="chip bad" title={s.c.misfit}>Does not fit</span>}
                    {settingKeys.length > 0 && (
                      <span style={{ flex: '1 1 100%', display: 'flex', gap: 6, flexWrap: 'wrap', paddingLeft: 40 }}>
                        {settingKeys.map((k) => (
                          <select key={k} className="inp" aria-label={`${k} on channel ${s.c.label}`} value={s.c.settings[k] ?? ''} style={{ height: 24, fontSize: 11, padding: '0 4px', width: 'auto' }}
                            onChange={(ev) => { const v = { ...s.c.settings, [k]: ev.target.value }; if (!ev.target.value) delete v[k]; void channelSet(s.m, s.c, { settings: v }); }}>
                            <option value="">{k}: default</option>
                            {r.profile.settings[k]!.map((o) => <option key={o} value={o}>{k}: {o}</option>)}
                          </select>
                        ))}
                      </span>
                    )}
                    <button className="btn" aria-label={`Take ${s.m.name} out of ${radioLabel(r)}`} style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => void act(() => rigsApi.unassign(s.m.id, r.id)).then((ok) => { if (ok) say(`${s.m.name} taken out of ${radioLabel(r)}.`, { undo: async () => { await rigsApi.assign(s.m.id, r.id, s.ch, { name: s.c.name, settings: s.c.settings }); mems.reload(); return `${s.m.name} is back on channel ${s.c.label}.`; } }); })}>Remove</button>
                  </div>
                ))}
                {(!r.channels || slots.length < r.channels) && (
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10, height: 34, borderTop: '1px solid var(--line2)', fontSize: 13 }}>
                    <span className="m" style={{ width: 30, color: 'var(--muted)', fontSize: 12 }}>{channelLabel(r.profile, nextFree)}</span>
                    <span style={{ flex: 1, color: 'var(--muted)' }}>Empty</span>
                  </div>
                )}
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                {group !== 'All' && inGroup.length > 0 && <button className="btn" style={{ flex: 1, justifyContent: 'center' }} onClick={() => void addGroup(r)}>Add all {inGroup.length} in {group || 'Uncategorized'}</button>}
                <a className="btn" href={rigsApi.chirpUrl(r.id)} download style={{ flex: 1, justifyContent: 'center', textDecoration: 'none' }}>Export for CHIRP</a>
              </div>
              <RadioLink r={r} planned={slots.length} onImported={(msg) => { say(msg, { tone: 'ok' }); mems.reload(); }} />
            </>
          )}
        </section>
      </div>
    </>
  );
}
