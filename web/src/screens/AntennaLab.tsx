// Antennas: the antenna inventory and the NanoVNA (driven from here through the shack PC helper: calibrate, measure,
// live SWR, every scan compared with earlier ones from the same place). On-air comparisons of antennas live on the
// Performance page (antenna variants on a timeline, judged from PSK Reporter, RBN, WSPR and what we decode).
import { useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { Link, useQueryState } from '../router';
import { PageHeader, Loading, Failed, useConfirm, useNotes } from '../components/ui';
import { rigsApi, type Antenna, type AntStatus } from '../api/rigs';
import { perfApi } from '../api/perf';
import type { Analysis } from '../api/vna';
import VnaPanel from '../components/VnaPanel';
import { loadTune, sameBand, tuneWords } from '../tunechecks';

const fld = { display: 'flex', flexDirection: 'column', gap: 4 } as const;
const STATE_CLS: Record<AntStatus, string> = { up: 'ss-tag ss-good', retired: 'ss-tag', planned: 'ss-tag ss-info', stored: 'ss-tag' };
const STATE_LABEL: Record<AntStatus, string> = { up: 'Up', retired: 'Retired', planned: 'Planned', stored: 'Stored' };
interface AntDraft { name: string; type: string; bands: string; status: AntStatus; notes: string }
const blankAnt: AntDraft = { name: '', type: '', bands: '', status: 'up', notes: '' };

export default function AntennaLab() {
  const ants = useLoad(rigsApi.antennas);
  const [picked, setPicked] = useQueryState('antenna', '');
  const setSel = (id: number | null) => setPicked(id === null ? '' : String(id));
  const [scan, setScan] = useState<Analysis | null>(null);
  const confirm = useConfirm();
  const [antForm, setAntForm] = useState<{ id: number | null; d: AntDraft } | null>(null);
  const say = useNotes();

  if (ants.error) return <><PageHeader title="Antennas" /><Failed error={ants.error} retry={ants.reload} /></>;
  if (!ants.data) return <><PageHeader title="Antennas" /><Loading /></>;
  const list: Antenna[] = ants.data;
  const sel = list.find((a) => String(a.id) === picked) ?? list.find((a) => a.status === 'up') ?? list[0];
  const nameOf = (id: number) => list.find((a) => a.id === id)?.name ?? `#${id}`;

  async function act(fn: () => Promise<unknown>, done?: string) {
    try { await fn(); if (done) say(done, { tone: 'ok' }); } catch (e) { say((e as Error).message, { tone: 'bad' }); }
  }
  async function saveAnt(e: FormEvent) {
    e.preventDefault();
    if (!antForm) return;
    const body = { ...antForm.d, bands: antForm.d.bands.split(',').map((s) => s.trim()).filter(Boolean) };
    await act(async () => {
      const a = antForm.id ? await rigsApi.updateAntenna(antForm.id, body) : await rigsApi.createAntenna(body);
      setSel(a.id); setAntForm(null); ants.reload();
    }, `${body.name} saved.`);
  }
  async function removeAnt(a: Antenna) {
    if (!(await confirm({ title: `Delete ${a.name}?`, body: 'Its NanoVNA scans go with it, and rigs using it as a preset lose the preset. This cannot be undone.', action: 'Delete', danger: true }))) return;
    setAntForm(null);
    await act(async () => { await rigsApi.removeAntenna(a.id); setSel(null); ants.reload(); }, `${a.name} deleted.`);
  }

  const sub = (a: Antenna) => [a.type, a.bands.join(' ')].filter(Boolean).join(' · ') || a.notes || ' ';
  const setA = (k: keyof AntDraft) => (e: { target: { value: string } }) => antForm && setAntForm({ ...antForm, d: { ...antForm.d, [k]: e.target.value } });

  return (
    <>
      <PageHeader title="Antennas" sub="Your antennas, measured with the NanoVNA from here. To compare antennas on the air, add each setup as a variant on the Performance page.">
        <Link to="/performance" className="ss-btn">Compare on the air</Link>
      </PageHeader>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <style>{`@media (max-width: 820px) { .al-ants { flex: 1 1 100% !important; } }`}</style>
        <section className="ss-panel al-ants" aria-label="Antennas" style={{ flex: '0 1 260px', minWidth: 'min(230px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="ss-label" style={{ padding: '2px 0 8px' }}>Antennas</span>
          {list.length === 0 && <div style={{ fontSize: 13, color: 'var(--muted)', padding: '4px 0 8px' }}>No antennas yet.</div>}
          {list.map((a) => (
            <a key={a.id} href={`#ant-${a.id}`} aria-current={a.id === sel?.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setSel(a.id); setAntForm(null); }}
              style={{ display: 'flex', flexDirection: 'column', gap: 2, padding: '9px 10px', margin: 0, borderRadius: 'var(--radius-md)', textDecoration: 'none', color: 'var(--ink)', background: a.id === sel?.id ? 'var(--accent-soft)' : 'transparent' }}>
              <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span style={{ fontSize: 13, fontWeight: 600, flex: 1 }}>{a.name}</span><span className={STATE_CLS[a.status]}>{STATE_LABEL[a.status]}</span></span>
              <span style={{ fontSize: 12, color: 'var(--muted)' }}>{sub(a)}</span>
            </a>
          ))}
          <div style={{ display: 'flex', gap: 6, paddingTop: 8 }}>
            <button className="ss-btn ss-btn-sm" style={{ flex: 1, justifyContent: 'center' }} onClick={() => setAntForm({ id: null, d: blankAnt })}>Add antenna</button>
            {sel && <button className="ss-btn ss-btn-sm" onClick={() => setAntForm({ id: sel.id, d: { name: sel.name, type: sel.type, bands: sel.bands.join(', '), status: sel.status, notes: sel.notes } })}>Edit</button>}
          </div>
        </section>

        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          {antForm && (
            <form className="ss-panel" onSubmit={saveAnt} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2>{antForm.id ? `Edit ${nameOf(antForm.id)}` : 'Add antenna'}</h2>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '2 1 180px' }}><span className="ss-label">Name</span><input className="ss-input" autoFocus value={antForm.d.name} onChange={setA('name')} placeholder="Ladder line doublet" /></label>
                <label style={{ ...fld, flex: '1 1 140px' }}><span className="ss-label">Type</span><input className="ss-input" value={antForm.d.type} onChange={setA('type')} placeholder="Doublet" /></label>
                <label style={{ ...fld, flex: '0 1 120px' }}><span className="ss-label">Status</span>
                  <select className="ss-input" value={antForm.d.status} onChange={setA('status')}>{(Object.keys(STATE_LABEL) as AntStatus[]).map((s) => <option key={s} value={s}>{STATE_LABEL[s]}</option>)}</select></label>
              </div>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '1 1 180px' }}><span className="ss-label">Bands</span><input className="ss-input" value={antForm.d.bands} onChange={setA('bands')} placeholder="40m, 20m, 10m" /></label>
                <label style={{ ...fld, flex: '2 1 220px' }}><span className="ss-label">Notes</span><input className="ss-input" value={antForm.d.notes} onChange={setA('notes')} /></label>
              </div>
              <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                {antForm.id && <button type="button" className="ss-btn ss-btn-danger" style={{ marginRight: 'auto' }} onClick={() => sel && removeAnt(sel)}>Delete</button>}
                <button type="button" className="ss-btn" onClick={() => setAntForm(null)}>Cancel</button>
                <button type="submit" className="ss-btn ss-btn-primary" disabled={!antForm.d.name.trim()}>Save</button>
              </div>
            </form>
          )}

          {!sel ? <div className="ss-panel ss-empty">Add an antenna to measure it.</div> : <><VnaPanel key={sel.id} antenna={sel} onNote={(t) => say(t)} onScan={setScan} /><OnAir key={`o${sel.id}`} antenna={sel} scan={scan?.scan.antennaId === sel.id ? scan : null} /></>}
        </div>
      </div>
    </>
  );
}

