// Antennas: the antenna inventory and the NanoVNA (driven from here through the shack PC helper: calibrate, measure,
// live SWR, every scan compared with earlier ones from the same place). On-air comparisons of antennas live on the
// Performance page (antenna variants on a timeline, judged from PSK Reporter, RBN, WSPR and what we decode).
import { useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { Link } from '../router';
import { PageHeader, Loading, Failed } from '../components/ui';
import { rigsApi, type Antenna, type AntStatus } from '../api/rigs';
import VnaPanel from '../components/VnaPanel';

const fld = { display: 'flex', flexDirection: 'column', gap: 4 } as const;
const STATE_CLS: Record<AntStatus, string> = { up: 'chip ok', retired: 'chip', planned: 'chip info', stored: 'chip' };
const STATE_LABEL: Record<AntStatus, string> = { up: 'Up', retired: 'Retired', planned: 'Planned', stored: 'Stored' };
interface AntDraft { name: string; type: string; bands: string; status: AntStatus; notes: string }
const blankAnt: AntDraft = { name: '', type: '', bands: '', status: 'up', notes: '' };

export default function AntennaLab() {
  const ants = useLoad(rigsApi.antennas);
  const [selId, setSel] = useState<number | null>(null);
  const [antForm, setAntForm] = useState<{ id: number | null; d: AntDraft } | null>(null);
  const [note, setNote] = useState('');

  if (ants.error) return <><PageHeader title="Antennas" /><Failed error={ants.error} retry={ants.reload} /></>;
  if (!ants.data) return <><PageHeader title="Antennas" /><Loading /></>;
  const list: Antenna[] = ants.data;
  const sel = list.find((a) => a.id === selId) ?? list.find((a) => a.status === 'up') ?? list[0];
  const nameOf = (id: number) => list.find((a) => a.id === id)?.name ?? `#${id}`;

  async function act(fn: () => Promise<unknown>, done?: string) {
    try { await fn(); if (done !== undefined) setNote(done); } catch (e) { setNote((e as Error).message); }
  }
  async function saveAnt(e: FormEvent) {
    e.preventDefault();
    if (!antForm) return;
    const body = { ...antForm.d, bands: antForm.d.bands.split(',').map((s) => s.trim()).filter(Boolean) };
    await act(async () => {
      const a = antForm.id ? await rigsApi.updateAntenna(antForm.id, body) : await rigsApi.createAntenna(body);
      setSel(a.id); setAntForm(null); ants.reload();
    }, '');
  }
  async function removeAnt(a: Antenna) {
    if (!window.confirm(`Delete ${a.name}? Its NanoVNA scans go with it, and rigs using it as a preset lose the preset.`)) return;
    await act(async () => { await rigsApi.removeAntenna(a.id); setSel(null); ants.reload(); }, `${a.name} deleted.`);
  }

  const sub = (a: Antenna) => [a.type, a.bands.join(' ')].filter(Boolean).join(' · ') || a.notes || ' ';
  const setA = (k: keyof AntDraft) => (e: { target: { value: string } }) => antForm && setAntForm({ ...antForm, d: { ...antForm.d, [k]: e.target.value } });

  return (
    <>
      <PageHeader title="Antennas" sub="Your antennas, measured with the NanoVNA from here. To compare antennas on the air, add each setup as a variant on the Performance page.">
        <Link to="/performance" className="btn">Compare on the air</Link>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <style>{`@media (max-width: 820px) { .al-ants { flex: 1 1 100% !important; } }`}</style>
        <section className="card al-ants" aria-label="Antennas" style={{ flex: '0 1 260px', minWidth: 'min(230px, 100%)', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="lbl" style={{ padding: '2px 0 8px' }}>ANTENNAS</span>
          {list.length === 0 && <div style={{ fontSize: 13, color: 'var(--muted)', padding: '4px 0 8px' }}>No antennas yet.</div>}
          {list.map((a) => (
            <a key={a.id} href={`#ant-${a.id}`} aria-current={a.id === sel?.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); setSel(a.id); setAntForm(null); }}
              style={{ display: 'flex', flexDirection: 'column', gap: 2, padding: '9px 10px', borderRadius: 8, textDecoration: 'none', color: 'var(--ink)', background: a.id === sel?.id ? '#E3E3E8' : 'transparent' }}>
              <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><span style={{ fontSize: 13, fontWeight: 600, flex: 1 }}>{a.name}</span><span className={STATE_CLS[a.status]}>{STATE_LABEL[a.status]}</span></span>
              <span style={{ fontSize: 12, color: 'var(--muted)' }}>{sub(a)}</span>
            </a>
          ))}
          <div style={{ display: 'flex', gap: 6, paddingTop: 8 }}>
            <button className="btn" style={{ flex: 1, justifyContent: 'center', height: 28 }} onClick={() => setAntForm({ id: null, d: blankAnt })}>Add antenna</button>
            {sel && <button className="btn" style={{ height: 28 }} onClick={() => setAntForm({ id: sel.id, d: { name: sel.name, type: sel.type, bands: sel.bands.join(', '), status: sel.status, notes: sel.notes } })}>Edit</button>}
          </div>
        </section>

        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          {antForm && (
            <form className="card" onSubmit={saveAnt} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2>{antForm.id ? `Edit ${nameOf(antForm.id)}` : 'Add antenna'}</h2>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '2 1 180px' }}><span className="lbl">NAME</span><input className="inp" autoFocus value={antForm.d.name} onChange={setA('name')} placeholder="Ladder line doublet" /></label>
                <label style={{ ...fld, flex: '1 1 140px' }}><span className="lbl">TYPE</span><input className="inp" value={antForm.d.type} onChange={setA('type')} placeholder="Doublet" /></label>
                <label style={{ ...fld, flex: '0 1 120px' }}><span className="lbl">STATUS</span>
                  <select className="inp" value={antForm.d.status} onChange={setA('status')}>{(Object.keys(STATE_LABEL) as AntStatus[]).map((s) => <option key={s} value={s}>{STATE_LABEL[s]}</option>)}</select></label>
              </div>
              <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                <label style={{ ...fld, flex: '1 1 180px' }}><span className="lbl">BANDS</span><input className="inp" value={antForm.d.bands} onChange={setA('bands')} placeholder="40m, 20m, 10m" /></label>
                <label style={{ ...fld, flex: '2 1 220px' }}><span className="lbl">NOTES</span><input className="inp" value={antForm.d.notes} onChange={setA('notes')} /></label>
              </div>
              <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                {antForm.id && <button type="button" className="btn br" style={{ marginRight: 'auto' }} onClick={() => sel && removeAnt(sel)}>Delete</button>}
                <button type="button" className="btn" onClick={() => setAntForm(null)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={!antForm.d.name.trim()}>Save</button>
              </div>
            </form>
          )}

          {!sel ? <div className="card empty">Add an antenna to measure it.</div> : <VnaPanel key={sel.id} antenna={sel} onNote={setNote} />}
        </div>
      </div>
    </>
  );
}
