// QSOs WSJT-X logged that the server kept back, and what to show before WSJT-X is linked.
import { useEffect, useState } from 'react';
import { CallLink } from '../CallLink';
import { wsjtxApi, type WPending } from '../../api/wsjtx';

/**
 * Ones no live station profile took (retried after a profile is fixed), and ones the server never heard the station
 * call for (Log anyway or Discard, one at a time).
 */
export function Held({ list, reload, setNote }: { list: WPending[]; reload: () => void; setNote: (s: string) => void }) {
  const profile = list.filter((p) => p.kind === 'profile'), unheard = list.filter((p) => p.kind === 'unheard'), waiting = list.filter((p) => p.kind === 'await73');
  const retry = (id?: number) => wsjtxApi.retry(id).then((r) => { setNote(r.logged ? `${r.logged} held QSO${r.logged === 1 ? '' : 's'} logged.` : 'Still no station profile takes them.'); reload(); }, (e: Error) => setNote(e.message));
  const logAnyway = (p: WPending) => wsjtxApi.logAnyway(p.id).then(() => { setNote(`${p.call} logged.`); reload(); }, (e: Error) => setNote(e.message));
  const discard = (p: WPending) => { if (confirm(`Discard the QSO with ${p.call}? It will not be logged.`)) void wsjtxApi.dropPending(p.id).then(() => { setNote(`${p.call} discarded.`); reload(); }, (e: Error) => setNote(e.message)); };
  const when = (p: WPending) => `${p.date.replace(/^(\d{4})(\d{2})(\d{2})$/, '$1-$2-$3')} ${p.time.replace(/^(\d{2})(\d{2}).*/, '$1:$2')} UTC · ${p.band.toLowerCase()} ${p.mode}${p.myGrid ? ` · from ${p.myGrid}` : ''}${p.stationCall ? ` as ${p.stationCall}` : ''}`;
  const small: React.CSSProperties = { height: 24, fontSize: 12, padding: '0 8px' };
  return (
    <section className="ss-panel" role="alert" aria-label="Held QSOs" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10, boxShadow: 'inset 0 0 0 1.5px var(--warn-ink)' }}>
      <h2>{list.length} QSO{list.length === 1 ? '' : 's'} from WSJT-X not logged</h2>
      {waiting.length > 0 && <>
        <div style={{ fontSize: 12, color: 'var(--ink-2)' }}>You sent RR73 and have not heard their 73. It logs by itself if their 73 comes within 10 minutes.</div>
        {waiting.slice(0, 10).map((p) => (
          <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
            <CallLink call={p.call} />
            <span className="m" style={{ color: 'var(--muted)', flex: 1, minWidth: 150 }}>{when(p)}</span>
            <button className="ss-btn" style={small} onClick={() => void logAnyway(p)}>Log anyway</button>
            <button className="ss-btn" style={small} onClick={() => discard(p)}>Discard</button>
          </div>
        ))}
        {waiting.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {waiting.length - 10} more</div>}
      </>}
      {unheard.length > 0 && <>
        <div style={{ fontSize: 12, color: 'var(--ink-2)' }}>The server never decoded these stations calling you, or was not receiving WSJT-X at the time. WSJT-X may have logged a leftover DX call. Log the real ones and discard the rest.</div>
        {unheard.slice(0, 10).map((p) => (
          <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
            <CallLink call={p.call} />
            <span className="m" style={{ color: 'var(--muted)' }}>{when(p)}</span>
            <span style={{ color: 'var(--warn-ink)', flex: 1, minWidth: 200 }}>{p.reason}</span>
            <button className="ss-btn" style={small} onClick={() => void logAnyway(p)}>Log anyway</button>
            <button className="ss-btn" style={small} onClick={() => discard(p)}>Discard</button>
          </div>
        ))}
        {unheard.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {unheard.length - 10} more</div>}
      </>}
      {profile.length > 0 && <>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <div style={{ fontSize: 12, color: 'var(--ink-2)', flex: 1 }}>No live station profile matched these, so they are not in the log yet. Fix the profile (or the grid and call in WSJT-X), then try again.</div>
          <button className="ss-btn" onClick={() => void retry()}>Try again</button>
        </div>
        {profile.slice(0, 10).map((p) => (
          <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
            <CallLink call={p.call} />
            <span className="m" style={{ color: 'var(--muted)' }}>{when(p)}</span>
            <span style={{ color: 'var(--warn-ink)', flex: 1, minWidth: 200 }}>{p.reason}</span>
            <button className="ss-btn" style={small} onClick={() => void retry(p.id)}>Retry</button>
            <button className="ss-btn" style={small} onClick={() => discard(p)}>Remove</button>
          </div>
        ))}
        {profile.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {profile.length - 10} more</div>}
      </>}
    </section>
  );
}

