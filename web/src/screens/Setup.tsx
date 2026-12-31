// First-run setup: the steps a new station goes through, each one saved as it is done and shown done afterwards, so
// the page can be left and picked up again. The control operator warning (accepted once), station profile, LoTW login and certificate, QRZ, Club Log, HamQTH and World Radio League (optional),
// the station computer. Everything here can be changed later on Settings, Station Profiles and Station Computer.
import { useState, type FormEvent, type ReactNode } from 'react';
import { setupApi, type SetupState } from '../api/setup';
import { profilesApi, gpsGrid } from '../api/stations';
import { useLoad } from '../api';
import { useApp } from '../app';
import { Failed, Loading, PageHeader, useNotes } from '../components/ui';
import { SettingsForm } from '../components/SettingsForm';
import { StationPair } from '../components/StationPair';
import { Link } from '../router';
import { CONTROL_OPERATOR, NO_LOGIN, NOT_US, PSK_REPORTER } from '../legal/texts';

function Step({ n, title, done, optional, children, open }: { n: number; title: string; done: boolean; optional?: boolean; children: ReactNode; open: boolean }) {
  return (
    <details className="ss-panel" open={open} style={{ padding: '14px 18px' }}>
      <summary style={{ cursor: 'pointer', display: 'flex', gap: 10, alignItems: 'center', listStyle: 'none' }}>
        <span aria-hidden="true" style={{ width: 24, height: 24, borderRadius: 'var(--radius-sm)', display: 'inline-flex', alignItems: 'center', justifyContent: 'center', fontSize: 12, fontWeight: 700, background: done ? 'var(--good-ink)' : 'var(--sunken)', color: done ? 'var(--surface)' : 'var(--ink)' }}>{done ? '✓' : n}</span>
        <span style={{ fontWeight: 600, fontSize: 15, flex: 1 }}>{title}</span>
        <span className={done ? 'ss-tag ss-good' : optional ? 'ss-tag' : 'ss-tag ss-warn'}>{done ? 'Done' : optional ? 'Optional' : 'To do'}</span>
      </summary>
      <div style={{ paddingTop: 14, display: 'flex', flexDirection: 'column', gap: 12 }}>{children}</div>
    </details>
  );
}

const field = (label: string, value: string, set: (v: string) => void, opts: { ph?: string; mono?: boolean; w?: number; type?: string; required?: boolean } = {}) => (
  <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: `1 1 ${opts.w ?? 160}px`, minWidth: 0 }}><span className="ss-label">{label}</span>
    <input className={opts.mono ? 'ss-input m' : 'ss-input'} type={opts.type ?? 'text'} required={opts.required} placeholder={opts.ph} value={value} onChange={(e) => set(e.target.value)} /></label>
);

function ProfileStep({ onDone }: { onDone: () => void }) {
  const say = useNotes();
  const [call, setCall] = useState(''), [grid, setGrid] = useState(''), [state, setState] = useState(''), [name, setName] = useState('Home');
  const [err, setErr] = useState('');
  async function submit(e: FormEvent) {
    e.preventDefault(); setErr('');
    try { await profilesApi.create({ kind: 'fixed', name, callsign: call.trim().toUpperCase(), grid: grid.trim(), state: state.trim().toUpperCase() || undefined, upload: true }); say('Station profile saved.', { tone: 'ok' }); onDone(); } catch (x) { setErr((x as Error).message); }
  }
  return (
    <form onSubmit={submit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      <p style={{ margin: 0 }}>A station profile is one place you operate from. Every QSO belongs to one, by the grid it was made from. Portable and mobile profiles, and an archive for a place you moved away from, are on Station Profiles.</p>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        {field('Callsign', call, (v) => setCall(v.toUpperCase()), { ph: 'N0CALL', mono: true, required: true, w: 120 })}
        {field('Name', name, setName, { w: 140, required: true })}
        {field('Grid (6 characters)', grid, setGrid, { ph: 'DM79wa', mono: true, required: true, w: 120 })}
        {field('State', state, (v) => setState(v.toUpperCase()), { ph: 'IL', w: 60 })}
      </div>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-primary" type="submit">Save the profile</button>
        <button className="ss-btn" type="button" onClick={() => gpsGrid().then(setGrid, (x: Error) => setErr(x.message))}>Use my location for the grid</button>
      </div>
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
    </form>
  );
}

const CLASSES = [
  { value: 'technician', label: 'US Technician' }, { value: 'general', label: 'US General' }, { value: 'advanced', label: 'US Advanced' },
  { value: 'extra', label: 'US Amateur Extra' }, { value: 'other', label: 'Not a US license' },
];

/** Step 0: the control operator warning, read and accepted before anything can transmit. */
function OperatorStep({ s, onDone }: { s: SetupState; onDone: () => void }) {
  const say = useNotes();
  const [cls, setCls] = useState(s.steps.operator.licenseClass ?? '');
  const [psk, setPsk] = useState(s.steps.operator.psk);
  const [ack, setAck] = useState(false);
  const [err, setErr] = useState('');
  async function submit(e: FormEvent) {
    e.preventDefault(); setErr('');
    if (!ack) { setErr('Tick the box to say you have read this.'); return; }
    try { await setupApi.operator({ ack: true, licenseClass: cls, psk }); say('Saved.', { tone: 'ok' }); onDone(); } catch (x) { setErr((x as Error).message); }
  }
  return (
    <form onSubmit={submit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      <p style={{ margin: 0 }}>{CONTROL_OPERATOR}</p>
      <p style={{ margin: 0 }}>{NO_LOGIN}</p>
      <label style={{ display: 'flex', flexDirection: 'column', gap: 4, maxWidth: 320 }}><span className="ss-label">Your license class</span>
        <select className="ss-input" value={cls} onChange={(e) => setCls(e.target.value)}>
          <option value="">Not set: nothing is checked</option>
          {CLASSES.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}
        </select>
      </label>
      {cls === 'other' && <p style={{ margin: 0 }}>{NOT_US}</p>}
      <label className="ss-check" style={{ display: 'flex', gap: 8, alignItems: 'flex-start' }}><input type="checkbox" checked={psk} onChange={(e) => setPsk(e.target.checked)} />
        <span>{PSK_REPORTER} You can change this on the Digital page.</span></label>
      <label className="ss-check" style={{ display: 'flex', gap: 8, alignItems: 'flex-start', fontWeight: 600 }}><input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} />
        <span>I have read this. I am the control operator of this station and responsible for what it transmits.</span></label>
      <div><button className="ss-btn ss-btn-primary" type="submit">Save</button></div>
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
    </form>
  );
}

function LotwTest() {
  const [r, setR] = useState<{ ok: boolean; error?: string } | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
      <button className="ss-btn" type="button" disabled={busy} onClick={() => { setBusy(true); setupApi.testLotw().then(setR, (e: Error) => setR({ ok: false, error: e.message })).finally(() => setBusy(false)); }}>{busy ? 'Asking LoTW…' : 'Test the login'}</button>
      {r && <span className={r.ok ? 'ss-tag ss-good' : 'ss-tag ss-bad'}>{r.ok ? 'LoTW accepted the login' : r.error}</span>}
    </div>
  );
}

