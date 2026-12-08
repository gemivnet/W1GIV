// Digital: WSJT-X (or JTDX) next to the radio, over its UDP link through the server. Band activity, the passband
// map, the QSO in progress and the QSOs WSJT-X logged are all live. Clicking a CQ or a call to you answers it, as a
// double-click in WSJT-X would. "Recent FT8" is from the log.
import { useEffect, useState } from 'react';
import { api, useLoad } from '../api';
import { useRouter } from '../router';
import { CallLink } from '../components/CallLink';
import { Seg } from '../components/ui';
import { rst } from '../format';
import { dial, NEEDED_LABEL, wsjtxApi, type WDecode, type WInstance, type WPending, type WsjtxReply } from '../api/wsjtx';

const big = (d: WDecode) => d.needed === 'entity' || d.needed === 'grid';
/** You, then a new DXCC or grid; a new band, call or mode only on a CQ (on every reply it would be noise). */
const tagOf = (d: WDecode): [string, string] | null =>
  d.toMe ? ['You', 'chip warn'] : big(d) ? [NEEDED_LABEL[d.needed!], 'chip info'] : d.needed && d.cq ? [NEEDED_LABEL[d.needed], 'chip'] : null;
/** A decode's text with the sending call as a QRZ link (also inside <> for a hashed call); the rest stays text. */
function Message({ d }: { d: WDecode }) {
  if (!d.call) return <>{d.message}</>;
  return <>{d.message.split(/(\s+)/).map((tok, i) => (tok.replace(/[<>]/g, '') === d.call ? <CallLink key={i} call={d.call!} style={{ fontWeight: 'inherit' }} /> : tok))}</>;
}

/** A row that opens a QSO: a div, so the call inside can be its own link. */
function QsoRow({ id, children, style }: { id: number; children: React.ReactNode; style: React.CSSProperties }) {
  const { go } = useRouter();
  return (
    <div role="link" tabIndex={0} className="click" onClick={() => go(`/qso/${id}`)} onKeyDown={(e) => { if (e.key === 'Enter') go(`/qso/${id}`); }}
      style={{ cursor: 'pointer', color: 'var(--ink)', ...style }}>{children}</div>
  );
}

const canAnswer = (d: WDecode) => !!d.call && (d.cq || d.toMe);

