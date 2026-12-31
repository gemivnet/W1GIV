// Where the decodes sit in the audio passband, the last four periods top to bottom, with RX and TX markers and the
// quiet spots the server suggests for our own signal (Call CQ moves to the first when our own is taken).
import type { DigitalAdvice } from '../../api/digital';
import type { WDecode } from '../../api/wsjtx';
import { fmtUtc, recentPeriods } from './BandActivity';
import type { WInstance } from '../../api/wsjtx';

export function Passband({ inst, quiet, onPick, onSetRx, answerable }: { inst: WInstance; quiet: DigitalAdvice['quiet']; onPick: (seq: number) => void; onSetRx?: (hz: number) => void; answerable: (d: WDecode) => boolean }) {
  const { periods: oldest, recent, sent } = recentPeriods(inst);
  const periods = [...oldest].reverse();
  const rxDf = inst.status?.rxDf, txDf = inst.status?.txDf;
  const pct = (hz: number, max = 98.5) => `${Math.max(0, Math.min(max, (hz / 3000) * 100))}%`;
  const spots = quiet.slice(0, 3);
  return (
    <section className="ss-panel" aria-label="Passband" style={{ padding: '12px 14px 10px', display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <span className="ss-label">Passband · last {periods.length || 4} periods, newest on top</span>
        {spots.length > 0 && <span style={{ fontSize: 12, color: 'var(--ink-2)' }} title={spots.map((q) => `${q.df} Hz: ${q.text}`).join('\n')}>Quiet now: <span className="m" style={{ fontWeight: 600 }}>{spots.map((q) => q.df.toLocaleString('en-US')).join(', ')} Hz</span> <span className="ss-muted">(Call CQ moves to a clear spot by itself)</span></span>}
        <div style={{ flex: 1 }} />
        {rxDf !== undefined && <span style={{ fontSize: 12, color: 'var(--muted)' }}>RX <span className="m" style={{ color: 'var(--good-ink)', fontWeight: 600 }}>{rxDf.toLocaleString('en-US')} Hz</span> · TX <span className="m" style={{ color: 'var(--bad-ink)', fontWeight: 600 }}>{(txDf ?? 0).toLocaleString('en-US')} Hz</span></span>}
      </div>
      <div title={onSetRx ? 'Click an empty spot to move the Rx offset there' : undefined}
        onClick={(e) => { if (!onSetRx || e.target !== e.currentTarget) return; const r = e.currentTarget.getBoundingClientRect(); onSetRx(Math.max(100, Math.min(3000, Math.round(((e.clientX - r.left) / r.width) * 3000 / 10) * 10))); }}
        style={{ position: 'relative', height: 132, borderRadius: 'var(--radius-md)', overflow: 'hidden', background: 'var(--band-bg)', border: '1px solid var(--band-line)', cursor: onSetRx ? 'crosshair' : undefined }}>
        {[33, 66, 99].map((y) => <div key={y} style={{ position: 'absolute', left: 0, right: 0, top: y, height: 1, background: 'var(--band-line)', pointerEvents: 'none' }} />)}
        {spots.map((q, i) => (
          <div key={q.df} aria-hidden="true" style={{ position: 'absolute', top: 0, bottom: 0, left: pct(q.df), width: `${(50 / 3000) * 100}%`, minWidth: 12, background: 'var(--band-quiet)', borderLeft: '1px dashed var(--good-ink)', borderRight: '1px dashed var(--good-ink)', pointerEvents: 'none' }}>
            {i === 0 && <span style={{ position: 'absolute', bottom: 2, left: '100%', marginLeft: 3, fontSize: 10, color: 'var(--good-ink)', whiteSpace: 'nowrap' }}>quiet</span>}
          </div>
        ))}
        {recent.map((d) => {
          const can = answerable(d);
          return (
            <button key={d.seq} type="button" tabIndex={-1} title={`${d.message} · ${d.snr} dB · ${d.df} Hz${can ? ' · click to answer' : ''}`} aria-label={d.message} onClick={() => { if (can) onPick(d.seq); }}
              style={{ position: 'absolute', left: pct(d.df), top: periods.indexOf(d.utc) * 33 + 6, width: 12, height: 21, padding: 0, borderRadius: 3, border: d.toMe ? '2px solid var(--band-me)' : 'none', cursor: can ? 'pointer' : 'default',
                opacity: d.cq && !can ? 0.35 : 1, background: d.needed === 'entity' || d.needed === 'grid' ? 'var(--band-new)' : d.snr >= -5 ? 'var(--band-strong)' : d.snr <= -18 ? 'var(--band-weak)' : 'var(--band-mid)' }} />
          );
        })}
        {sent.map((x) => (
          <div key={`s${x.utc}${x.message}`} title={`You: ${x.message}`} style={{ position: 'absolute', left: pct(x.df, 80), top: periods.indexOf(x.utc) * 33 + 6, height: 21, display: 'flex', alignItems: 'center', gap: 4, pointerEvents: 'none' }}>
            <span style={{ width: 12, height: 21, borderRadius: 3, background: 'var(--band-tx)' }} />
            <span className="m" style={{ fontSize: 11, fontWeight: 600, color: 'var(--bad-ink)', background: 'color-mix(in srgb, var(--surface) 85%, transparent)', padding: '0 3px', borderRadius: 3, whiteSpace: 'nowrap' }}>You: {x.message}</span>
          </div>
        ))}
        {periods.map((u, r) => <span key={`l${u}`} className="m" style={{ position: 'absolute', right: 4, top: r * 33 + 2, fontSize: 10, color: 'var(--muted)', pointerEvents: 'none' }}>{fmtUtc(u)}</span>)}
        {rxDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: pct(rxDf), width: 2, background: 'var(--good-ink)', pointerEvents: 'none' }} />}
        {txDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: pct(txDf), width: 2, background: 'var(--band-tx)', pointerEvents: 'none' }} />}
      </div>
      <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}>
        <span>0</span><span>500</span><span>1000</span><span>1500</span><span>2000</span><span>2500</span><span>3000 Hz</span>
      </div>
    </section>
  );
}