function CertificateStep({ s, onDone }: { s: SetupState; onDone: () => void }) {
  const say = useNotes();
  const [mode, setMode] = useState<'have' | 'request'>('have');
  const [file, setFile] = useState<File | null>(null);
  const [pass, setPass] = useState('');
  const [err, setErr] = useState('');
  const [f, setF] = useState<Record<string, string>>({ name: '', addr1: '', addr2: '', city: '', state: '', zip: '', email: '', notBefore: '' });
  const [made, setMade] = useState<{ file: string; download: string } | null>(null);
  const set = (k: string) => (v: string) => setF({ ...f, [k]: v });
  const c = s.steps.certificate;
  async function upload(e: FormEvent) {
    e.preventDefault(); setErr('');
    if (!file) return;
    try { const r = await setupApi.uploadCert(file, /\.p12$/i.test(file.name) ? pass : undefined); if (r.installed) { say('Certificate installed. Waiting QSOs go up to LoTW now.', { tone: 'ok' }); onDone(); } else setErr(r.detail); } catch (x) { setErr((x as Error).message); }
  }
  async function request(e: FormEvent) {
    e.preventDefault(); setErr('');
    try { setMade(await setupApi.requestCert(f)); onDone(); } catch (x) { setErr((x as Error).message); }
  }
  if (c.done) return <p style={{ margin: 0 }}>Installed: {c.active.map((a) => `${a.call}${a.expires ? `, valid until ${a.expires.slice(0, 10)}` : ''}`).join('; ')}. Uploads are signed with it.</p>;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      <p style={{ margin: 0 }}>Uploads to LoTW are signed with your ARRL certificate. Its private key stays on this server.</p>
      <div className="ss-seg" role="tablist" style={{ alignSelf: 'flex-start' }}>
        <button type="button" role="tab" aria-selected={mode === 'have'} className={mode === 'have' ? 'on' : undefined} onClick={() => setMode('have')}>I have a certificate</button>
        <button type="button" role="tab" aria-selected={mode === 'request'} className={mode === 'request' ? 'on' : undefined} onClick={() => setMode('request')}>Request a new one</button>
      </div>
      {mode === 'have' ? (
        <form onSubmit={upload} style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <span>A <span className="m">.p12</span> backup from TQSL on another computer (TQSL, Callsign Certificates, Save), or the <span className="m">.tq6</span> ARRL emailed for a request made on this server.</span>
          <input type="file" accept=".p12,.tq6" onChange={(e) => setFile(e.target.files?.[0] ?? null)} aria-label="Certificate file" />
          {file && /\.p12$/i.test(file.name) && field('Passphrase the .p12 was saved with', pass, setPass, { type: 'password', w: 240 })}
          <div><button className="ss-btn ss-btn-primary" type="submit" disabled={!file}>Install</button></div>
        </form>
      ) : made || c.requests.length ? (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <span>Request made. Upload it on the LoTW website (Your Account, Request a certificate, upload the .tq5). ARRL checks it, then emails a .tq6: install that here with "I have a certificate".</span>
          {(made ? [made.file] : c.requests).map((r) => <a key={r} className="ss-btn" style={{ alignSelf: 'flex-start' }} href={`/api/setup/certificate/request/${encodeURIComponent(r)}`}>Download {r}</a>)}
          <button type="button" className="linkbtn" style={{ alignSelf: 'flex-start' }} onClick={() => { setMade(null); s.steps.certificate.requests = []; setMode('request'); }}>Make another request</button>
        </div>
      ) : (
        <form onSubmit={request} style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <span>For {s.steps.profile.callsign ?? 'your callsign'}. The name and address must match your license; ARRL checks them.</span>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {field('Name', f.name!, set('name'), { required: true, w: 220 })}
            {field('Email', f.email!, set('email'), { type: 'email', required: true, w: 220 })}
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {field('Address', f.addr1!, set('addr1'), { required: true, w: 260 })}
            {field('Address line 2', f.addr2!, set('addr2'), { w: 160 })}
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {field('City', f.city!, set('city'), { required: true })}
            {field('State', f.state!, (v) => set('state')(v.toUpperCase()), { w: 60 })}
            {field('ZIP', f.zip!, set('zip'), { required: true, w: 90 })}
            {field('First QSO date it covers', f.notBefore!, set('notBefore'), { type: 'date', required: true, w: 160 })}
          </div>
          <div><button className="ss-btn ss-btn-primary" type="submit">Make the request</button></div>
        </form>
      )}
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
    </div>
  );
}

