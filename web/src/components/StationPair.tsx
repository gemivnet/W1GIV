// Pairing a station computer: a one-time code, and how to install the station app (Windows or Linux) for this
// server's version. Used on the Station Computer page and in the setup steps.
import { useState } from 'react';
import { stationApi, installerUrl, isRelease, releaseUrl, DOCS_URL, REPO_URL } from '../api/setup';
import { useLoad } from '../api';

export function StationPair() {
  const v = useLoad(() => stationApi.agents(), []);
  const [code, setCode] = useState<{ code: string; expiresAt: string } | null>(null);
  const [err, setErr] = useState('');
  const version = v.data?.server.version ?? '';
  const site = location.origin;
  const released = isRelease(version);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      <ol style={{ margin: 0, paddingLeft: 20, display: 'flex', flexDirection: 'column', gap: 8 }}>
        <li>
          On the computer the radio is plugged into, install the station app.
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', marginTop: 6 }}>
            {released
              ? <a className="ss-btn" href={installerUrl(version)}>Windows installer {version}</a>
              : <span className="ss-muted">This server is a development build: get the station app from the latest release.</span>}
            {released && <a className="ss-btn" href={releaseUrl(version)} target="_blank" rel="noreferrer">Release page (Linux, checksums)</a>}
            <a className="ss-btn" href={`${DOCS_URL}/station/windows/`} target="_blank" rel="noreferrer">Station setup guide</a>
          </div>
        </li>
        <li>Make a pairing code here and type it into the station app with this site's address, <span className="m">{site}</span>. The code works once, for 30 minutes.</li>
      </ol>
      <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-primary" onClick={() => { setErr(''); stationApi.pairCode().then(setCode, (e: Error) => setErr(e.message)); }}>{code ? 'Make another code' : 'Make a pairing code'}</button>
        {code && <span style={{ fontSize: 24, fontWeight: 700, letterSpacing: '0.08em' }} className="m" aria-label={`Pairing code ${code.code.split('').join(' ')}`}>{code.code}</span>}
        {code && <span className="ss-muted">until {new Date(code.expiresAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</span>}
      </div>
      {code && released && (
        <details>
          <summary style={{ cursor: 'pointer' }}>Linux station (headless): the command</summary>
          <pre className="m" style={{ whiteSpace: 'pre-wrap', fontSize: 12, background: 'var(--sunken)', padding: 10, borderRadius: 'var(--radius-md)', margin: '8px 0 0' }}>{`curl -fsSLO ${REPO_URL}/releases/download/v${version}/install-station.sh
less install-station.sh   # read it first
sudo sh install-station.sh --server ${site} --code ${code.code} --version ${version}`}</pre>
        </details>
      )}
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
    </div>
  );
}
