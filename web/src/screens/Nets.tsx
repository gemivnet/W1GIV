// Nets & skeds: canvas sample calendar (week and month views) until a calendar backend exists.
import { useState } from 'react';
import { Sample, Seg } from '../components/ui';
import { EVENTS, KIND_BG, MONTH, SKEDS, TODAY, WEEK, YEAR, type Ev } from '../sample/nets';

type Range = 'Week' | 'Month';
const DOW = ['MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT', 'SUN'];
const monIdx = (d: number) => (new Date(YEAR, MONTH, d).getDay() + 6) % 7;
const NOT_YET = 'Nets and skeds are not connected yet, so nothing was saved.';

function EventButton({ e, on, pick, compact }: { e: Ev; on: boolean; pick: (e: Ev) => void; compact?: boolean }) {
  return (
    <button type="button" aria-pressed={on} onClick={() => pick(e)}
      style={{ display: 'flex', flexDirection: 'column', gap: 1, padding: compact ? '4px 6px' : '7px 8px', borderRadius: compact ? 6 : 8, border: 0, font: 'inherit', textAlign: 'left', cursor: 'pointer', color: 'var(--ink)', background: KIND_BG[e.kind], boxShadow: on ? 'inset 0 0 0 2px #0071E3' : undefined, minWidth: 0 }}>
      <span className="m" style={{ fontSize: 11, color: 'var(--ink2)' }}>{e.t}</span>
      <span style={{ fontSize: compact ? 11 : 12, fontWeight: 600, lineHeight: 1.3 }}>{e.n}</span>
      {!compact && <span style={{ fontSize: 11, color: 'var(--ink2)' }}>{e.f}</span>}
    </button>
  );
}

