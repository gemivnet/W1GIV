// Rigs: controllable and manual rigs plus accessories. Sample data until rig control exists; the station's own rig
// name and antenna come from the live station profile.
import { useEffect, useRef, useState } from 'react';
import { liveStation, useApp } from '../app';
import { PageHeader, Sample } from '../components/ui';
import { DEFAULT_ACTIVE, DEFAULT_SELECTED, GROUPS, RIGS, type Rig, type RigGroup } from '../sample/rigs';

const G = '#28A745', Y = '#E8A400', N = '#C7C7CC';
const dot = (r: Rig) => (r.power === 'live' ? G : r.power === 'scan' ? Y : N);
const tile = { background: '#F5F5F7', borderRadius: 10, padding: '10px 12px' } as const;
const STATION_RIG = 'ic7100';

export default function Rigs() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const [rigs, setRigs] = useState<Rig[]>(RIGS);
  const [selId, setSel] = useState(DEFAULT_SELECTED);
  const [activeId, setActive] = useState(DEFAULT_ACTIVE);
  const [scanning, setScanning] = useState(false);
  const [note, setNote] = useState('');
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState({ name: '', sub: '', group: 'manual' as RigGroup });
  const [editing, setEditing] = useState(false);
  const [preset, setPreset] = useState({ antenna: '', power: '', amp: '' });
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  // The USB rig is the station rig: show the live station's rig and antenna there when the profile has them.
  const shown = rigs.map((r) => {
    if (r.id !== STATION_RIG || !live) return r;
    const name = live.rig && !r.name.endsWith(live.rig) ? live.rig : r.name;
    const base = RIGS.find((x) => x.id === STATION_RIG)!.presets.antenna;
    // Only stand in for the sample antenna; a preset edited on this page wins.
    const antenna = r.presets.antenna === base && live.antenna ? live.antenna : r.presets.antenna;
    return { ...r, name, presets: { ...r.presets, antenna } };
  });
  const sel = shown.find((r) => r.id === selId) ?? shown[0];

  const controllable = shown.filter((r) => (r.group === 'usb' || r.group === 'civ') && r.power !== 'off').length;
  const manual = shown.filter((r) => r.group === 'manual').length;
  const accCount = shown.filter((r) => r.group === 'acc').length;

  const detail = useRef<HTMLElement>(null);
  function pick(id: string) {
    setSel(id); setEditing(false);
    // On a phone the detail sits under the long list: bring it into view.
    if (window.matchMedia('(max-width: 820px)').matches) requestAnimationFrame(() => detail.current?.scrollIntoView({ behavior: 'smooth', block: 'start' }));
  }
  function rescan() {
    setScanning(true); setNote('');
    timer.current = setTimeout(() => {
      const bus = shown.filter((r) => r.group === 'civ');
      const off = bus.filter((r) => r.power === 'off');
      setNote(`CI-V bus rescanned: ${bus.length - off.length} of ${bus.length} radios answered${off.length ? `. No answer from ${off.map((r) => r.name).join(', ')}.` : '.'}`);
      setScanning(false);
    }, 900);
  }
  function addRig() {
    const name = draft.name.trim();
    if (!name) return;
    const id = `rig-${Date.now()}`;
    const acc = draft.group === 'acc';
    const sub = draft.sub.trim();
    const r: Rig = {
      id, group: draft.group, name, sub: sub || (acc ? 'Accessory' : 'Manual rig'), state: acc ? 'Inline' : 'Manual', power: 'manual',
      desc: sub || (acc ? 'Logged as part of the chain' : 'Picked when logging'),
      note: acc ? 'Logged as part of the chain.' : 'Logged by name. Frequency and mode come from the QSO.',
      connection: [['Interface', 'None'], ['Control', 'Not computer controlled']],
      can: [{ label: 'Logged by name', ok: true }, { label: 'No freq read', ok: false }, { label: 'No power read', ok: false }],
      presets: { antenna: '', power: '', amp: 'None', qsos: '0' },
    };
    setRigs((x) => [...x, r]); setSel(id); setAdding(false); setDraft({ name: '', sub: '', group: 'manual' });
  }
  function removeRig(id: string) {
    const rest = rigs.filter((r) => r.id !== id);
    setRigs(rest); setEditing(false);
    if (selId === id) setSel(rest[0]?.id ?? '');
  }
  function startEdit() { setPreset({ antenna: sel!.presets.antenna, power: sel!.presets.power, amp: sel!.presets.amp }); setEditing(true); }
  function saveEdit() {
    setRigs((x) => x.map((r) => (r.id === sel!.id ? { ...r, presets: { ...r.presets, ...preset } } : r)));
    setEditing(false);
  }

  const controlled = !!sel && (sel.group === 'usb' || sel.group === 'civ');
  const status = !sel ? null : sel.power === 'live' ? <span className="chip ok">Live · polled every 250 ms</span>
    : sel.power === 'scan' ? <span className="chip warn">Scanning · driven by Scanner</span>
    : sel.power === 'off' ? <span className="chip">Powered off</span>
    : <span className="chip">{sel.group === 'acc' ? 'Accessory' : 'Manual · not controlled'}</span>;
  const tiles: [string, string, boolean][] = sel ? [['ANTENNA', sel.presets.antenna, false], ['POWER', sel.presets.power, true], ['AMP', sel.presets.amp, false], ['QSOS', sel.presets.qsos, true]] : [];
  const visibleTiles = tiles.filter(([, v]) => v);

  return (
    <>
      <PageHeader title="Rigs" sub={`${controllable} controllable · ${manual} manual · ${accCount} accessories`}>
        <Sample what="Rig control" />
        <button className="btn" disabled={scanning} onClick={rescan}>{scanning ? 'Rescanning…' : 'Rescan CI-V bus'}</button>
        <button className="btn bp" onClick={() => setAdding(true)}>Add rig</button>
      </PageHeader>

      {note && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section aria-label="Rig list" style={{ flex: '0 1 400px', minWidth: 'min(320px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          {adding && (
            <form className="card" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }} onSubmit={(e) => { e.preventDefault(); addRig(); }}>
              <h2>Add rig</h2>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">NAME</span>
                <input className="inp" autoFocus value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} placeholder="Yaesu FT-101E" /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">NOTE</span>
                <input className="inp" value={draft.sub} onChange={(e) => setDraft({ ...draft, sub: e.target.value })} placeholder="Tube hybrid" /></label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="lbl">KIND</span>
                <select className="inp" value={draft.group} onChange={(e) => setDraft({ ...draft, group: e.target.value as RigGroup })}>
                  <option value="manual">Manual rig (picked when logging)</option><option value="acc">Accessory (part of the chain)</option>
                </select></label>
              <div style={{ fontSize: 12, color: 'var(--muted)' }}>Controllable rigs show up by themselves after a CI-V rescan.</div>
              <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                <button type="button" className="btn" onClick={() => setAdding(false)}>Cancel</button>
                <button type="submit" className="btn bp" disabled={!draft.name.trim()}>Add</button>
              </div>
            </form>
          )}
          {GROUPS.map((g) => {
            const list = shown.filter((r) => r.group === g.key);
            if (!list.length) return null;
            return (
              <div key={g.key} className="card" style={{ overflow: 'hidden' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '10px 14px', background: '#FAFAFB', borderBottom: '1px solid var(--line2)' }}>
                  <span className="lbl">{g.label}</span><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>{g.sub}</span>
                </div>
                {list.map((r) => (
                  <a key={r.id} href={`#${r.id}`} aria-current={r.id === sel?.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); pick(r.id); }}
                    style={{ display: 'flex', alignItems: 'center', gap: 12, padding: '10px 14px', borderTop: '1px solid var(--line2)', textDecoration: 'none', color: 'var(--ink)', background: r.id === sel?.id ? '#F3F8FE' : 'transparent' }}>
                    <span style={{ width: 8, height: 8, borderRadius: '50%', flex: 'none', background: dot(r) }} />
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ fontSize: 14, fontWeight: 600, display: 'flex', alignItems: 'center', gap: 6 }}>{r.name}{r.id === activeId && <span className="chip info" style={{ height: 18, fontSize: 11 }}>Active</span>}</div>
                      <div style={{ fontSize: 12, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{r.sub}</div>
                    </div>
                    <span className="m" style={{ fontSize: 12, color: 'var(--ink2)' }}>{r.state}</span>
                  </a>
                ))}
              </div>
            );
          })}
        </section>

        {sel ? (
          <section ref={detail} aria-label={sel.name} style={{ scrollMarginTop: 64, flex: '1 1 520px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <div className="card" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                <div>
                  <div style={{ fontSize: 22, fontWeight: 700, letterSpacing: '-0.01em' }}>{sel.name}</div>
                  <div style={{ fontSize: 13, color: 'var(--muted)' }}>{sel.desc}</div>
                </div>
                <div style={{ flex: 1 }} />
                {sel.id === STATION_RIG && live && <span className="chip info">Station rig</span>}
                {status}
                {controlled && sel.power !== 'off' && (
                  sel.id === activeId
                    ? <button className="btn" disabled>Active</button>
                    : <button className="btn bp" onClick={() => setActive(sel.id)}>Make active</button>
                )}
                {!controlled && <button className="btn br" onClick={() => removeRig(sel.id)}>Remove</button>}
              </div>
              {sel.freq ? (
                <div style={{ display: 'flex', alignItems: 'flex-end', gap: 16, flexWrap: 'wrap', background: '#F5F5F7', borderRadius: 12, padding: '14px 16px' }}>
                  <div><div className="lbl">FREQUENCY</div><div className="m" style={{ fontSize: 36, fontWeight: 500, letterSpacing: '-0.02em' }}>{sel.freq}</div></div>
                  <div><div className="lbl">MODE</div><div style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{sel.mode}</div></div>
                  <div><div className="lbl">MEMORY</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{sel.memory}</div></div>
                  <div style={{ flex: 1 }} />
                  <span style={{ fontSize: 12, color: 'var(--muted)', paddingBottom: 6 }}>{sel.note}</span>
                </div>
              ) : (
                <div style={{ background: '#F5F5F7', borderRadius: 12, padding: '14px 16px', fontSize: 13, color: 'var(--ink2)' }}>{sel.note}</div>
              )}
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(260px,1fr))', gap: 16 }}>
              <div className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <h2>Connection</h2>
                <div className="kv" style={{ gridTemplateColumns: '130px 1fr' }}>
                  {sel.connection.flatMap(([k, v, mono]) => [<span key={`k${k}`}>{k}</span>, <span key={`v${k}`} className={mono ? 'm' : undefined}>{v}</span>])}
                </div>
              </div>
              <div className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <h2>Can do</h2>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {sel.can.map((c) => <span key={c.label} className={c.ok ? 'chip ok' : 'chip'}>{c.label}</span>)}
                </div>
                <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5 }}>Unsupported values come from your session presets when you log.</div>
              </div>
            </div>

            {(visibleTiles.length > 0 || editing) && (
              <div className="card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <h2>Logging presets</h2><div style={{ flex: 1 }} />
                  {editing ? (
                    <>
                      <button className="btn" style={{ height: 28 }} onClick={() => setEditing(false)}>Cancel</button>
                      <button className="btn bp" style={{ height: 28 }} onClick={saveEdit}>Save</button>
                    </>
                  ) : <button className="btn" style={{ height: 28 }} onClick={startEdit}>Edit</button>}
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(140px,1fr))', gap: 10 }}>
                  {editing ? (
                    <>
                      {(['antenna', 'power', 'amp'] as const).map((k) => (
                        <label key={k} style={{ ...tile, display: 'flex', flexDirection: 'column', gap: 4 }}>
                          <span className="lbl">{k.toUpperCase()}</span>
                          <input className="inp" style={{ height: 30, fontSize: 13 }} value={preset[k]} onChange={(e) => setPreset({ ...preset, [k]: e.target.value })} />
                        </label>
                      ))}
                      <div style={tile}><div className="lbl">QSOS</div><div className="m" style={{ fontSize: 14, fontWeight: 600 }}>{sel.presets.qsos || '0'}</div></div>
                    </>
                  ) : visibleTiles.map(([k, v, mono]) => (
                    <div key={k} style={tile}><div className="lbl">{k}</div><div className={mono ? 'm' : undefined} style={{ fontSize: 14, fontWeight: 600 }}>{v}</div></div>
                  ))}
                </div>
              </div>
            )}
          </section>
        ) : <div className="card empty" style={{ flex: '1 1 520px' }}>No rigs. Add one or rescan the CI-V bus.</div>}
      </div>
    </>
  );
}
