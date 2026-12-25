// Station Computer: the paired station apps (station/ in the repo) that run rigctld and WSJT-X beside the radio, what
// each found (serial ports, sound devices, WSJT-X, hamlib), how its jobs are, its version against this server's, and
// the radio and sound devices it should use (/api/station/*).
import { useEffect, useState, type FormEvent } from 'react';
import { stationApi, type Agent, type StationConfig } from '../api/setup';
import { useLoad } from '../api';
import { Failed, Loading, PageHeader, useConfirm, useNotes } from '../components/ui';
import { StationPair } from '../components/StationPair';
import { StartWsjtx } from '../components/digital/Held';
import { ago } from '../format';

const BAUDS = [4800, 9600, 19200, 38400, 57600, 115200];
const JOBS: { key: keyof NonNullable<StationConfig['jobs']>; label: string; help: string }[] = [
  { key: 'drive', label: 'Transmit audio level', help: 'Keeps ALC low by setting the radio sound card\'s playback level.' },
  { key: 'noise', label: 'Receive noise meter', help: 'Listens to the receive audio for the Noise page. Receive only.' },
  { key: 'vna', label: 'NanoVNA', help: 'Runs the Antennas page\'s sweeps when a NanoVNA is plugged in.' },
  { key: 'clock', label: 'Radio clock', help: 'Sets the radio\'s clock when it is more than 2 minutes off.' },
];

function JobLine({ a }: { a: Agent }) {
  const jobs = Object.entries(a.jobs ?? {});
  if (!jobs.length) return <span className="ss-muted">No report yet</span>;
  return (
    <span style={{ display: 'inline-flex', gap: 6, flexWrap: 'wrap' }}>
      {jobs.map(([k, j]) => <span key={k} className={j.state === 'ok' ? 'ss-tag ss-good' : j.state === 'off' || j.state === 'waiting' ? 'ss-tag' : 'ss-tag ss-warn'} title={j.detail}>{k}: {j.state}</span>)}
    </span>
  );
}

// the radios the station app's CI-V bus knows (station/src/civ.ts), with their usual addresses
const CIV_MODELS: { model: string; label: string; address: string }[] = [
  { model: 'IC-735', label: 'IC-735', address: '04' }, { model: 'IC-275', label: 'IC-275A/E/H', address: '10' },
  { model: 'IC-375', label: 'IC-375A', address: '12' }, { model: 'IC-475', label: 'IC-475A/E/H', address: '14' },
  { model: 'IC-575', label: 'IC-575A/H', address: '16' }, { model: 'IC-1275', label: 'IC-1275A/E', address: '18' },
  { model: 'IC-R7000', label: 'IC-R7000', address: '08' }, { model: 'IC-R7100', label: 'IC-R7100', address: '34' },
];

