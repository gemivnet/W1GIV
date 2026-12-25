// One state, entity, zone or grid: who is on the air now that would fill it, and the contacts behind it.
import { useEffect, useRef } from 'react';
import { awardsApi, type AwardKind, type Via } from '../../api/awards';
import { spotFreq, usePoll } from '../../api/spots';
import { band as bandName, date, n } from '../../format';
import { Link } from '../../router';
import { CallLink } from '../CallLink';
import { Failed, Loading } from '../ui';
import { noSpottingHelp, NOT_CHECKED } from '../spots/contestGuard';
import { useTuneWork } from '../spots/TuneWork';

const KIND: Record<AwardKind, string> = { dxcc: 'DXCC entity', state: 'Worked All States', zone: 'CQ zone', grid: 'VUCC grid' };

export function AwardDetail({ kind, k, name, band, station, via, stationName, close }: { kind: AwardKind; k: string; name: string; band?: string; station?: string; via: Via; stationName: string; close: () => void }) {
  const q = usePoll(() => awardsApi.detail(kind, k, { band, station, via }), [kind, k, band, station, via], 60_000);
  const contest = usePoll(noSpottingHelp, [], 60_000);
  const { buttons } = useTuneWork();
  const ref = useRef<HTMLElement>(null);
  useEffect(() => { ref.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }); }, [kind, k]);
  const d = q.data && q.data.kind === kind && q.data.key === k ? q.data : undefined;
  const status = !d ? null : d.confirmed ? ['ss-tag ss-good', 'Confirmed'] : d.worked ? ['ss-tag ss-warn', 'Worked, not confirmed'] : ['ss-tag ss-info', 'Missing'];
  return (
    <section ref={ref} className="ss-panel" aria-label={`${name} details`} style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12, scrollMarginTop: 70, boxShadow: '0 0 0 2px var(--accent-ink)' }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <span style={{ fontSize: 18, fontWeight: 700 }}>{name}</span>
        <span style={{ fontSize: 13, color: 'var(--muted)' }}>{KIND[kind]}{band ? ` on ${bandName(band)}` : ''}</span>
        {status && <span className={status[0]}>{status[1]}</span>}
        <div style={{ flex: 1 }} />
        <button type="button" className="ss-btn" onClick={close}>Close</button>
      </div>
      {q.error && !d ? <Failed error={q.error} retry={q.reload} /> : !d ? <Loading /> : (
        <div style={{ display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          <div style={{ flex: '1 1 340px', minWidth: 0 }}>
            <div className="ss-label" style={{ marginBottom: 4 }}>On the air now</div>
            {!d.live ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Spots are for your live station. These counts are for {stationName}, so none are shown.</div>
              : contest.data === undefined ? <Loading />
              : contest.data ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>{contest.data.unknown ? NOT_CHECKED : <>Hidden while you log {contest.data.title} as not assisted.</>}</div>
              : d.spots.length === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>Nobody spotted right now.{kind === 'state' ? ' A spot shows here once its state is known, from its park or from a callsign lookup.' : ''}</div>
              : d.spots.slice(0, 8).map((s) => (
                <div key={`${s.call}|${s.band}`} style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '7px 0', borderTop: '1px solid var(--line)', fontSize: 13 }}>
                  <div style={{ flex: 1, minWidth: 0 }}><CallLink call={s.call} freq={s.freq / 1000} mode={s.mode} /><div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{spotFreq(s.freq)} {s.mode}{s.park ? ` · ${s.park}` : ''}</div></div>
                  {buttons(s)}
                </div>
              ))}
            {d.live && contest.data === null && d.spots.length > 8 && <div style={{ fontSize: 12, color: 'var(--muted)', paddingTop: 6 }}>and {d.spots.length - 8} more</div>}
          </div>
          <div style={{ flex: '1 1 340px', minWidth: 0 }}>
            <div className="ss-label" style={{ marginBottom: 4 }}>{d.total ? `${n(d.total)} ${d.total === 1 ? 'contact' : 'contacts'} in the log` : 'In the log'}</div>
            {d.total === 0 ? <div style={{ fontSize: 13, color: 'var(--muted)' }}>No contact counts for it yet.</div> : (
              <div style={{ maxHeight: 280, overflowY: 'auto' }}>
                {d.contacts.map((c) => (
                  <div key={c.id} style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '7px 0', borderTop: '1px solid var(--line)', fontSize: 13 }}>
                    <div style={{ flex: 1, minWidth: 0 }}><CallLink call={c.call} /> <span style={{ color: 'var(--ink-2)' }}>{bandName(c.band)} {c.mode}</span><div style={{ fontSize: 12 }}><Link to={`/qso/${c.id}`}>{date(c.time)}</Link></div></div>
                    <span className={c.confirmed ? 'ss-tag ss-good' : 'ss-tag ss-warn'} title={c.derived ? 'The state comes from the callsign lookup, so it counts as worked only' : undefined}>{c.confirmed ? `Confirmed · ${[c.lotw && 'LoTW', c.qrz && 'QRZ'].filter(Boolean).join(' + ')}` : c.derived ? 'State from lookup' : 'Not confirmed'}</span>
                  </div>
                ))}
                {d.total > d.contacts.length && <div style={{ fontSize: 12, color: 'var(--muted)', paddingTop: 6 }}>The newest {d.contacts.length} are shown.</div>}
              </div>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