function Detail({ e, note }: { e: Ev; note: (s: string) => void }) {
  const box = { background: 'var(--soft)', borderRadius: 10, padding: '10px 12px' } as const;
  return (
    <section className="card" aria-label={e.n} style={{ flex: '1 1 560px', minWidth: 0, padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <div><div className="lbl">{e.when}</div><div style={{ fontSize: 18, fontWeight: 700, marginTop: 2 }}>{e.n}</div></div>
        <div style={{ flex: 1 }} />
        <span className="chip m">{e.net?.freq ?? e.f}</span>
        {e.net && <span className="chip">{e.net.rig}</span>}
      </div>
      {e.net ? (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(150px,1fr))', gap: 10 }}>
            <div style={box}><div className="lbl">NET CONTROL</div><div className="m" style={{ fontSize: 15, fontWeight: 600 }}>{e.net.ncs}</div></div>
            <div style={box}><div className="lbl">YOUR CHECK-INS</div><div className="m" style={{ fontSize: 15, fontWeight: 600 }}>{e.net.checkins}</div></div>
            <div style={box}><div className="lbl">REMINDER</div><div style={{ fontSize: 15, fontWeight: 600 }}>{e.net.reminder}</div></div>
          </div>
          <div style={{ fontSize: 13, color: 'var(--ink2)', lineHeight: 1.5 }}>{e.net.about}</div>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button className="btn bp" onClick={() => note(NOT_YET)}>Check in</button>
            <button className="btn" onClick={() => note(NOT_YET)}>Log list of stations heard</button>
          </div>
        </>
      ) : (
        <div style={{ fontSize: 13, color: 'var(--ink2)', lineHeight: 1.5 }}>
          {e.kind === 'sked' ? 'A sked with one station. At sked time the rig tunes itself and the QSO form opens with the call filled in.'
            : e.kind === 'contest' ? 'Contest weekend. The Contest screen switches on at the start with the exchange and dupe checking ready.'
              : 'Satellite pass. The Satellites screen has the sky plot and Doppler tracking for it.'}
        </div>
      )}
    </section>
  );
}

export default function Nets() {
  const [range, setRange] = useState<Range>('Week');
  const [selId, setSel] = useState(EVENTS.find((e) => e.day === 8 && e.kind === 'net')!.id);
  const [msg, setMsg] = useState('');
  const sel = EVENTS.find((e) => e.id === selId)!;
  const pick = (e: Ev) => setSel(e.id);
  const byDay = (d: number) => EVENTS.filter((e) => e.day === d);
  const week = Array.from({ length: WEEK.to - WEEK.from + 1 }, (_, i) => WEEK.from + i);
  const lead = monIdx(1);
  const month = [...Array<number | null>(lead).fill(null), ...Array.from({ length: 31 }, (_, i) => i + 1)];

  return (
    <>
      <style>{`
        .nets-week { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 8px; }
        .nets-month { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 6px; min-width: 680px; }
        @media (max-width: 760px) { .nets-week { grid-template-columns: 1fr; } .nets-week > div { min-height: 0 !important; } }
      `}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Nets &amp; Skeds</h1>
        <Seg label="Range" value={range} options={['Week', 'Month'] as const} onChange={setRange} large />
        <span style={{ fontSize: 14, color: 'var(--muted)' }}>{range === 'Week' ? 'Dec 7 - 13, 2026' : 'December 2026'} · Central time</span>
        <Sample what="The net and sked calendar" />
        <div style={{ flex: 1 }} />
        <button className="btn" onClick={() => setMsg(NOT_YET)}>New net</button>
        <button className="btn bp" onClick={() => setMsg(NOT_YET)}>New sked</button>
      </header>

      {msg && <div className="soft" role="status" style={{ padding: '8px 12px', fontSize: 13 }}>{msg}</div>}

      {range === 'Week' ? (
        <section className="card nets-week" aria-label="Week" style={{ padding: 12 }}>
          {week.map((d) => (
            <div key={d} style={{ display: 'flex', flexDirection: 'column', gap: 6, minHeight: 230, borderRadius: 10, padding: 8, background: d === TODAY ? '#F5F9FF' : '#FAFAFB' }}>
              <div style={{ display: 'flex', alignItems: 'baseline', gap: 6, padding: '0 2px 4px' }}>
                <span className="lbl">{DOW[monIdx(d)]}</span>
                <span style={{ fontSize: 17, fontWeight: d === TODAY ? 700 : 600, color: d === TODAY ? '#0058B0' : 'var(--ink)' }}>{d}</span>
              </div>
              {byDay(d).map((e) => <EventButton key={e.id} e={e} on={e.id === selId} pick={pick} />)}
            </div>
          ))}
        </section>
      ) : (
        <section className="card" aria-label="Month" style={{ padding: 12, overflowX: 'auto' }}>
          <div className="nets-month">
            {DOW.map((d) => <span key={d} className="lbl" style={{ padding: '0 4px' }}>{d}</span>)}
            {month.map((d, i) => d === null ? <div key={`x${i}`} /> : (
              <div key={d} style={{ display: 'flex', flexDirection: 'column', gap: 4, minHeight: 92, borderRadius: 8, padding: 6, background: d === TODAY ? '#F5F9FF' : '#FAFAFB' }}>
                <span style={{ fontSize: 13, fontWeight: d === TODAY ? 700 : 600, color: d === TODAY ? '#0058B0' : 'var(--ink)' }}>{d}</span>
                {byDay(d).map((e) => <EventButton key={e.id} e={e} on={e.id === selId} pick={pick} compact />)}
              </div>
            ))}
          </div>
        </section>
      )}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <Detail e={sel} note={setMsg} />
        <section className="card" aria-label="Skeds" style={{ flex: '0 1 380px', minWidth: 'min(300px, 100%)', padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 4 }}>
          <h2 style={{ marginBottom: 8 }}>Skeds</h2>
          {SKEDS.map((s) => (
            <div key={s.d + s.t} style={{ display: 'flex', gap: 12, padding: '9px 0', borderTop: '1px solid var(--line2)' }}>
              <div style={{ width: 58 }}><div style={{ fontSize: 13, fontWeight: 600 }}>{s.d}</div><div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{s.t}</div></div>
              <div style={{ flex: 1, minWidth: 0 }}><div className="m" style={{ fontSize: 13, fontWeight: 600 }}>{s.call}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{s.f}</div></div>
              <span className={s.cls}>{s.st}</span>
            </div>
          ))}
        </section>
      </div>
    </>
  );
}