/** A CI-V bus (CT-17) with old Icoms on one serial port; each radio gets a rigctld port the Rigs page can use. */
function CivFields({ a, c, setC }: { a: Agent; c: StationConfig; setC: (c: StationConfig) => void }) {
  const civ = c.civ;
  const serial = a.devices?.serial ?? [];
  const set = (v: Partial<NonNullable<StationConfig['civ']>>) => setC({ ...c, civ: { port: civ?.port ?? '', radios: civ?.radios ?? [], ...civ, ...v } });
  const radios = civ?.radios ?? [];
  const nextPort = () => { let p = 4533; while (radios.some((r) => r.tcp === p) || p === (c.radio?.rigctldPort ?? 4532)) p++; return p; };
  const host = a.addresses[0] ?? a.host ?? 'this computer';
  return (
    <fieldset style={{ border: 0, padding: 0, margin: 0, display: 'flex', flexDirection: 'column', gap: 10 }}>
      <legend className="ss-label" style={{ marginBottom: 6 }}>CI-V BUS (old Icoms on one interface, such as a CT-17)</legend>
      {!civ ? (
        <div><button className="ss-btn" type="button" onClick={() => set({ port: '', radios: [] })}>Add a CI-V bus</button></div>
      ) : (
        <>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'flex-end' }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '1 1 200px' }}><span className="ss-label">Serial port</span>
              <input className="ss-input m" list={`civports-${a.id}`} value={civ.port} onChange={(e) => set({ port: e.target.value })} placeholder={serial.length ? 'Choose or type' : 'COM9 or /dev/serial/by-id/...'} />
              <datalist id={`civports-${a.id}`}>{serial.map((s) => <option key={s.path} value={s.path}>{s.name ?? ''}</option>)}</datalist>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '0 1 110px' }}><span className="ss-label">Baud</span>
              <select className="ss-input" value={civ.baud ?? 1200} onChange={(e) => set({ baud: Number(e.target.value) })}>{[300, 1200, 4800, 9600, 19200].map((b) => <option key={b} value={b}>{b}</option>)}</select>
            </label>
            <button className="ss-btn" type="button" onClick={() => setC({ ...c, civ: undefined })}>Remove the bus</button>
          </div>
          {radios.map((r, i) => {
            const st = a.civ?.radios.find((x) => x.tcp === r.tcp && x.model === r.model);
            const setR = (v: Partial<typeof r>) => set({ radios: radios.map((x, j) => (j === i ? { ...x, ...v } : x)) });
            return (
              <div key={i} style={{ display: 'flex', gap: 10, flexWrap: 'wrap', alignItems: 'flex-end' }}>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '1 1 160px' }}><span className="ss-label">Radio</span>
                  <select className="ss-input" value={r.model} onChange={(e) => setR({ model: e.target.value })}>{CIV_MODELS.map((m) => <option key={m.model} value={m.model}>{m.label}</option>)}</select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '0 1 110px' }}><span className="ss-label">CI-V address</span>
                  <input className="ss-input m" value={r.address ?? ''} placeholder={CIV_MODELS.find((m) => m.model === r.model)?.address} onChange={(e) => setR({ address: e.target.value || undefined })} />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '0 1 110px' }}><span className="ss-label">rigctld port</span>
                  <input className="ss-input m" type="number" value={r.tcp} onChange={(e) => setR({ tcp: Number(e.target.value) })} />
                </label>
                <span style={{ flex: '2 1 220px', fontSize: 13, paddingBottom: 8 }}>
                  {!st ? <span className="ss-muted">Saved settings reach the station app within a minute</span>
                    : st.answering ? <span className="ss-tag ss-good">Answering</span>
                    : st.answering === false ? <span style={{ color: 'var(--warn-ink)' }}>Not answering{st.detail ? `: ${st.detail}` : ''}</span>
                    : <span className="ss-muted">Not asked yet</span>}
                  <span className="ss-muted"> · Rigs page address {host}:{r.tcp}</span>
                </span>
                <button className="ss-btn" type="button" aria-label={`Remove ${r.model}`} onClick={() => set({ radios: radios.filter((_, j) => j !== i) })}>Remove</button>
              </div>
            );
          })}
          <div><button className="ss-btn" type="button" onClick={() => set({ radios: [...radios, { model: 'IC-R7100', tcp: nextPort() }] })}>Add a radio on this bus</button></div>
          <span className="ss-muted" style={{ fontSize: 12 }}>Frequency, mode, memories and the S-meter (where the radio has one) over CI-V. Nothing on this bus can transmit. Turn CI-V transceive off on each radio and give every radio its own address.</span>
        </>
      )}
    </fieldset>
  );
}

