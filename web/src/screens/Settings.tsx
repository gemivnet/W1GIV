// Settings: what the setup wizard set, to change later (/api/settings), the QRZ Logbook key of each profile, this
// server's version with its release notes and source, and a restart when a setting needs one.
import { useState } from 'react';
import { setupApi, DOCS_URL, REPO_URL, releaseUrl, isRelease, type Setting } from '../api/setup';
import { useLoad } from '../api';
import { useApp } from '../app';
import { Failed, Loading, PageHeader, useConfirm, useNotes } from '../components/ui';
import { SettingsForm } from '../components/SettingsForm';
import { Link } from '../router';

const GROUPS: { title: string; sub: string; keys: string[] }[] = [
  { title: 'Control operator', sub: 'You are responsible for every transmission. The class lets the site keep WSJT-X inside your privileges.', keys: ['W1GIV_LICENSE_CLASS'] },
  { title: 'Logbook of The World', sub: 'Download of every QSO and QSL, and the key that signs uploads.', keys: ['LOTW_USERNAME', 'LOTW_PASSWORD', 'TQSL_KEY_PASSWORD', 'P12_PASSWORD'] },
  { title: 'QRZ', sub: 'Callsign lookups through QRZ XML. Logbook keys are per station profile, below.', keys: ['QRZ_USERNAME', 'QRZ_PASSWORD'] },
  { title: 'Club Log', sub: 'Every QSO goes to the Club Log log of its callsign.', keys: ['CLUBLOG_TOKEN'] },
  { title: 'HamQTH', sub: 'Every QSO goes to the HamQTH log of its callsign, with the nightly sync. An API key, or your callsign and password. HamQTH emails you when more than 200 QSOs go at once. The matches shown are data provided by HamQTH.com.', keys: ['HAMQTH_API_KEY', 'HAMQTH_USERNAME', 'HAMQTH_PASSWORD'] },
  { title: 'World Radio League', sub: 'Each station profile gets a logbook of its own on World Radio League, named after it; its QSOs go there with the nightly sync. A free account is enough. It confirms contacts on its own site; its API does not say which, so they do not show here.', keys: ['WRL_API_KEY'] },
  { title: 'Server', sub: 'Time, the nightly sync, who may reach the site and the WSJT-X link.', keys: ['TZ', 'SYNC_AT', 'W1GIV_HOSTS', 'W1GIV_WSJTX_ALLOW', 'W1GIV_WSJTX_ADVERTISE', 'KUMA_PUSH_URL'] },
  { title: 'Feeds', sub: 'Spots and sheets the site reads.', keys: ['W1GIV_DXCLUSTER', 'W1GIV_RBN', 'W1GIV_POTA', 'W1GIV_NET_DIRECTORY_CSV', 'W1GIV_HAMFEST_CSV'] },
];

function QrzBooks({ settings, onSaved }: { settings: Setting[]; onSaved: (s: Setting[]) => void }) {
  const { stations } = useApp();
  const say = useNotes();
  const state = useLoad(() => setupApi.state(), []);
  const [keys, setKeys] = useState<Record<string, string>>({});
  const [err, setErr] = useState('');
  const env = settings.find((s) => s.key === 'QRZ_LOGBOOKS')?.source === 'environment';
  const linked = new Set(state.data?.steps.qrz.books ?? []);
  async function save(id: string, value: string | null) {
    setErr('');
    try { const r = await setupApi.save({ [`QRZ_LOGBOOK:${id}`]: value }); say(value ? 'QRZ Logbook key saved.' : 'QRZ Logbook unlinked.', { tone: 'ok' }); setKeys({ ...keys, [id]: '' }); state.reload(); onSaved(r.settings); } catch (x) { setErr((x as Error).message); }
  }
  if (env) return <p className="ss-muted" style={{ margin: 0 }}>Set by the server's environment (QRZ_LOGBOOKS).</p>;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      {stations.map((s) => (
        <form key={s.id} onSubmit={(e) => { e.preventDefault(); void save(s.id, keys[s.id] ?? ''); }} style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
          <span style={{ flex: '0 0 180px', fontWeight: 500 }}>{s.name} <span className="ss-muted">{s.callsign}</span></span>
          <span className={linked.has(s.id) ? 'ss-tag ss-good' : 'ss-tag'}>{linked.has(s.id) ? 'Linked' : 'Not linked'}</span>
          <input className="ss-input m" type="password" autoComplete="new-password" aria-label={`QRZ Logbook API key for ${s.name}`} placeholder={linked.has(s.id) ? 'New key' : 'API key from QRZ'} value={keys[s.id] ?? ''} onChange={(e) => setKeys({ ...keys, [s.id]: e.target.value })} style={{ flex: '1 1 200px' }} />
          <button className="ss-btn" type="submit" disabled={!(keys[s.id] ?? '').trim()}>Save</button>
          {linked.has(s.id) && <button className="ss-btn" type="button" onClick={() => void save(s.id, null)}>Unlink</button>}
        </form>
      ))}
      {!stations.length && <p className="ss-muted" style={{ margin: 0 }}>Make a station profile first.</p>}
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
    </div>
  );
}

