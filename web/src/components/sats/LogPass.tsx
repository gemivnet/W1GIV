// "Log this pass": a satellite contact with what LoTW needs to match it (PROP_MODE SAT, the satellite's name, the
// uplink and downlink bands) filled in from the pass.
import { useState, type FormEvent } from 'react';
import { api } from '../../api';
import { liveStation, useApp } from '../../app';
import { band as bandName } from '../../format';
import type { SatInfo } from '../../api/sats';
import { say } from '../ui';
import { passRecord } from './passRecord';

export function LogPass({ sats, start }: { sats: SatInfo[]; start?: SatInfo }) {
  const { stations } = useApp();
  const live = liveStation(stations);
  // Follows the pass on screen until something is typed: the form must not change satellite when the pass ends
  const [held, setNorad] = useState<number>();
  const si = sats.find((s) => s.norad === (held ?? start?.norad)) ?? sats[0];
  const norad = si?.norad ?? 0;
  const [call, setCall] = useState('');
  const [grid, setGrid] = useState('');
  const [time, setTime] = useState('');
  const [mode, setMode] = useState('');
  const [sent, setSent] = useState('59');
  const [rcvd, setRcvd] = useState('59');
  const [busy, setBusy] = useState(false);
  const modes = si?.kind === 'FM' ? ['FM'] : ['SSB', 'CW'];
  const md = modes.includes(mode) ? mode : modes[0]!;
  async function save(e: FormEvent) {
    e.preventDefault();
    if (!si || !live || busy) return;
    const r = passRecord({ sat: si, call, grid, mode: md, time, sent, rcvd, now: new Date() });
    if ('error' in r) { say(r.error, { tone: 'warn' }); return; }
    setBusy(true);
    try {
      const done = await api.logQso({ ...r.rec, STATION_CALLSIGN: live.callsign, MY_GRIDSQUARE: live.here?.grid ?? live.grid });
      say(done.added ? `Logged ${r.rec.CALL} on ${r.rec.SAT_NAME}.` : `${r.rec.CALL} at this time was already in the log.`, { tone: done.added ? 'ok' : 'warn' });
      if (done.added) { setCall(''); setGrid(''); setTime(''); }
    } catch (x) { say(`Not logged: ${(x as Error).message}`, { tone: 'bad' }); } finally { setBusy(false); }
  }
  const f = (label: string, input: React.ReactNode) => <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}><span className="ss-label">{label}</span>{input}</label>;
  return (
    <form className="ss-panel" aria-label="Log this pass" onSubmit={save} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <h2>Log a satellite contact</h2>
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(min(110px,100%),1fr))', gap: 10 }}>
        {f('Satellite', <select className="ss-input" value={norad} onChange={(e) => setNorad(Number(e.target.value))}>{sats.map((s) => <option key={s.norad} value={s.norad}>{s.sat}</option>)}</select>)}
        {f('Call', <input className="ss-input m" value={call} autoComplete="off" spellCheck={false} onChange={(e) => { setCall(e.target.value.toUpperCase().replace(/\s/g, '')); setNorad(norad); }} required />)}
        {f('Their grid', <input className="ss-input m" value={grid} maxLength={8} autoComplete="off" onChange={(e) => setGrid(e.target.value.toUpperCase().trim())} placeholder="DM79" />)}
        {f('Mode', <select className="ss-input" value={md} onChange={(e) => setMode(e.target.value)}>{modes.map((m) => <option key={m}>{m}</option>)}</select>)}
        {f('Sent', <input className="ss-input m" value={sent} onChange={(e) => setSent(e.target.value)} />)}
        {f('Rcvd', <input className="ss-input m" value={rcvd} onChange={(e) => setRcvd(e.target.value)} />)}
        {f('Time (UTC)', <input className="ss-input m" value={time} inputMode="numeric" onChange={(e) => setTime(e.target.value)} placeholder="Now" />)}
      </div>
      <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-primary" type="submit" disabled={busy || !live}>Log it</button>
        <span style={{ fontSize: 12, color: 'var(--muted)', flex: '1 1 220px' }}>{!live ? 'No live station to log from.' : si ? (() => { const r = passRecord({ sat: si, call: 'N0CALL', grid: '', mode: md, time: '', sent: '', rcvd: '', now: new Date() }); return 'error' in r ? r.error : `Logged as a satellite contact on ${r.rec.SAT_NAME}: up on ${bandName(r.rec.BAND!)}, down on ${bandName(r.rec.BAND_RX ?? r.rec.BAND!)}, so LoTW can match it.`; })() : ''}</span>
      </div>
    </form>
  );
}