export default function Setup() {
  const st = useLoad(() => setupApi.state(), []);
  const settings = useLoad(() => setupApi.settings(), []);
  const { refresh } = useApp();
  const reload = () => { st.reload(); settings.reload(); refresh(); };
  const s = st.data;
  if (st.error) return <Failed error={st.error} retry={st.reload} />;
  if (!s || !settings.data) return <Loading />;
  const order: (keyof SetupState['steps'])[] = ['operator', 'profile', 'lotw', 'certificate', 'station'];
  const next = order.find((k) => !s.steps[k].done);
  const list = settings.data.settings;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 14, maxWidth: 820 }}>
      <PageHeader title="Set up W1GIV" sub={next ? 'A few steps, each saved as you go. Come back to this page any time.' : <>All set. Everything here can be changed on <Link to="/settings">Settings</Link>, <Link to="/stations">Station Profiles</Link> and <Link to="/station">Station Computer</Link>.</>} />
      <Step n={1} title="Before you transmit" done={s.steps.operator.done} open={next === 'operator'}>
        {s.steps.operator.done
          ? <p style={{ margin: 0 }}>Read and accepted on {new Date(s.steps.operator.at!).toLocaleDateString()}. License class and PSK Reporter can be changed on <Link to="/settings">Settings</Link> and the Digital page.</p>
          : <OperatorStep s={s} onDone={reload} />}
      </Step>
      <Step n={2} title="Your station" done={s.steps.profile.done} open={next === 'profile'}>
        {s.steps.profile.done ? <p style={{ margin: 0 }}>{s.steps.profile.stations} profile{s.steps.profile.stations === 1 ? '' : 's'} for {s.steps.profile.callsign}. <Link to="/stations">Station Profiles</Link></p> : <ProfileStep onDone={reload} />}
      </Step>
      <Step n={3} title="Logbook of The World login" done={s.steps.lotw.done} open={next === 'lotw'}>
        <p style={{ margin: 0 }}>W1GIV downloads every QSO and QSL from LoTW each night, and uploads what LoTW is missing.</p>
        <SettingsForm settings={list} keys={['LOTW_USERNAME', 'LOTW_PASSWORD']} onSaved={reload} />
        {s.steps.lotw.done && <LotwTest />}
      </Step>
      <Step n={4} title="LoTW certificate" done={s.steps.certificate.done} open={next === 'certificate'}>
        <CertificateStep s={s} onDone={reload} />
      </Step>
      <Step n={5} title="Station computer" done={s.steps.station.done} open={next === 'station'}>
        {s.steps.station.done && <p style={{ margin: 0 }}>{s.steps.station.agents} paired, {s.steps.station.online} online. <Link to="/station">Station Computer</Link></p>}
        <StationPair />
      </Step>
      <Step n={6} title="QRZ, Club Log, HamQTH and World Radio League" done={s.steps.qrz.done && s.steps.clublog.done && s.steps.hamqth.done && s.steps.wrl.done} optional open={false}>
        <SettingsForm settings={list} keys={['QRZ_USERNAME', 'QRZ_PASSWORD', 'CLUBLOG_TOKEN', 'HAMQTH_API_KEY', 'HAMQTH_USERNAME', 'HAMQTH_PASSWORD', 'WRL_API_KEY']} onSaved={reload} />
        <p style={{ margin: 0 }}>QRZ Logbook keys, one per station profile, are on <Link to="/settings">Settings</Link>.</p>
      </Step>
    </div>
  );
}
