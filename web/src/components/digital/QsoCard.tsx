// "In QSO": what WSJT-X and the radio are doing in detail, with the less used controls. The short version is the strip.
import { useState } from 'react';
import { spotMe } from '../../api/psk';
import { wsjtxApi, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import { CallLink } from '../CallLink';
import { freeTextSaid, WsjtxSettings } from '../WsjtxPanel';
import type { Act } from './ActionBar';

export function QsoCard({ inst, data, advanced, act }: { inst: WInstance; data: WsjtxReply; advanced: boolean; act: Act }) {
  const raw = inst.status;
  // WSJT-X keeps the last call in its box for hours: only one on the air now, or heard lately, is a contact
  const current = !!raw && (raw.txEnabled || raw.transmitting || inst.decodes.slice(-150).some((d) => d.isNew !== false && d.call === raw.dxCall));
  const st = raw && !current ? { ...raw, dxCall: '', dxGrid: '', txMessage: '' } : raw;
  const [free, setFree] = useState('');
  const row: React.CSSProperties = { display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' };
  const note = inst.notice && Date.now() - Date.parse(inst.notice.at) < (inst.notice.level === 'bad' ? 600_000 : 120_000) ? inst.notice : null;
  return (
    <section className="ss-panel" aria-label="Current QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={row}>
        <h2>In QSO</h2>
        {st?.dxCall ? <CallLink call={st.dxCall} freq={st.dialHz ? st.dialHz / 1e6 : undefined} mode={st.mode} grid={st.dxGrid || null} style={{ fontSize: 15, color: 'var(--info-ink)' }} /> : <span style={{ fontSize: 15, fontWeight: 600, color: 'var(--muted)' }}>nobody yet</span>}
        {st?.dxGrid && <span className="ss-tag m">{st.dxGrid}</span>}<div style={{ flex: 1 }} />
        {st && <span className={st.transmitting ? 'ss-tag ss-bad' : st.txEnabled ? 'ss-tag ss-warn' : 'ss-tag'}>{st.transmitting ? 'Transmitting' : st.txEnabled ? 'TX enabled' : 'TX off'}</span>}
      </div>
      {st && (advanced || st.dxCall || st.txMessage || st.txWatchdog) && (
        <div className="m" style={{ background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: '10px 12px', fontSize: 12, lineHeight: 1.7, color: 'var(--ink-2)' }}>
          {advanced ? <div>RX {st.rxDf} Hz · TX {st.txDf} Hz{st.report ? ` · report ${st.report}` : ''}</div>  : st.report && st.dxCall ? <div>Report {st.report}</div> : null}
          {/* WSJT-X reports the message sent last until the next transmission starts: it is not the next one */}
          {st.txMessage && (st.transmitting ? <div style={{ color: 'var(--bad-ink)' }}>Now: {st.txMessage}</div> : <div style={{ color: 'var(--muted)' }}>Last sent: {st.txMessage}</div>)}
          {st.txWatchdog && <div style={{ color: 'var(--warn-ink)' }}>The TX watchdog stopped transmitting.</div>}
          {advanced && st.config && <div style={{ color: 'var(--muted)' }}>Configuration {st.config}{st.deCall ? <> · <CallLink call={st.deCall} style={{ fontWeight: 400 }} /> {st.deGrid}</> : ''}</div>}
        </div>
      )}
      {note && <div role={note.level === 'bad' ? 'alert' : 'status'} style={{ fontSize: 12, fontWeight: note.level === 'bad' ? 600 : 400, color: note.level === 'bad' ? 'var(--bad-ink)' : note.level === 'warn' ? 'var(--warn-ink)' : 'var(--ink-2)', background: note.level === 'bad' ? 'var(--bad-soft)' : note.level === 'warn' ? 'var(--warn-soft)' : 'var(--sunken)', borderRadius: 'var(--radius-md)', padding: '6px 10px' }}>{note.text}</div>}
      {inst.notices && inst.notices.length > 0 && (
        <details style={{ fontSize: 12, color: 'var(--ink-2)' }}>
          <summary style={{ cursor: 'pointer', color: 'var(--muted)' }}>What the server did ({inst.notices.length})</summary>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 3, marginTop: 6 }}>
            {inst.notices.map((n, i) => <div key={i}><span className="m" style={{ color: 'var(--muted)' }}>{n.at.slice(11, 19)}</span> <span style={{ color: n.level === 'bad' ? 'var(--bad-ink)' : n.level === 'warn' ? 'var(--warn-ink)' : undefined }}>{n.text}</span></div>)}
          </div>
        </details>
      )}
      <Meter inst={inst} data={data} />
      <div style={row}>
        <button className="ss-btn" style={{ boxShadow: 'inset 0 0 0 1px var(--line-strong)' }} onClick={() => void act(wsjtxApi.halt(inst.id, true), 'Auto TX turned off in WSJT-X. A transmission under way finishes.')} title="No more transmissions after this one">Stop auto TX</button>
        <button className="ss-btn" disabled={!inst.online || !st?.dialHz} title="Posts one spot of your signal (dial plus audio offset) to the DX cluster: at most once per band every 15 minutes"
          onClick={() => { let msg = ''; void act(spotMe(st!.dialHz + st!.txDf, st!.mode).then((r) => {
            msg = r.result === 'echo' ? `Spotted: ${r.sent.slice(3)}. The cluster shows it.`
              : r.result === 'refused' ? `The cluster refused the spot: ${r.reply.at(-1) ?? ''}`
              : `Sent "${r.sent}"; the cluster did not echo it back${r.reply.length ? ` (it said: ${r.reply.at(-1)})` : ''}.`; }), () => msg); }}>Spot me</button>
      </div>
      {data.boost && <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13 }} title="When a station has not copied your report, the power doubles, up to 50 W, for the repeat, and goes back when the contact ends. 40 to 10 m.">
        <input type="checkbox" checked={data.boost.on} onChange={(e) => { const on = e.target.checked; void act(wsjtxApi.setBoost(on), on ? 'Repeated reports go out at double power, up to 50 W.' : 'Repeated reports go out at the same power.'); }} />
        More power for a repeated report
      </label>}
      {advanced && <>
        <div style={row}>
          <span className="ss-label" style={{ width: 52 }}>Repeats</span>
          <select className="ss-input" style={{ width: 'auto' }} aria-label="Times each message of a contact is sent" title="Once they have answered: how many times each message is sent before transmit stops" value={data.triesLimit} onChange={(e) => void act(wsjtxApi.setTries(Number(e.target.value)), Number(e.target.value) ? `During a contact each message is sent up to ${e.target.value === '1' ? 'once' : `${e.target.value} times`}.` : 'WSJT-X keeps calling until its watchdog.')}>
            {[...new Set([1, 2, 3, 4, 6, ...(data.triesLimit ? [data.triesLimit] : [])])].sort((a, b) => a - b).map((x) => <option key={x} value={x}>{x} then stop</option>)}<option value={0}>keep calling</option>
          </select>
          <span style={{ fontSize: 11, color: 'var(--muted)' }}>{inst.tries && inst.tries.n ? `${inst.tries.call}: ${inst.tries.n} sent${inst.tries.stopped ? ', stopped' : ''}` : 'after they answer; the first call is set by Tries, at the top'}</span>
        </div>
        <div style={row}>
          <span className="ss-label" style={{ width: 52 }}>SWR</span>
          <select className="ss-input" style={{ width: 'auto' }} aria-label="SWR guard" value={`${data.swr.warn},${data.swr.stop}`} onChange={(e) => { const [w, x] = e.target.value.split(',').map(Number); void act(wsjtxApi.setSwr(w!, x!), `Warn at SWR ${w}, stop TX at ${x}.`); }}>
            {[...new Set([`${data.swr.warn},${data.swr.stop}`, '1.5,2', '2,2.5', '2,3', '2.5,3', '3,4'])].map((v) => <option key={v} value={v}>warn {v.split(',')[0]}, stop {v.split(',')[1]}</option>)}
          </select>
          <span style={{ fontSize: 11, color: 'var(--muted)' }}>read from the radio during every transmission</span>
        </div>
        <WsjtxSettings inst={inst} act={act} />
        <form style={{ display: 'flex', gap: 6 }} onSubmit={(e) => { e.preventDefault(); const t = free.toUpperCase(); let how: string | undefined; void act(wsjtxApi.freeText(inst.id, t, true).then((r) => { how = r.enableTx; setFree(''); }), () => freeTextSaid(t, !!st?.txEnabled || how === 'helper')); }}>
          <input className="ss-input m" aria-label="Free text message" maxLength={13} placeholder="Free text, 13 characters" value={free} onChange={(e) => setFree(e.target.value.toUpperCase())} style={{ flex: 1 }} />
          <button className="ss-btn" type="submit" disabled={!inst.online || !free.trim()}>Send</button>
        </form>
      </>}
    </section>
  );
}