export default function Digital() {
  const [data, setData] = useState<WsjtxReply | null>(null);
  const [err, setErr] = useState('');
  const [pick, setPick] = useState<string | null>(null);
  const [highlight, setHighlight] = useState(true);
  const [cqOnly, setCqOnly] = useState(false);
  const [note, setNote] = useState('');
  const [free, setFree] = useState('');
  const ft8 = useLoad(() => api.qsos({ mode: 'FT8', limit: 4 }));
  const [pending, setPending] = useState<WPending[]>([]);
  const loadPending = () => wsjtxApi.pending().then(setPending, () => {});
  useEffect(() => { void loadPending(); const t = setInterval(loadPending, 15_000); return () => clearInterval(t); }, []);

  useEffect(() => {
    let live = true;
    const load = () => wsjtxApi.get().then((d) => { if (live) { setData(d); setErr(''); } }, (e: Error) => { if (live) setErr(e.message); });
    void load();
    const t = setInterval(load, 1500);
    return () => { live = false; clearInterval(t); };
  }, []);

  const inst: WInstance | undefined = data?.instances.find((i) => i.id === pick) ?? data?.instances[0];
  const st = inst?.status ?? null;
  const act = (p: Promise<void>, ok: string) => p.then(() => setNote(ok), (e: Error) => setNote(e.message));
  const answer = (d: WDecode) => { if (inst && canAnswer(d)) void act(wsjtxApi.reply(inst.id, d.seq), `Answering ${d.call} in WSJT-X.`); };

  // The last four periods, newest first
  const periods = [...new Set((inst?.decodes ?? []).map((d) => d.utc))].slice(-4);
  const recent = (inst?.decodes ?? []).filter((d) => periods.includes(d.utc));
  const rows = [...recent].reverse().filter((d) => !cqOnly || d.cq);

  return (
    <>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Digital</h1>
        {data && data.instances.length > 1 && <Seg label="WSJT-X instance" value={inst!.id} options={data.instances.map((i) => ({ value: i.id, label: i.id }))} onChange={setPick} />}
        <div style={{ flex: 1 }} />
        {inst ? (
          <>
            <span className={inst.online ? 'chip ok' : 'chip warn'}><span style={{ width: 6, height: 6, borderRadius: '50%', background: inst.online ? 'var(--green)' : '#C77700' }} />{inst.id}{inst.version ? ` ${inst.version}` : ''}{inst.online ? '' : ' · not heard for a minute'}</span>
            {st && <span className="chip m">{dial(st.dialHz)} · {st.mode}{inst.band ? ` · ${inst.band.toLowerCase()}` : ''}</span>}
            <button className="btn br" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id), 'Halt TX sent to WSJT-X.')}>Halt TX</button>
          </>
        ) : <span className="chip">WSJT-X not linked</span>}
      </header>

      {err && <div role="alert" className="soft" style={{ padding: '8px 12px', fontSize: 13 }}>Could not reach the server: {err}</div>}
      {note && <div role="status" className="soft" style={{ padding: '8px 12px', fontSize: 13 }}>{note}</div>}

      {pending.length > 0 && <Held list={pending} reload={loadPending} setNote={setNote} />}

      {data && !inst && <Setup port={data.listening.port} error={data.listening.error} host={data.listening.advertise} />}

      {inst && (
        <>
          <Passband decodes={recent} rxDf={st?.rxDf} txDf={st?.txDf} onPick={answer} />

          <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
            <section className="card" aria-label="Band activity" style={{ flex: '1 1 560px', minWidth: 0, overflow: 'hidden' }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '12px 14px 6px', flexWrap: 'wrap' }}>
                <h2>Band activity</h2>{inst.band && <span className="chip">{inst.band.toLowerCase()}</span>}<div style={{ flex: 1 }} />
                <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={highlight} onChange={(e) => setHighlight(e.target.checked)} />Highlight needed</label>
                <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--ink2)' }}><input type="checkbox" checked={cqOnly} onChange={(e) => setCqOnly(e.target.checked)} />CQ only</label>
              </div>
              <div style={{ overflowX: 'auto' }}>
                {rows.length === 0 ? <div className="empty">{st?.decoding === false ? 'WSJT-X is not decoding (Monitor is off).' : 'No decodes yet. They show here at the end of each period.'}</div> : (
                  <table>
                    <thead><tr><th>UTC</th><th>dB</th><th>DT</th><th>Hz</th><th style={{ width: '100%' }}>Message</th><th /></tr></thead>
                    <tbody>
                      {rows.map((d) => {
                        const tag = tagOf(d);
                        const hi = d.toMe || (highlight && big(d));
                        return (
                          <tr key={d.seq} className={canAnswer(d) ? 'click' : undefined} title={canAnswer(d) ? `Answer ${d.call}` : undefined} onClick={() => answer(d)}
                            tabIndex={canAnswer(d) ? 0 : undefined} onKeyDown={(e) => { if (e.key === 'Enter') answer(d); }}
                            style={{ background: d.toMe ? '#FFF6EC' : hi ? '#F3F8FE' : undefined }}>
                            <td className="m" style={{ color: 'var(--muted)' }}>{d.utc}</td>
                            <td className="m">{d.snr > 0 ? `+${d.snr}` : d.snr}</td>
                            <td className="m" style={{ color: 'var(--muted)' }}>{d.dt.toFixed(1)}</td>
                            <td className="m">{d.df}</td>
                            <td className="m" style={{ fontWeight: hi ? 600 : 400, color: d.lowConfidence ? 'var(--muted)' : undefined }}>{<Message d={d} />}</td>
                            <td>{tag && <span className={tag[1]}>{tag[0]}</span>}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                )}
              </div>
            </section>

            <div style={{ flex: '0 1 380px', minWidth: 300, display: 'flex', flexDirection: 'column', gap: 16 }}>
              <section className="card" aria-label="Current QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <h2>In QSO</h2>
                  {st?.dxCall ? <CallLink call={st.dxCall} style={{ fontSize: 15, color: '#0058B0' }} /> : <span style={{ fontSize: 15, fontWeight: 600, color: 'var(--muted)' }}>nobody yet</span>}
                  {st?.dxGrid && <span className="chip m">{st.dxGrid}</span>}<div style={{ flex: 1 }} />
                  {st && <span className={st.transmitting ? 'chip bad' : st.txEnabled ? 'chip warn' : 'chip'}>{st.transmitting ? 'Transmitting' : st.txEnabled ? 'TX enabled' : 'TX off'}</span>}
                </div>
                {st && (
                  <div className="m" style={{ background: 'var(--soft)', borderRadius: 10, padding: '10px 12px', fontSize: 12, lineHeight: 1.7, color: 'var(--ink2)' }}>
                    <div>RX {st.rxDf} Hz · TX {st.txDf} Hz{st.report ? ` · report ${st.report}` : ''}</div>
                    {st.txMessage && <div style={{ color: '#B0001A' }}>Next: {st.txMessage}</div>}
                    {st.txWatchdog && <div style={{ color: '#9A3D00' }}>The TX watchdog stopped transmitting.</div>}
                    {st.config && <div style={{ color: 'var(--muted)' }}>Configuration {st.config}{st.deCall ? <> · <CallLink call={st.deCall} style={{ fontWeight: 400 }} /> {st.deGrid}</> : ''}</div>}
                  </div>
                )}
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button className="btn" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id, true), 'Auto TX turned off in WSJT-X.')}>Stop auto TX</button>
                  <button className="btn br" disabled={!inst.online} onClick={() => void act(wsjtxApi.halt(inst.id), 'Halt TX sent to WSJT-X.')}>Halt TX now</button>
                </div>
                <form style={{ display: 'flex', gap: 6 }} onSubmit={(e) => { e.preventDefault(); const t = free.toUpperCase(); void act(wsjtxApi.freeText(inst.id, t, true), `Free text "${t}" queued in WSJT-X.`).then(() => setFree('')); }}>
                  <input className="inp m" aria-label="Free text message" maxLength={13} placeholder="Free text, 13 characters" value={free} onChange={(e) => setFree(e.target.value.toUpperCase())} style={{ flex: 1 }} />
                  <button className="btn" type="submit" disabled={!inst.online || !free.trim()}>Send</button>
                </form>
              </section>

              <section className="card" aria-label="Logged from WSJT-X" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
                <h2>Logged from WSJT-X</h2>
                {inst.logged.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>QSOs you log in WSJT-X land in the logbook here, with the active rig.</div>
                  : inst.logged.map((l, i) => l.id
                    ? <QsoRow key={i} id={l.id} style={{ fontSize: 13, display: 'flex', justifyContent: 'space-between', gap: 10 }}><CallLink call={l.call} /><span style={{ color: 'var(--muted)' }}>{l.band.toLowerCase()} {l.mode} · {l.at.slice(11, 16)} UTC</span></QsoRow>
                    : <div key={i} style={{ fontSize: 12, color: '#9A3D00' }}><CallLink call={l.call} /> held, not logged yet: {l.error}</div>)}
              </section>

              <RecentFt8 />
            </div>
          </div>
        </>
      )}

      {!inst && <RecentFt8 />}
    </>
  );

  function RecentFt8() {
    return (
      <section className="card" aria-label="Recent FT8" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8, maxWidth: inst ? undefined : 720 }}>
        <div style={{ display: 'flex', alignItems: 'center' }}><h2>Recent FT8 in the log</h2><div style={{ flex: 1 }} /><span className="m" style={{ fontSize: 13, color: 'var(--muted)' }}>{ft8.data ? ft8.data.total.toLocaleString('en-US') : ''}</span></div>
        {ft8.error ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Could not load: {ft8.error}</div>
          : !ft8.data ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>Loading…</div>
          : ft8.data.rows.length === 0 ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>No FT8 contacts in the log yet.</div>
          : ft8.data.rows.map((q) => {
            const parts = [rst(q), q.fields.TX_PWR ? `${Math.round(Number(q.fields.TX_PWR))} W` : '', q.fields.MY_ANTENNA ?? ''].filter(Boolean);
            return (
              <QsoRow key={q.id} id={q.id} style={{ fontSize: 13, display: 'flex', justifyContent: 'space-between', gap: 10 }}>
                <CallLink call={q.call} />
                <span style={{ color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{parts.length ? parts.join(' · ') : q.time.slice(0, 10)}</span>
              </QsoRow>
            );
          })}
      </section>
    );
  }
}