export default function Settings() {
  const load = useLoad(() => setupApi.settings(), []);
  const version = useLoad(() => setupApi.version(), []);
  const [settings, setSettings] = useState<Setting[] | null>(null);
  const [restart, setRestart] = useState<Set<string>>(new Set());
  const confirm = useConfirm();
  const say = useNotes();
  const list = settings ?? load.data?.settings;
  async function doRestart() {
    if (!await confirm({ title: 'Restart the server now?', body: 'The site is gone for about half a minute. It is refused while the station is transmitting or has in the last 30 minutes.', action: 'Restart' })) return;
    try { await setupApi.restart(); say('Restarting. The page comes back by itself.', { tone: 'info' }); setRestart(new Set()); setTimeout(() => location.reload(), 15_000); } catch (x) { say((x as Error).message, { tone: 'bad' }); }
  }
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 18, maxWidth: 820 }}>
      <PageHeader title="Settings" sub={<>Logins, keys and server options. Values set in the server's environment win and are shown locked. <Link to="/setup">Open the setup steps</Link></>} />
      {restart.size > 0 && (
        <div className="ss-panel" role="status" style={{ padding: '12px 16px', display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', boxShadow: 'inset 0 0 0 1.5px var(--warn-ink)' }}>
          <span style={{ flex: 1 }}>A restart applies: {[...restart].map((k) => list?.find((s) => s.key === k)?.label ?? k).join(', ')}.</span>
          {load.data?.supervised ? <button className="ss-btn ss-btn-primary" onClick={() => void doRestart()}>Restart now</button> : <span className="ss-muted">Restart the server to apply.</span>}
        </div>
      )}
      {load.error && <Failed error={load.error} retry={load.reload} />}
      {!list && !load.error && <Loading />}
      {list && GROUPS.map((g) => (
        <section key={g.title} className="ss-panel" aria-label={g.title} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
          <div><h2 style={{ margin: 0, fontSize: 15 }}>{g.title}</h2><div className="ss-muted" style={{ fontSize: 13 }}>{g.sub}</div></div>
          <SettingsForm settings={list} keys={g.keys} onSaved={(s, r) => { setSettings(s); if (r.length) setRestart(new Set([...restart, ...r])); }} />
        </section>
      ))}
      {list && (
        <section className="ss-panel" aria-label="QRZ Logbook keys" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
          <div><h2 style={{ margin: 0, fontSize: 15 }}>QRZ Logbook keys</h2><div className="ss-muted" style={{ fontSize: 13 }}>One QRZ logbook per station profile. The key is on QRZ.com, Logbook, Settings.</div></div>
          <QrzBooks settings={list} onSaved={setSettings} />
        </section>
      )}
      <section className="ss-panel" aria-label="About this server" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 15 }}>About</h2>
        {version.data ? (
          <div>W1GIV {version.data.version}{version.data.commit ? ` (${version.data.commit.slice(0, 7)})` : ''} · database schema {version.data.schema}</div>
        ) : <div className="ss-muted">Checking the version…</div>}
        <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', fontSize: 13 }}>
          {version.data && isRelease(version.data.version) && <a href={releaseUrl(version.data.version)} target="_blank" rel="noreferrer">Release notes</a>}
          <a href={DOCS_URL} target="_blank" rel="noreferrer">Documentation</a>
          <a href={version.data?.source ?? REPO_URL} target="_blank" rel="noreferrer">Source code of this version (AGPL-3.0)</a>
          <a href="/licenses" target="_blank" rel="noreferrer">Third-party licenses</a>
        </div>
        <div className="ss-muted" style={{ fontSize: 12 }}>W1GIV is an independent project. It is not affiliated with or endorsed by ARRL, QRZ.com, Club Log, HamQTH, World Radio League, the WSJT-X developers, Icom or any other organization named here. Logbook of The World, LoTW and ARRL are marks of the American Radio Relay League. WSJT-X is free software by Joe Taylor, K1JT, and contributors, under the GNU GPL v3.</div>
      </section>
    </div>
  );
}