function AgentCard({ a, server, onChange }: { a: Agent; server: string; onChange: () => void }) {
  const say = useNotes();
  const confirm = useConfirm();
  const [c, setC] = useState<StationConfig>(a.config);
  const [name, setName] = useState(a.name);
  const [err, setErr] = useState('');
  const [filter, setFilter] = useState('');
  useEffect(() => { setC(a.config); setName(a.name); }, [a.id, a.config, a.name]);
  const radio = c.radio ?? { model: 0, port: '' };
  const setRadio = (r: Partial<NonNullable<StationConfig['radio']>>) => setC({ ...c, radio: { ...radio, ...r } });
  const models = (a.models ?? []).filter((m) => !filter || `${m.maker} ${m.name} ${m.model}`.toLowerCase().includes(filter.toLowerCase())).slice(0, 200);
  const current = a.models?.find((m) => m.model === radio.model);
  async function save(e: FormEvent) {
    e.preventDefault(); setErr('');
    const config = { ...c, radio: radio.model ? { ...radio, port: radio.port.trim() } : undefined };
    try { await stationApi.update(a.id, { name, config }); say(`${name} saved. The station app picks it up within a minute.`, { tone: 'ok' }); onChange(); } catch (x) { setErr((x as Error).message); }
  }
  async function unpair() {
    if (!await confirm({ title: `Unpair ${a.name}?`, body: 'Its station app stops being able to talk to this server until it is paired again.', action: 'Unpair', danger: true })) return;
    try { await stationApi.unpair(a.id); onChange(); } catch (x) { say((x as Error).message, { tone: 'bad' }); }
  }
  const serial = a.devices?.serial ?? [];
  return (
    <form className="ss-panel" aria-label={a.name} onSubmit={save} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
        <input className="ss-input" aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} style={{ fontWeight: 600, fontSize: 15, flex: '0 1 240px' }} />
        <span className={a.online ? 'ss-tag ss-good' : 'ss-tag ss-bad'}>{a.online ? 'Online' : a.lastSeen ? `Last seen ${ago(a.lastSeen)}` : 'Never seen'}</span>
        <span className="ss-tag">{a.platform === 'win32' ? 'Windows' : a.platform === 'linux' ? 'Linux' : a.platform ?? '?'}{a.host ? ` · ${a.host}` : ''}</span>
        <span className={a.upToDate ? 'ss-tag' : 'ss-tag ss-warn'} title={a.update?.detail}>{a.version ? `Version ${a.version}` : 'Version unknown'}{!a.upToDate ? ` · server is ${server}${a.update?.state ? `, ${a.update.state}` : ''}` : ''}</span>
      </div>
      <dl className="ss-kv" style={{ gridTemplateColumns: '110px 1fr', gap: '6px 12px' }}>
        <dt>WSJT-X</dt><dd style={{ display: 'flex', flexDirection: 'column', gap: 6 }}><span>{a.wsjtx?.found ? `${a.wsjtx.version ?? 'found'}${a.wsjtx.running ? ' · running' : ' · not running'}` : <span style={{ color: 'var(--warn-ink)' }}>Not found: install WSJT-X</span>}</span>
          {a.online && a.wsjtx?.found && !a.wsjtx.running && a.config.wsjtx?.manage !== false && a.radio?.present && <StartWsjtx compact />}</dd>
        <dt>hamlib</dt><dd>{a.hamlib?.found ? a.hamlib.version ?? 'found' : <span style={{ color: 'var(--warn-ink)' }}>rigctld not found</span>}</dd>
        <dt>Radio</dt><dd>{a.radio?.present ? (a.radio.answering ? 'Connected and answering' : 'Connected, not answering') : 'Not connected (off or unplugged)'}{a.radio?.detail ? ` · ${a.radio.detail}` : ''}</dd>
        <dt>Jobs</dt><dd><JobLine a={a} /></dd>
      </dl>
      {a.problems.length > 0 && <ul style={{ margin: 0, paddingLeft: 18, color: 'var(--warn-ink)' }}>{a.problems.map((p) => <li key={p}>{p}</li>)}</ul>}
      <fieldset style={{ border: 0, padding: 0, margin: 0, display: 'flex', flexDirection: 'column', gap: 10 }}>
        <legend className="ss-label" style={{ marginBottom: 6 }}>RADIO (hamlib rigctld on this computer)</legend>
        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '2 1 260px' }}><span className="ss-label">Model</span>
            {a.models?.length ? (
              <>
                <input className="ss-input" placeholder="Type to search, for example IC-7300" value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Search radio models" />
                <select className="ss-input" value={radio.model || ''} onChange={(e) => setRadio({ model: Number(e.target.value) })} aria-label="Radio model">
                  <option value="">{current ? `${current.maker} ${current.name}` : 'Choose the radio'}</option>
                  {models.map((m) => <option key={m.model} value={m.model}>{m.maker} {m.name} ({m.model})</option>)}
                </select>
              </>
            ) : <input className="ss-input m" type="number" placeholder="hamlib model number" value={radio.model || ''} onChange={(e) => setRadio({ model: Number(e.target.value) })} />}
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '1 1 200px' }}><span className="ss-label">Serial port</span>
            <input className="ss-input m" list={`ports-${a.id}`} value={radio.port} onChange={(e) => setRadio({ port: e.target.value })} placeholder={serial.length ? 'Choose or type' : 'COM6 or /dev/serial/by-id/...'} />
            <datalist id={`ports-${a.id}`}>{serial.map((s) => <option key={s.path} value={s.path}>{s.name ?? ''}</option>)}</datalist>
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '0 1 110px' }}><span className="ss-label">Baud</span>
            <select className="ss-input" value={radio.baud ?? 19200} onChange={(e) => setRadio({ baud: Number(e.target.value) })}>{BAUDS.map((b) => <option key={b} value={b}>{b}</option>)}</select>
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '0 1 110px' }}><span className="ss-label">CI-V address</span>
            <input className="ss-input m" placeholder="Icom only" value={radio.civ ?? ''} onChange={(e) => setRadio({ civ: e.target.value || undefined })} />
          </label>
        </div>
      </fieldset>
      <CivFields a={a} c={c} setC={setC} />
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        {(['playback', 'capture'] as const).map((k) => (
          <label key={k} style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '1 1 260px' }}><span className="ss-label">{k === 'playback' ? 'Sound to the radio (transmit)' : 'Sound from the radio (receive)'}</span>
            <select className="ss-input" value={c.audio?.[k] ?? ''} onChange={(e) => setC({ ...c, audio: { ...c.audio, [k]: e.target.value || undefined } })}>
              <option value="">{(a.devices?.[k] ?? []).length ? 'Choose a device' : 'No devices reported yet'}</option>
              {(a.devices?.[k] ?? []).map((d) => <option key={d} value={d}>{d}</option>)}
            </select>
          </label>
        ))}
      </div>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <label className="ss-check" style={{ display: 'flex', gap: 8, alignItems: 'center' }}><input type="checkbox" checked={c.wsjtx?.manage !== false} onChange={(e) => setC({ ...c, wsjtx: { ...c.wsjtx, manage: e.target.checked } })} /> Start WSJT-X and rigctld when the radio is connected, stop them when it goes</label>
        {JOBS.map((j) => (
          <label className="ss-check" key={j.key} style={{ display: 'flex', gap: 8, alignItems: 'center' }} title={j.help}><input type="checkbox" checked={c.jobs?.[j.key] !== false} onChange={(e) => setC({ ...c, jobs: { ...c.jobs, [j.key]: e.target.checked } })} /> {j.label} <span className="ss-muted" style={{ fontSize: 12 }}>{j.help}</span></label>
        ))}
        <label className="ss-check" style={{ display: 'flex', gap: 8, alignItems: 'center' }}><input type="checkbox" checked={c.autoUpdate !== false} onChange={(e) => setC({ ...c, autoUpdate: e.target.checked })} /> Update to this server's version by itself, only when nothing has transmitted for 30 minutes</label>
      </div>
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
      <div style={{ display: 'flex', gap: 10 }}>
        <button className="ss-btn ss-btn-primary" type="submit">Save</button>
        <button className="ss-btn" type="button" onClick={() => void unpair()}>Unpair</button>
      </div>
    </form>
  );
}

export default function Station() {
  const load = useLoad(() => stationApi.agents(), []);
  useEffect(() => { const t = setInterval(load.reload, 15_000); return () => clearInterval(t); }, [load.reload]);
  const d = load.data;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 18, maxWidth: 900 }}>
      <PageHeader title="Station Computer" sub="The computer beside the radio: it runs rigctld and WSJT-X and does what WSJT-X's network link cannot." />
      {load.error && <Failed error={load.error} retry={load.reload} />}
      {!d && !load.error && <Loading />}
      {d && d.agents.map((a) => <AgentCard key={a.id} a={a} server={d.server.version} onChange={load.reload} />)}
      {d && (
        <section className="ss-panel" aria-label="Pair a station computer" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
          <h2 style={{ margin: 0, fontSize: 15 }}>{d.agents.length ? 'Pair another station computer' : 'Pair the station computer'}</h2>
          <StationPair />
        </section>
      )}
    </div>
  );
}