/** Where the decodes sit in the audio passband, the last four periods top to bottom, with RX and TX markers. */
function Passband({ decodes, rxDf, txDf, onPick }: { decodes: WDecode[]; rxDf?: number; txDf?: number; onPick: (d: WDecode) => void }) {
  const periods = [...new Set(decodes.map((d) => d.utc))].reverse();
  const x = (hz: number) => `${Math.max(0, Math.min(98.5, (hz / 3000) * 100))}%`;
  return (
    <section className="card" aria-label="Passband" style={{ padding: '12px 14px 10px', display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <span className="lbl">PASSBAND · LAST {periods.length || 4} PERIODS, NEWEST ON TOP</span><div style={{ flex: 1 }} />
        {rxDf !== undefined && <span style={{ fontSize: 12, color: 'var(--muted)' }}>RX <span className="m" style={{ color: '#1E6B34', fontWeight: 600 }}>{rxDf.toLocaleString('en-US')} Hz</span> · TX <span className="m" style={{ color: '#B0001A', fontWeight: 600 }}>{(txDf ?? 0).toLocaleString('en-US')} Hz</span></span>}
      </div>
      <div style={{ position: 'relative', height: 132, borderRadius: 8, overflow: 'hidden', background: '#F4F7FB', border: '1px solid #E5EAF2' }}>
        {[33, 66, 99].map((y) => <div key={y} style={{ position: 'absolute', left: 0, right: 0, top: y, height: 1, background: '#E5EAF2' }} />)}
        {decodes.map((d) => {
          const row = periods.indexOf(d.utc);
          const strong = d.snr >= -5, weak = d.snr <= -18;
          return (
            <button key={d.seq} type="button" title={`${d.message} · ${d.snr} dB · ${d.df} Hz`} aria-label={d.message} onClick={() => onPick(d)}
              style={{ position: 'absolute', left: x(d.df), top: row * 33 + 6, width: 12, height: 21, padding: 0, borderRadius: 3, border: d.toMe ? '2px solid #C77700' : 'none', cursor: canAnswer(d) ? 'pointer' : 'default',
                background: d.needed === 'entity' || d.needed === 'grid' ? '#0B5FC7' : strong ? '#4C93EA' : weak ? '#C9DDF6' : '#7FB2F0' }} />
          );
        })}
        {rxDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: x(rxDf), width: 2, background: 'var(--green)' }} />}
        {txDf !== undefined && <div style={{ position: 'absolute', top: 0, bottom: 0, left: x(txDf), width: 2, background: '#D70015' }} />}
      </div>
      <div className="m" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--muted)' }}>
        <span>0</span><span>500</span><span>1000</span><span>1500</span><span>2000</span><span>2500</span><span>3000 Hz</span>
      </div>
    </section>
  );
}