function Meter({ inst, data }: { inst: WInstance; data: WsjtxReply }) {
  const m = inst.meter, st = inst.status;
  if (!m || Date.now() - Date.parse(m.at) >= 300_000 || (m.swr === null && m.fwd === null)) return null;
  const lim = data.swr, peak = m.peakSwr ?? m.swr;
  const tone = peak === null ? 'ss-tag' : peak >= lim.stop ? 'ss-tag ss-bad' : peak >= lim.warn ? 'ss-tag ss-warn' : 'ss-tag ss-good';
  return (
    <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', fontSize: 12 }}>
      <span className="ss-label" style={{ width: 52 }}>{st?.transmitting ? 'TX now' : 'Last TX'}</span>
      {m.fwd !== null && <span className="ss-tag m">{m.fwd} W out</span>}
      {peak !== null && <span className={tone + ' m'} title={`Warns at ${lim.warn}, stops TX at ${lim.stop}`}>SWR {(st?.transmitting ? m.swr ?? peak : peak).toFixed(1)}{peak >= lim.warn ? (peak >= lim.stop ? ' stopped' : ' high') : ''}</span>}
      {m.alc !== null && <span className={m.alc > 0.3 ? 'ss-tag ss-warn m' : 'ss-tag m'} title="ALC: near zero is a clean signal; the drive is set automatically to keep it there">ALC {Math.round(m.alc * 100)}%</span>}
      {data.audio?.helper && data.audio.volume !== null
        ? <span className="ss-tag m" title={data.audio.reason ? `Last change: ${data.audio.reason}` : 'Set automatically from the ALC reading'}>drive {Math.round(data.audio.volume * 100)}% auto</span>
        : <span className="ss-tag ss-warn" title="The helper on the WSJT-X computer that sets the audio level is not running">drive: helper off</span>}
    </div>
  );
}
