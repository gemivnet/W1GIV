// Everything WSJT-X tells us and everything its UDP link lets us change, for the Digital page: the full status,
// submode / period / tolerance / fast mode / Rx offset, setting up a QSO with any call, standard free-text messages,
// band activity upkeep, configuration and location, and a short description of the mode.
import { useState } from 'react';
import { MODE_INFO } from '../api/modeinfo';
import { dial, SPECIAL_OP, SUBMODES, TOLERANCES, TR_PERIODS, wsjtxApi, type WInstance } from '../api/wsjtx';

type Act = (p: Promise<unknown>, ok: string | (() => string)) => Promise<void>;
/** What really happens to a free text: WSJT-X sends it only while Enable Tx is on, which no message from here can change. */
export const freeTextSaid = (text: string, txOn: boolean) => (txOn ? `"${text}" goes out from the next period.` : `"${text}" is set in WSJT-X, but Enable Tx is off there, so it will not go out until you turn that on.`);
const row: React.CSSProperties = { display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' };
const lbl: React.CSSProperties = { width: 78, flex: '0 0 auto' };

/** The standard free-text messages (13 characters at most), sent from the next period. */
export const QUICK_TEXTS = ['TNX 73 GL', 'TU 73 GL', 'TNX QSO 73', '73 GL OM', 'PSE AGN', 'QRZ?', 'QRS', 'NO QSO'];

export function WsjtxStatus({ inst }: { inst: WInstance }) {
  const st = inst.status;
  if (!st) return null;
  // Clock check: if this computer's clock drifts, every decode's DT shifts the same way. FT8 copes with about ±1 s.
  const last = inst.decodes.at(-1)?.utc;
  const dts = inst.decodes.filter((d) => d.utc === last && d.mode !== 'WSPR').map((d) => d.dt).sort((a, b) => a - b);
  const dt = dts.length >= 3 ? dts[dts.length >> 1]! : null;
  const kv: [string, string][] = [
    ['Clock (DT)', dt === null ? 'not enough decodes' : `${dt >= 0 ? '+' : ''}${dt.toFixed(1)} s median, ${Math.abs(dt) < 0.5 ? 'good' : Math.abs(dt) < 1 ? 'drifting, check the clock' : 'off: sync the clock'}`],
    ['Dial', `${dial(st.dialHz)} MHz`],
    ['Mode', `${st.mode}${st.subMode ? ` ${st.subMode}` : ''}${st.txMode && st.txMode !== st.mode ? ` · TX ${st.txMode}` : ''}`],
    ['T/R period', st.trPeriod ? `${st.trPeriod} s` : 'mode default'],
    ['Fast mode', st.fastMode ? 'on' : 'off'],
    ['Tolerance', st.freqTolerance ? `${st.freqTolerance} Hz` : 'not set'],
    ['Offsets', `RX ${st.rxDf} Hz · TX ${st.txDf} Hz`],
    ['DX', st.dxCall ? `${st.dxCall}${st.dxGrid ? ` ${st.dxGrid}` : ''}${st.report ? ` · sent ${st.report}` : ''}` : 'none'],
    ['TX', st.transmitting ? 'transmitting' : st.txEnabled ? 'enabled' : 'off'],
    [st.txEnabled || st.transmitting ? 'Next TX' : 'TX message', st.txMessage || '–'],
    ['Decoding', st.decoding ? 'yes, now' : 'between decodes'],
    ['Watchdog', st.txWatchdog ? 'stopped TX' : 'ok'],
    ['Special op', SPECIAL_OP[st.specialOp ?? 0] ?? String(st.specialOp)],
    ['Me', `${st.deCall} ${st.deGrid}`],
    ['Configuration', st.config || '–'],
    ['WSJT-X', `${inst.version || '?'} at ${inst.address}`],
  ];
  return (
    <div className="m" style={{ display: 'grid', gridTemplateColumns: 'max-content minmax(0,1fr)', columnGap: 12, rowGap: 3, fontSize: 12 }}>
      {kv.flatMap(([k, v]) => [<span key={k} style={{ color: 'var(--muted)' }}>{k}</span>, <span key={`${k}=`} style={{ overflowWrap: 'anywhere' }}>{v}</span>])}
    </div>
  );
}

export function WsjtxSettings({ inst, act }: { inst: WInstance; act: Act }) {
  const st = inst.status;
  const [rx, setRx] = useState('');
  const [dx, setDx] = useState('');
  const [dxGrid, setDxGrid] = useState('');
  const [grid, setGrid] = useState('');
  const [cfg, setCfg] = useState('');
  if (!st) return null;
  const id = inst.id, off = !inst.online, mode = st.mode;
  const conf = (c: Parameters<typeof wsjtxApi.configure>[1], ok: string) => act(wsjtxApi.configure(id, c), ok);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      {(SUBMODES[mode] || TR_PERIODS[mode]) && (
        <div style={row}>
          {SUBMODES[mode] && <><span className="ss-label" style={lbl}>Submode</span>
            <select className="ss-input" aria-label="Submode" disabled={off} value={st.subMode} onChange={(e) => void conf({ submode: e.target.value }, `${mode} submode ${e.target.value}.`)}>
              {[...new Set([st.subMode, ...SUBMODES[mode]!])].filter(Boolean).map((x) => <option key={x}>{x}</option>)}</select></>}
          {TR_PERIODS[mode] && <><span className="ss-label">Period</span>
            <select className="ss-input" aria-label="T/R period" disabled={off} value={st.trPeriod ?? ''} onChange={(e) => void conf({ trPeriod: Number(e.target.value) }, `${mode} period ${e.target.value} s.`)}>
              {!st.trPeriod && <option value="">default</option>}
              {TR_PERIODS[mode]!.map((p) => <option key={p} value={p}>{p} s</option>)}</select></>}
        </div>
      )}
      {['Q65', 'JT65', 'JT9', 'FST4'].includes(mode) && (
        <div style={row}><span className="ss-label" style={lbl}>Tolerance</span>
          <select className="ss-input" aria-label="Frequency tolerance" disabled={off} value={st.freqTolerance ?? ''} onChange={(e) => void conf({ freqTolerance: Number(e.target.value) }, `Tolerance ${e.target.value} Hz.`)}>
            {!st.freqTolerance && <option value="">not set</option>}
            {TOLERANCES.map((t) => <option key={t} value={t}>{t} Hz</option>)}</select></div>
      )}
      {['JT9', 'MSK144'].includes(mode) && (
        <label className="ss-check" style={{ ...row, fontSize: 13 }}><input type="checkbox" checked={st.fastMode} disabled={off} onChange={(e) => void conf({ fastMode: e.target.checked }, `Fast mode ${e.target.checked ? 'on' : 'off'}.`)} />Fast mode</label>
      )}
      <form style={row} onSubmit={(e) => { e.preventDefault(); void conf({ rxDf: Number(rx) }, `Rx offset ${rx} Hz.`).then(() => setRx('')); }}>
        <span className="ss-label" style={lbl}>RX offset</span>
        <input className="ss-input m" aria-label="Rx offset in Hz" inputMode="numeric" placeholder={`${st.rxDf}`} value={rx} disabled={off} onChange={(e) => setRx(e.target.value.replace(/[^0-9]/g, ''))} style={{ width: 80 }} />
        <button className="ss-btn" type="submit" disabled={off || !rx}>Set</button>
        <span style={{ fontSize: 11, color: 'var(--muted)' }}>or click the passband</span>
      </form>
      <form style={row} onSubmit={(e) => { e.preventDefault(); void conf({ dxCall: dx, dxGrid, generate: true }, `WSJT-X has its messages ready for ${dx.toUpperCase()}. ${st.txEnabled ? 'Enable Tx is on, so it calls them in the next period.' : 'Nothing is sent until you turn Enable Tx on in WSJT-X, or click one of their rows here.'}`).then(() => { setDx(''); setDxGrid(''); }); }}>
        <span className="ss-label" style={lbl}>Work a call</span>
        <input className="ss-input m" aria-label="DX call" placeholder="K1ABC" value={dx} disabled={off} onChange={(e) => setDx(e.target.value.toUpperCase())} style={{ width: 96 }} />
        <input className="ss-input m" aria-label="DX grid" placeholder="FN42" value={dxGrid} disabled={off} onChange={(e) => setDxGrid(e.target.value)} style={{ width: 70 }} />
        <button className="ss-btn" type="submit" disabled={off || dx.length < 3} title="Puts the call and grid in WSJT-X and makes its standard messages. To transmit, turn Enable Tx on in WSJT-X">Set up</button>
      </form>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <span className="ss-label">Standard messages ({st.txEnabled ? 'sent from the next period' : 'set only: Enable TX is off'})</span>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
          {QUICK_TEXTS.map((t) => <button key={t} className="ss-btn m" style={{ height: 28, fontSize: 12, padding: '0 8px' }} disabled={off} onClick={() => void act(wsjtxApi.freeText(id, t, true), () => freeTextSaid(t, st.txEnabled))}>{t}</button>)}
        </div>
      </div>
      <details>
        <summary style={{ fontSize: 13, cursor: 'pointer', color: 'var(--ink-2)' }}>Band activity, location, configuration</summary>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, paddingTop: 8 }}>
          <div style={row}>
            <button className="ss-btn" disabled={off} onClick={() => void act(wsjtxApi.replay(id), 'WSJT-X is sending its band activity again.')}>Replay decodes</button>
            <button className="ss-btn" disabled={off} onClick={() => void act(wsjtxApi.clear(id, 0), 'Band activity cleared.')}>Clear band activity</button>
            <button className="ss-btn" disabled={off} onClick={() => void act(wsjtxApi.clear(id, 2), 'Both windows cleared in WSJT-X.')}>Clear both</button>
          </div>
          <form style={row} onSubmit={(e) => { e.preventDefault(); void act(wsjtxApi.location(id, grid), `WSJT-X grid set to ${grid} for this session.`).then(() => setGrid('')); }}>
            <span className="ss-label" style={lbl}>Grid</span>
            <input className="ss-input m" aria-label="My grid for this session" placeholder={st.deGrid} value={grid} disabled={off} onChange={(e) => setGrid(e.target.value)} style={{ width: 90 }} />
            <button className="ss-btn" type="submit" disabled={off || grid.length < 4}>Set</button>
            <span style={{ fontSize: 11, color: 'var(--muted)' }}>portable: QSOs go to the profile with that grid</span>
          </form>
          <form style={row} onSubmit={(e) => { e.preventDefault(); void act(wsjtxApi.configuration(id, cfg), `Switching WSJT-X to configuration "${cfg}".`).then(() => setCfg('')); }}>
            <span className="ss-label" style={lbl}>Config</span>
            <input className="ss-input" aria-label="WSJT-X configuration name" placeholder={st.config || 'Default'} value={cfg} disabled={off} onChange={(e) => setCfg(e.target.value)} style={{ width: 140 }} />
            <button className="ss-btn" type="submit" disabled={off || !cfg.trim()}>Switch</button>
          </form>
        </div>
      </details>
    </div>
  );
}

