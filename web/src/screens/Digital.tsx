// Digital: weak-signal and keyboard modes. mock data until a WSJT-X / JS8Call / fldigi link exists; the
// "Recent FT8" card is real, from the log.
import { useState, type MouseEvent } from 'react';
import { api, useLoad } from '../api';
import { liveStation, useApp } from '../app';
import { Link } from '../router';
import { Seg, Mock } from '../components/ui';
import { rst } from '../format';
import { ENGINES, MODES, SIGNALS, decodes, exchange, txMessages, type Decode, type DigiMode } from '../mock/digital';

const DEFAULT_DX = { call: 'CT1EHX', grid: 'IM58', tag: 'New DXCC' };

/** "CQ CT1EHX IM58", "CQ DX EA7HG IM76", "CQ POTA KI5ZZQ EM10" to call and grid. */
function parseCq(msg: string) {
  const w = msg.split(' ');
  if (w[0] !== 'CQ') return undefined;
  const rest = w.length > 3 ? w.slice(2) : w.slice(1);
  return rest[0] ? { call: rest[0], grid: rest[1] ?? '' } : undefined;
}

export default function Digital() {
  const { stations } = useApp();
  const live = liveStation(stations);
  const me = live?.callsign ?? 'W1GIV';
  const grid4 = (live?.here?.grid ?? live?.grid)?.slice(0, 4) ?? 'EN52';

  const [md, setMd] = useState<DigiMode>('FT8');
  const [txOn, setTxOn] = useState(false);
  const [autoSeq, setAutoSeq] = useState(true);
  const [holdHz, setHoldHz] = useState(false);
  const [rxHz, setRxHz] = useState(1412);
  const [txHz, setTxHz] = useState(1690);
  const [highlight, setHighlight] = useState(true);
  const [cqOnly, setCqOnly] = useState(false);
  const [dx, setDx] = useState(DEFAULT_DX);
  const [txSel, setTxSel] = useState(2);

  const ft8 = useLoad(() => api.qsos({ mode: 'FT8', limit: 4 }));

  const rows = decodes(me).filter((d) => !cqOnly || d.msg.startsWith('CQ '));
  const isDefault = dx.call === DEFAULT_DX.call;
  const lines = isDefault ? exchange(me, grid4, dx.call, dx.grid) : [{ t: '', msg: `CQ ${dx.call} ${dx.grid}`.trim(), mine: false }];
  const tx = txMessages(me, grid4, dx.call);
  const eng = ENGINES[md];

  function pickDecode(d: Decode) {
    const cq = parseCq(d.msg);
    if (!cq || cq.call === me) return;
    setDx({ call: cq.call, grid: cq.grid, tag: d.cls === 'chip info' ? d.tag : '' });
    setRxHz(d.hz);
    if (!holdHz) setTxHz(d.hz);
    setTxSel(0);
  }
  function clickWaterfall(e: MouseEvent<HTMLDivElement>) {
    const r = e.currentTarget.getBoundingClientRect();
    const hz = Math.max(0, Math.min(3000, Math.round(((e.clientX - r.left) / r.width) * 3000)));
    if (e.shiftKey) setTxHz(hz); else setRxHz(hz);
  }

  const status = txOn ? (autoSeq ? `transmitting TX${txSel + 1}, auto-seq on` : `transmitting TX${txSel + 1}`) : isDefault ? 'waiting for RR73…' : 'TX off, enable TX to call';
  const pressed = (on: boolean) => (on ? { background: '#E8F1FC', borderColor: '#B8D4F5', color: '#0058B0' } : undefined);

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Digital</h1>
        <Seg label="Mode" value={md} options={MODES} onChange={setMd} />
        <Mock what="WSJT-X link" />
        <div style={{ flex: 1 }} />
        <span className="chip ok"><span style={{ width: 6, height: 6, borderRadius: '50%', background: 'var(--green)' }} />{eng.engine}</span>
        <span className="chip m">{live?.rig ?? 'IC-7100'} · {eng.dial} · {md === 'CW' ? 'CW' : 'USB-D'}</span>
        <button className="btn br" onClick={() => setTxOn(false)}>Halt TX</button>
      </header>

      <section className="card" aria-label="Waterfall" style={{ padding: '12px 14px 10px', display: 'flex', flexDirection: 'column', gap: 6 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
          <span className="lbl">WATERFALL · 15 S PERIODS</span><div style={{ flex: 1 }} />
          <span style={{ fontSize: 12, color: 'var(--muted)' }}>
            RX <span className="m" style={{ color: '#1E6B34', fontWeight: 600 }}>{rxHz.toLocaleString('en-US')} Hz</span> · TX <span className="m" style={{ color: '#B0001A', fontWeight: 600 }}>{txHz.toLocaleString('en-US')} Hz</span>
          </span>
        </div>
        <div onClick={clickWaterfall} title="Click to set RX, shift-click to set TX"
          style={{ position: 'relative', height: 150, borderRadius: 8, overflow: 'hidden', background: '#F4F7FB', border: '1px solid #E5EAF2', cursor: 'crosshair' }}>
          {[30, 60, 90, 120].map((y) => <div key={y} style={{ position: 'absolute', left: 0, right: 0, top: y, height: 1, background: '#E5EAF2' }} />)}
          {SIGNALS.map((s, i) => <div key={i} style={{ position: 'absolute', left: `${s.x}%`, top: s.y, width: 9, height: 26, borderRadius: 2, background: s.c }} />)}
          <div style={{ position: 'absolute', top: 0, bottom: 0, left: `${(rxHz / 3000) * 100}%`, width: 2, background: 'var(--green)' }} />
          <div style={{ position: 'absolute', top: 0, bottom: 0, left: `${(txHz / 3000) * 100}%`, width: 2, background: '#D70015' }} />
        </div>
        <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}>
          <span>0</span><span>500</span><span>1000</span><span>1500</span><span>2000</span><span>2500</span><span>3000 Hz</span>
        </div>
      </section>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section className="card" aria-label="Band activity" style={{ flex: '1 1 560px', minWidth: 0, overflow: 'hidden' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
            <h2>Band activity</h2><span className="chip">20 m</span><div style={{ flex: 1 }} />
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={highlight} onChange={(e) => setHighlight(e.target.checked)} />Highlight needed</label>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={cqOnly} onChange={(e) => setCqOnly(e.target.checked)} />CQ only</label>
          </div>
          <div style={{ overflowX: 'auto' }}>
            <table>
              <thead><tr><th>UTC</th><th>dB</th><th>DT</th><th>Hz</th><th style={{ width: '100%' }}>Message</th><th /></tr></thead>
              <tbody>
                {rows.map((d, i) => {
                  const hi = d.you || (highlight && d.needed);
                  const cq = parseCq(d.msg);
                  return (
                    <tr key={i} className={cq ? 'click' : undefined} title={cq ? `Call ${cq.call}` : undefined} onClick={() => pickDecode(d)}
                      style={{ background: d.you ? '#FFF6EC' : highlight && d.needed ? '#F3F8FE' : undefined }}>
                      <td className="m" style={{ color: 'var(--muted)' }}>{d.t}</td>
                      <td className="m">{d.db}</td>
                      <td className="m" style={{ color: 'var(--muted)' }}>{d.dt}</td>
                      <td className="m">{d.hz}</td>
                      <td className="m" style={{ fontWeight: hi ? 600 : 400 }}>{d.msg}</td>
                      <td>{d.tag && <span className={d.cls}>{d.tag}</span>}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>

        <div style={{ flex: '0 1 380px', minWidth: 300, display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="card" aria-label="Current QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
              <h2>In QSO</h2><span className="m" style={{ fontSize: 15, fontWeight: 600, color: '#0058B0' }}>{dx.call}</span><div style={{ flex: 1 }} />
              {dx.tag && <span className="chip info">{dx.tag} · {md}</span>}
            </div>
            <div className="m" style={{ background: 'var(--soft)', borderRadius: 10, padding: '10px 12px', fontSize: 12, lineHeight: 1.7, color: 'var(--ink2)' }}>
              {lines.map((l, i) => <div key={i} style={{ color: l.mine ? '#B0001A' : undefined, whiteSpace: 'pre' }}>{l.t ? `${l.t}  ` : ''}{l.msg}</div>)}
              <div style={{ color: 'var(--muted)' }}>{status}</div>
            </div>
            <div role="radiogroup" aria-label="Next transmission" style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              {tx.map((msg, i) => (
                <label key={i} style={{ display: 'flex', alignItems: 'center', gap: 8, height: 28, padding: '0 8px', borderRadius: 7, background: i === txSel ? '#E8F1FC' : 'transparent', fontSize: 12, cursor: 'pointer' }}>
                  <input type="radio" name="dg-tx" checked={i === txSel} onChange={() => setTxSel(i)} />
                  <span className="lbl" style={{ width: 26 }}>TX{i + 1}</span><span className="m" style={{ fontSize: 12 }}>{msg}</span>
                </label>
              ))}
            </div>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              <button className={txOn ? 'btn br' : 'btn bp'} style={{ flex: 1, justifyContent: 'center' }} aria-pressed={txOn} onClick={() => setTxOn(!txOn)}>{txOn ? 'Disable TX' : 'Enable TX'}</button>
              <button className="btn" aria-pressed={autoSeq} style={pressed(autoSeq)} onClick={() => setAutoSeq(!autoSeq)}>{autoSeq ? 'Auto-seq on' : 'Auto-seq off'}</button>
              <button className="btn" aria-pressed={holdHz} style={pressed(holdHz)} onClick={() => setHoldHz(!holdHz)}>Hold TX Hz</button>
            </div>
          </section>

          <section className="card" aria-label="Recent FT8" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div style={{ display: 'flex', alignItems: 'center' }}><h2>Recent FT8 in the log</h2><div style={{ flex: 1 }} /><span className="m" style={{ fontSize: 13, color: 'var(--muted)' }}>{ft8.data ? ft8.data.total.toLocaleString('en-US') : ''}</span></div>
            {ft8.error ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Could not load: {ft8.error}</div>
              : !ft8.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Loading…</div>
              : ft8.data.rows.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>No FT8 contacts in the log yet.</div>
              : ft8.data.rows.map((q) => {
                const parts = [rst(q), q.fields.TX_PWR ? `${Math.round(Number(q.fields.TX_PWR))} W` : '', q.fields.MY_ANTENNA ?? ''].filter(Boolean);
                return (
                  <Link key={q.id} to={`/qso/${q.id}`} style={{ fontSize: 13, display: 'flex', justifyContent: 'space-between', gap: 10, textDecoration: 'none', color: 'var(--ink)' }}>
                    <span className="m" style={{ fontWeight: 600 }}>{q.call}</span>
                    <span style={{ color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{parts.length ? parts.join(' · ') : q.time.slice(0, 10)}</span>
                  </Link>
                );
              })}
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>From the W1GIV logbook. Once WSJT-X is linked, QSOs will log here with rig, antenna and power from the session.</div>
          </section>
        </div>
      </div>
    </>
  );
}