/** QSOs WSJT-X logged that no live station profile took. Kept on the server; retried after a profile is fixed. */
function Held({ list, reload, setNote }: { list: WPending[]; reload: () => void; setNote: (s: string) => void }) {
  const retry = (id?: number) => wsjtxApi.retry(id).then((r) => { setNote(r.logged ? `${r.logged} held QSO${r.logged === 1 ? '' : 's'} logged.` : 'Still no station profile takes them.'); reload(); }, (e: Error) => setNote(e.message));
  return (
    <section className="card" role="alert" aria-label="Held QSOs" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8, borderColor: '#F3C98B' }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <h2>{list.length} QSO{list.length === 1 ? '' : 's'} from WSJT-X held</h2><div style={{ flex: 1 }} />
        <button className="btn" onClick={() => void retry()}>Try again</button>
      </div>
      <div style={{ fontSize: 12, color: 'var(--ink2)' }}>No live station profile matched them, so they are not in the log yet. Fix the profile (or the grid and call in WSJT-X), then try again.</div>
      {list.slice(0, 10).map((p) => (
        <div key={p.id} style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, flexWrap: 'wrap' }}>
          <CallLink call={p.call} />
          <span className="m" style={{ color: 'var(--muted)' }}>{p.date.replace(/^(\d{4})(\d{2})(\d{2})$/, '$1-$2-$3')} {p.time.replace(/^(\d{2})(\d{2}).*/, '$1:$2')} UTC · {p.band.toLowerCase()} {p.mode}{p.myGrid ? ` · from ${p.myGrid}` : ''}{p.stationCall ? ` as ${p.stationCall}` : ''}</span>
          <span style={{ color: '#9A3D00', flex: 1, minWidth: 200 }}>{p.reason}</span>
          <button className="btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => void retry(p.id)}>Retry</button>
          <button className="btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => { if (confirm(`Remove the held QSO with ${p.call}? It will not be logged.`)) void wsjtxApi.dropPending(p.id).then(reload); }}>Remove</button>
        </div>
      ))}
      {list.length > 10 && <div style={{ fontSize: 12, color: 'var(--muted)' }}>and {list.length - 10} more</div>}
    </section>
  );
}

function Setup({ port, error, host }: { port: number; error: string | null; host: string | null }) {
  return (
    <section className="card" aria-label="Link WSJT-X" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 720 }}>
      <h2>Link WSJT-X</h2>
      {error ? <div style={{ fontSize: 13, color: '#9A3D00' }}>The server could not listen for WSJT-X on UDP port {port}: {error}</div> : (
        <>
          <div style={{ fontSize: 13, color: 'var(--ink2)', lineHeight: 1.6 }}>
            Nothing has been heard from WSJT-X yet. In WSJT-X (or JTDX) on the computer next to the radio, open File, Settings, Reporting, and set:
          </div>
          <div className="m" style={{ background: 'var(--soft)', borderRadius: 10, padding: '10px 12px', fontSize: 13, lineHeight: 1.8 }}>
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