export function ModeCard({ mode }: { mode: string }) {
  const m = MODE_INFO[mode];
  if (!m) return null;
  return (
    <section className="ss-panel" aria-label={`About ${mode}`} style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8, fontSize: 13, lineHeight: 1.45 }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 8, flexWrap: 'wrap' }}><h2>{m.name}</h2><span style={{ fontSize: 12, color: 'var(--muted)' }}>{m.year}</span></div>
      <div>{m.use}</div>
      <div style={{ color: 'var(--ink-2)' }}>{m.how}</div>
      <div className="m" style={{ display: 'grid', gridTemplateColumns: 'max-content minmax(0,1fr)', columnGap: 12, rowGap: 3, fontSize: 12 }}>
        <span style={{ color: 'var(--muted)' }}>Period</span><span>{m.period}</span>
        <span style={{ color: 'var(--muted)' }}>Width</span><span>{m.width}</span>
        <span style={{ color: 'var(--muted)' }}>Decodes to</span><span>{m.sensitivity}</span>
        <span style={{ color: 'var(--muted)' }}>Dial</span><span>{m.dials}</span>
      </div>
      <ul style={{ margin: 0, paddingLeft: 18, color: 'var(--ink-2)' }}>{m.standard.map((x) => <li key={x}>{x}</li>)}</ul>
    </section>
  );
}