const fmtSwr = (s: number) => (s < 10 ? s.toFixed(1) : s < 100 ? s.toFixed(0) : '>99');

/** The same antenna elsewhere: what the radio measured on its bands (Tune & SWR), and how it does on the air (Performance). */
function OnAir({ antenna, scan }: { antenna: Antenna; scan: Analysis | null }) {
  const tune = useLoad(loadTune);
  const vars = useLoad(() => perfApi.variants());
  const bands = [...new Set([...antenna.bands.map((b) => b.toLowerCase()), ...(scan?.bands.map((b) => b.band.toLowerCase()) ?? [])])];
  const mine = (vars.data?.variants ?? []).filter((v) => v.antennaId === antenna.id);
  return (
    <section className="ss-panel" aria-label="This antenna on the radio and on the air" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <h2>On the radio and on the air</h2>
      {bands.length === 0 ? <div className="ss-muted" style={{ fontSize: 13 }}>List this antenna's bands (Edit) to see its SWR checks here.</div> : (
        <div style={{ overflowX: 'auto' }}>
          <table className="ss-table">
            <thead><tr><th>Band</th><th title="Lowest SWR in the band, and at its middle, in the scan shown">NanoVNA best / mid</th><th>Radio check</th></tr></thead>
            <tbody>{bands.map((b) => {
              const t = Object.values(tune.data ?? {}).find((r) => sameBand(r.band, b)), w = t ? tuneWords(t) : null, v = scan?.bands.find((x) => sameBand(x.band, b));
              return (
                <tr key={b}>
                  <td style={{ fontWeight: 600 }}>{b}</td>
                  <td className="m">{v ? `${fmtSwr(v.swrBest)} / ${fmtSwr(v.swrMid)}` : <span className="ss-muted">no scan</span>}</td>
                  <td>{t ? <><span className={w!.cls}>{w!.text}</span> <Link to={`/tune?band=${encodeURIComponent(t.band)}`}>{t.at.slice(0, 10)}</Link></> : <span className="ss-muted">{tune.error ? 'not known right now' : 'none yet'}</span>}</td>
                </tr>
              );
            })}</tbody>
          </table>
        </div>
      )}
      <div className="ss-muted" style={{ fontSize: 12 }}>The NanoVNA sees the antenna and its coax. The radio sees them through the tuner, so its SWR should be lower. Its checks are per band: with two antennas on a band, it is the one connected that day.</div>
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', fontSize: 13 }}>
        {vars.error ? <span className="ss-muted">Performance: not known right now</span> : mine.length ? <>
          <span>On the air:</span>
          {mine.map((v) => <Link key={v.id} className="ss-btn" to={`/performance?period=v:${v.id}`}>{v.name}{v.current ? ' (in use)' : ''}</Link>)}
        </> : vars.data ? <><span className="ss-muted">Not followed on the air yet.</span><Link className="ss-btn" to={`/performance?add=${antenna.id}`}>Add it as a variant</Link></> : null}
        <Link className="ss-btn" to={`/tune${antenna.bands[0] ? `?band=${encodeURIComponent(antenna.bands[0].toUpperCase())}` : ''}`}>Tune &amp; SWR</Link>
      </div>
    </section>
  );
}