/**
 * Start WSJT-X through the station app, for when it quit or runs without sending (POST /api/wsjtx/start). The app
 * starts it; a hung one is halted, closed and the radio unkeyed first. Starting WSJT-X transmits nothing.
 */
export function StartWsjtx({ compact = false }: { compact?: boolean }) {
  const [asked, setAsked] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());
  const [err, setErr] = useState('');
  useEffect(() => { if (!asked) return; const t = setInterval(() => setNow(Date.now()), 1000); return () => clearInterval(t); }, [asked]);
  const waited = asked ? Math.round((now - asked) / 1000) : 0;
  const busy = !!asked && waited < 45;
  const start = () => { setErr(''); wsjtxApi.start().then(() => { setAsked(Date.now()); setNow(Date.now()); }, (e: Error) => setErr(e.message)); };
  const line = err || (asked ? (busy ? `Starting WSJT-X on the station computer: ${waited} s, it usually sends within 30.` : 'Still not heard from WSJT-X. The Station Computer page shows what the station app says.') : '');
  return (
    <div style={{ display: 'flex', gap: '6px 12px', alignItems: 'center', flexWrap: 'wrap' }}>
      <button type="button" className="ss-btn" onClick={start} disabled={busy}>{busy ? 'Starting…' : 'Start WSJT-X'}</button>
      {(line || !compact) && <span style={{ fontSize: 12, color: err ? 'var(--bad-ink)' : 'var(--muted)', flex: '1 1 240px' }}>{line || 'The station app starts it; one that runs without sending is closed first. Nothing transmits.'}</span>}
    </div>
  );
}

export function Setup({ port, error, host, lastHeard, helper = false }: { port: number; error: string | null; host: string | null; lastHeard: string | null; helper?: boolean }) {
  if (!error && lastHeard) {
    const today = lastHeard.slice(0, 10) === new Date().toISOString().slice(0, 10);
    return (
      <section className="ss-panel" aria-label="WSJT-X not sending" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 8, maxWidth: 720 }}>
        <h2>WSJT-X is not sending right now</h2>
        <div style={{ fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.6 }}>
          Last heard {today ? '' : `${lastHeard.slice(0, 10)} `}{lastHeard.slice(11, 16)} UTC. {helper ? 'Start it here, or on the computer next to the radio' : 'Start WSJT-X on the computer next to the radio'}; it links again by itself (UDP Server {host ?? "this server's address"}, port {port}).
        </div>
        {helper && <StartWsjtx />}
      </section>
    );
  }
  return (
    <section className="ss-panel" aria-label="Link WSJT-X" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 720 }}>
      <h2>Link WSJT-X</h2>
      {error ? <div style={{ fontSize: 13, color: 'var(--warn-ink)' }}>The server could not listen for WSJT-X on UDP port {port}: {error}</div> : (
        <>
          <div style={{ fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.6 }}>
            Nothing has been heard from WSJT-X yet. In WSJT-X (or JTDX) on the computer next to the radio, open File, Settings, Reporting, and set:
          </div>
          <div className="m" style={{ background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: '10px 12px', fontSize: 13, lineHeight: 1.8 }}>
            <div>UDP Server: {host ?? "this server's address on the home network"}</div>
            <div>UDP Server port number: {port}</div>
            <div>Accept UDP requests: on</div>
          </div>
          <div style={{ fontSize: 12, color: 'var(--muted)' }}>Decodes show here within one period. Logging a QSO in WSJT-X puts it in the logbook, and clicking a CQ here answers it.</div>
        </>
      )}
    </section>
  );
}
