// QSL Cards: LoTW confirmations (/api/qsos?confirmed=true&sort=qsl) and paper cards (/api/qsl: queue, mail, receive,
// postage, scans matched to QSOs, suggestions from unconfirmed entities, printable labels).
import { useEffect, useRef, useState } from 'react';
import { api, useLoad } from '../api';
import { useApp } from '../app';
import { useRouter, Link, useQueryState } from '../router';
import { confirmAsk, Failed, Loading, Seg, useNarrow } from '../components/ui';
import { band, date, mode, n } from '../format';
import { dollars, qslApi, shrinkImage, type Card, type QslAdvice, type Route, type Tab } from '../api/qsl';
import { CallLink } from '../components/CallLink';

const PAGE = 20;
const adifDate = (d?: string) => (d && /^\d{8}$/.test(d) ? `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}` : d ?? '');
const title = (s?: string) => (s && s === s.toUpperCase() ? s.toLowerCase().replace(/\b[a-z]/g, (c) => c.toUpperCase()).replace(/\b(Of|And|The)\b/g, (w) => w.toLowerCase()) : s ?? '');

const ROUTE: Record<Route, string> = { direct: 'Direct', bureau: 'Bureau', manager: 'Manager' };
const qsoLine = (c: Card) => `${date(c.qso.ts)} · ${band(c.qso.band)} ${c.qso.mode}`;

/** LoTW and eQSL chips for a station that confirms there, the alternative to a paper card. */
function Alternatives({ a }: { a: QslAdvice }) {
  return <>{a.alternatives.map((x) => <span key={x} className="ss-tag ss-good" title={`Confirms on ${x}`}>{x}</span>)}</>;
}

/** What the lookup says about confirming with this station: paper or not, manager, alternatives, envelope address. */
function Advice({ c, onChange }: { c: Card; onChange: () => void }) {
  const adv = useLoad(() => qslApi.advice(c.id), [c.id, c.via]);
  const a = adv.data;
  if (adv.error) return <div style={{ fontSize: 12, color: 'var(--muted)' }}>Lookup unavailable: {adv.error}</div>;
  if (!a) return <div style={{ fontSize: 12, color: 'var(--muted)' }}>Looking up how {c.qso.call} confirms…</div>;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 8, fontSize: 13 }}>
      {(a.paper === false || a.alternatives.length > 0) && (
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
          {a.paper === false && <span className="ss-tag ss-warn">Does not return paper cards</span>}
          <Alternatives a={a} />
          {a.alternatives.length > 0 && <span style={{ fontSize: 12, color: 'var(--muted)' }}>an alternative to a card</span>}
        </div>
      )}
      {a.manager && !c.via && <div style={{ fontSize: 12 }}>QSL via <CallLink call={a.manager} /> on QRZ. <button type="button" className="ss-btn" style={{ height: 24, fontSize: 12, padding: '0 8px' }} onClick={() => void qslApi.update(c.id, { route: 'manager', via: a.manager! }).then(onChange)}>Use the manager</button></div>}
      {c.route !== 'bureau' && (
        <div>
          <div className="ss-label" style={{ marginBottom: 4 }}>Mail to{a.address && a.address.to !== c.qso.call ? ` ${a.address.to}` : ''}</div>
          {a.address ? (
            <div aria-label="Mailing address" style={{ fontSize: 13, lineHeight: 1.45, color: 'var(--ink-2)' }}>{a.address.lines.map((l, i) => <div key={i}>{l}</div>)}</div>
          ) : <div style={{ fontSize: 12, color: 'var(--muted)' }}>No address in the lookup. <a href={a.qrzUrl} target="_blank" rel="noreferrer">Check QRZ</a>.</div>}
        </div>
      )}
    </div>
  );
}

function CardDetail({ c, onChange }: { c: Card; onChange: () => void }) {
  const [via, setVia] = useState(c.via);
  const [reason, setReason] = useState(c.reason);
  const [postage, setPostage] = useState('');
  const [err, setErr] = useState('');
  useEffect(() => { setVia(c.via); setReason(c.reason); setPostage(''); setErr(''); }, [c.id, c.via, c.reason]);
  const act = (p: Promise<unknown>) => p.then(() => { setErr(''); onChange(); }, (e: Error) => setErr(e.message));
  const cents = postage ? Math.round(Number(postage) * 100) : undefined;
  return (
    <section className="ss-panel" aria-label="Selected card" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <CallLink call={c.qso.call} style={{ fontSize: 18, color: 'var(--ink)' }} />
        <span className={c.route === 'bureau' ? 'ss-tag' : 'ss-tag ss-info'}>{ROUTE[c.route]}</span>
        <Link to={`/qso/${c.qsoId}`} style={{ fontSize: 12, textDecoration: 'none' }}>QSO</Link><div style={{ flex: 1 }} />
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>{title(c.entity ?? '')}</span>
      </div>
      {c.scans.length > 0 ? (
        <a href={qslApi.scanUrl(c.scans[0]!)} target="_blank" rel="noreferrer"><img src={qslApi.scanUrl(c.scans[0]!)} alt={`QSL card from ${c.qso.call}`} style={{ width: '100%', borderRadius: 10, border: '1px solid var(--line)' }} /></a>
      ) : (
        <div style={{ borderRadius: 10, background: 'var(--sunken)', border: '1px dashed var(--line-strong)', padding: 12, fontSize: 12, color: 'var(--muted)', textAlign: 'center', display: 'flex', flexDirection: 'column', gap: 3 }}>
          <span style={{ fontWeight: 600, color: 'var(--ink-2)' }}>Back of the card</span>
          <span className="m">{c.qso.call} · {c.qso.ts.slice(0, 10)} {c.qso.ts.slice(11, 16)} UTC · {c.qso.freq ? Number(c.qso.freq).toFixed(3) : band(c.qso.band)} {c.qso.mode}{c.qso.rstSent ? ` · ${c.qso.rstSent}` : ''}</span>
        </div>
      )}
      <div style={{ display: 'grid', gridTemplateColumns: '90px 1fr', gap: '8px 12px', fontSize: 13, alignItems: 'center' }}>
        <span style={{ color: 'var(--muted)' }}>Route</span>
        <select className="ss-input" aria-label="Route" value={c.route} onChange={(e) => act(qslApi.update(c.id, { route: e.target.value as Route }))}>{(Object.keys(ROUTE) as Route[]).map((r) => <option key={r} value={r}>{ROUTE[r]}</option>)}</select>
        <span style={{ color: 'var(--muted)' }}>Via</span>
        <input className="ss-input m" aria-label="QSL manager" value={via} placeholder="QSL manager" onChange={(e) => setVia(e.target.value.toUpperCase())} onBlur={() => via !== c.via && act(qslApi.update(c.id, { via }))} />
        <span style={{ color: 'var(--muted)' }}>Why</span>
        <input className="ss-input" aria-label="Why" value={reason} onChange={(e) => setReason(e.target.value)} onBlur={() => reason !== c.reason && act(qslApi.update(c.id, { reason }))} />
        <span style={{ color: 'var(--muted)' }}>Sent</span>
        <span>{c.sentAt ? `${c.sentAt.slice(0, 10)}${c.postageCents ? ` · ${dollars(c.postageCents)}` : ''}${c.waitingDays !== null ? ` · ${c.waitingDays} days ago` : ''}` : c.queuedAt ? 'Not yet' : 'Not sending'}</span>
        <span style={{ color: 'var(--muted)' }}>Received</span><span>{c.rcvdAt ? `${c.rcvdAt.slice(0, 10)}${c.rcvdRoute ? ` · ${ROUTE[c.rcvdRoute as Route] ?? c.rcvdRoute}` : ''}` : 'No'}</span>
        <span style={{ color: 'var(--muted)' }}>LoTW</span><span>{c.lotwConfirmed ? `${title(c.entity ?? '')} is confirmed on LoTW` : 'Entity not confirmed on LoTW'}</span>
      </div>
      <Advice c={c} onChange={onChange} />
      {!c.sentAt && c.queuedAt && c.route !== 'bureau' && (
        <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13 }}><span style={{ color: 'var(--muted)', width: 90 }}>Postage $</span>
          <input className="ss-input m" inputMode="decimal" value={postage} placeholder={c.domestic ? 'domestic default' : 'international default'} onChange={(e) => setPostage(e.target.value.replace(/[^\d.]/g, ''))} style={{ flex: 1 }} /></label>
      )}
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        {!c.sentAt && c.queuedAt && <button className="ss-btn ss-btn-primary" type="button" onClick={() => act(qslApi.update(c.id, { sent: cents !== undefined ? { postageCents: cents } : {} }))}>Mark mailed</button>}
        {c.sentAt && !c.rcvdAt && <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { sent: false }))}>Not mailed yet</button>}
        {!c.rcvdAt ? <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { rcvd: {} }))}>Their card arrived</button>
          : <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { rcvd: false }))}>Not received</button>}
        {c.queuedAt && !c.sentAt && <button className="ss-btn" type="button" onClick={() => act(qslApi.update(c.id, { skip: true }))}>Not sending</button>}
        {!c.queuedAt && !c.sentAt && <button className="ss-btn" type="button" onClick={() => act(qslApi.queue({ qsoId: c.qsoId }))}>Send a reply</button>}
        <button className="ss-btn" type="button" onClick={() => void (async () => { if (await confirmAsk({ title: `Forget the card record for ${c.qso.call}?`, body: 'The QSO stays in the log.', action: 'Forget', danger: true })) void act(qslApi.drop(c.id)); })()}>Forget</button>
      </div>
      {err && <div role="status" style={{ fontSize: 12, color: 'var(--warn-ink)' }}>{err}</div>}
    </section>
  );
}

function ScanInbox({ onChange }: { onChange: () => void }) {
  const scans = useLoad(() => qslApi.scans(), []);
  const [calls, setCalls] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState('');
  const file = useRef<HTMLInputElement>(null);
  async function upload(files: FileList | null) {
    if (!files?.length) return;
    for (const [i, f] of [...files].entries()) {
      setBusy(`Uploading ${i + 1} of ${files.length}`);
      try { await qslApi.addScan(await shrinkImage(f), ''); } catch (e) { setBusy(`${f.name}: ${(e as Error).message}`); return; }
    }
    setBusy(''); scans.reload(); onChange();
    if (file.current) file.current.value = '';
  }
  async function setCall(id: number) {
    const call = (calls[id] ?? '').trim();
    if (call) await qslApi.setScanCall(id, call).catch(() => {});
    scans.reload();
  }
  return (
    <section className="ss-panel" aria-label="Scan inbox" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><h2>Card scans</h2>{scans.data && scans.data.length > 0 && <span className="ss-tag ss-warn">{scans.data.length} to match</span>}<div style={{ flex: 1 }} />
        <button className="ss-btn" type="button" onClick={() => file.current?.click()}>Add scans</button>
        <input ref={file} type="file" accept="image/*" multiple hidden onChange={(e) => void upload(e.target.files)} aria-label="Card images" /></div>
      {busy && <div role="status" style={{ fontSize: 12, color: 'var(--muted)' }}>{busy}</div>}
      {scans.error ? <Failed error={scans.error} retry={scans.reload} /> : !scans.data ? <Loading /> : scans.data.length === 0 ? (
        <div style={{ fontSize: 13, color: 'var(--muted)' }}>Photograph or scan received cards and add them here, then match each to its QSO.</div>
      ) : scans.data.map((s) => (
        <div key={s.id} style={{ display: 'flex', gap: 12, paddingTop: 10, borderTop: '1px solid var(--line)', alignItems: 'flex-start' }}>
          <a href={qslApi.scanUrl(s.id)} target="_blank" rel="noreferrer" style={{ flex: 'none' }}><img src={qslApi.scanUrl(s.id)} alt="Card scan" style={{ width: 84, height: 56, objectFit: 'cover', borderRadius: 5, border: '1px solid var(--line)' }} /></a>
          <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 6 }}>
            {s.call ? <span style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13 }}><CallLink call={s.call} style={{ color: 'var(--ink)' }} />
              <button type="button" title="Change the call" onClick={() => void qslApi.setScanCall(s.id, '').then(scans.reload)} style={{ fontSize: 12, border: 0, background: 'none', padding: 0, cursor: 'pointer', color: 'var(--accent-ink)' }}>Change</button></span> : (
              <form onSubmit={(e) => { e.preventDefault(); void setCall(s.id); }} style={{ display: 'flex', gap: 6 }}>
                <input className="ss-input m" placeholder="Call on the card" aria-label="Call on the card" value={calls[s.id] ?? ''} onChange={(e) => setCalls({ ...calls, [s.id]: e.target.value.toUpperCase() })} style={{ flex: 1, height: 30 }} />
                <button className="ss-btn" type="submit" style={{ height: 30 }}>Find</button>
              </form>
            )}
            {s.call && (s.candidates.length === 0 ? <span style={{ fontSize: 12, color: 'var(--muted)' }}>No QSO with {s.call} in the log.</span> : s.candidates.map((q) => (
              <button key={q.qsoId} className="ss-btn" type="button" style={{ height: 28, fontSize: 12, justifyContent: 'flex-start' }} onClick={() => void qslApi.match(s.id, q.qsoId).then(() => { scans.reload(); onChange(); })}>
                Match {q.ts.slice(0, 10)} · {band(q.band)} {q.mode}
              </button>
            )))}
          </div>
          <button className="ss-btn" type="button" aria-label="Delete scan" style={{ height: 28, fontSize: 12 }} onClick={() => void qslApi.dropScan(s.id).then(scans.reload)}>Delete</button>
        </div>
      ))}
    </section>
  );
}

function Paper() {
  const narrow = useNarrow();
  const [tab, setTab] = useState<Tab>('send');
  const sum = useLoad(() => qslApi.summary(), []);
  const cards = useLoad(() => qslApi.cards(tab), [tab]);
  const sug = useLoad(() => qslApi.suggest(), []);
  const [pick, setPick] = useState<number | null>(null);
  const [sel, setSel] = useState<Set<number>>(new Set());
  const [msg, setMsg] = useState('');
  const [setup, setSetup] = useState(false);
  const reload = () => { sum.reload(); cards.reload(); sug.reload(); };
  useEffect(() => { setSel(new Set()); setPick(null); }, [tab]);
  const list = cards.data ?? [];
  const cur = list.find((c) => c.id === pick) ?? list[0];
  const s = sum.data;
  const tabs: { value: Tab; label: string }[] = [
    { value: 'send', label: `To send${s ? ` · ${s.toSend}` : ''}` }, { value: 'await', label: `Awaiting${s ? ` · ${s.awaiting}` : ''}` },
    { value: 'recv', label: `Received${s ? ` · ${s.received}` : ''}` },
  ];
  const chosen = sel.size ? [...sel] : list.map((c) => c.id);
  async function mailed() {
    if (!chosen.length) return;
    if (!(await confirmAsk({ title: `Mark ${chosen.length} card${chosen.length === 1 ? '' : 's'} as mailed today?`, body: 'With the default postage.', action: 'Mark mailed' }))) return;
    const r = await qslApi.markSent(chosen);
    setMsg(`${r.sent} card${r.sent === 1 ? '' : 's'} marked mailed${r.postageCents ? `, ${dollars(r.postageCents)} postage` : ''}.`);
    setSel(new Set()); reload();
  }
  const cols = tab === 'send' ? ['Why', 'Entity'] : tab === 'await' ? ['Sent', 'Waiting'] : ['Arrived', 'Scan'];

  return (
    <>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <Seg label="Queue" value={tab} options={tabs} onChange={setTab} />
        <div style={{ flex: 1 }} />
        {tab === 'send' && list.length > 0 && <>
          <a className="ss-btn" href={qslApi.labelsUrl(chosen, 'qso')} target="_blank" rel="noreferrer">Print QSO labels</a>
          <a className="ss-btn" href={qslApi.labelsUrl(chosen.filter((id) => list.find((c) => c.id === id)?.route !== 'bureau'), 'address')} target="_blank" rel="noreferrer">Print address labels</a>
          <button className="ss-btn" type="button" onClick={() => void mailed()}>{sel.size ? `Mark ${sel.size} mailed` : 'Mark all mailed'}</button>
        </>}
        <button className="ss-btn" type="button" onClick={() => setSetup(!setup)} aria-expanded={setup}>Postage and return address</button>
      </div>
      {s && (s.postageAll > 0 || s.toSend > 0) && <div style={{ fontSize: 13, color: 'var(--muted)' }}>{[s.toSend > 0 && `${s.toSendDirect} to send direct, ${s.toSend - s.toSendDirect} through the bureau`, `Postage ${dollars(s.postageYear)} in ${s.year}, ${dollars(s.postageAll)} in all`].filter(Boolean).join('. ')}.</div>}
      {msg && <div role="status" style={{ fontSize: 13, color: 'var(--ink-2)' }}>{msg}</div>}
      {setup && s && <Setup s={s.settings} onSaved={sum.reload} />}

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <div style={{ flex: '1 1 600px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          <section className="ss-panel" aria-label={tabs.find((t) => t.value === tab)!.label} style={{ overflow: 'hidden' }}>
            {cards.error ? <Failed error={cards.error} retry={cards.reload} /> : !cards.data ? <Loading /> : list.length === 0 ? (
              <div className="ss-empty">{tab === 'send' ? 'No cards queued. Queue one from a QSO, or from the suggestions below.' : tab === 'await' ? 'No cards out waiting for a reply.' : 'No cards received yet.'}</div>
            ) : (
              <div style={{ overflowX: 'auto' }}><table className="ss-table">
                <thead><tr>{tab === 'send' && <th style={{ width: 28 }}><input type="checkbox" aria-label="Select all" checked={sel.size === list.length} onChange={(e) => setSel(e.target.checked ? new Set(list.map((c) => c.id)) : new Set())} /></th>}<th>Call</th><th>QSO</th><th>Route</th>{cols.map((c) => <th key={c}>{c}</th>)}</tr></thead>
                <tbody>
                  {list.map((c) => (
                    <tr key={c.id} className="click" style={{ background: cur?.id === c.id ? 'var(--accent-soft)' : undefined }} onClick={() => setPick(c.id)} aria-selected={cur?.id === c.id}>
                      {tab === 'send' && <td onClick={(e) => e.stopPropagation()}><input type="checkbox" aria-label={`Select ${c.qso.call}`} checked={sel.has(c.id)} onChange={(e) => { const n = new Set(sel); if (e.target.checked) n.add(c.id); else n.delete(c.id); setSel(n); }} /></td>}
                      <td><CallLink call={c.qso.call} style={{ color: 'var(--ink)' }} /></td>
                      <td style={{ color: 'var(--ink-2)' }}>{qsoLine(c)}</td>
                      <td><span className={c.route === 'bureau' ? 'ss-tag' : 'ss-tag ss-info'}>{ROUTE[c.route]}{c.via ? ` · ${c.via}` : ''}</span></td>
                      {tab === 'send' && <><td style={{ color: 'var(--muted)' }}>{c.reason || '·'}</td><td>{title(c.entity ?? '')}{!c.lotwConfirmed && <span className="ss-tag ss-warn" style={{ marginLeft: 6 }}>Needed</span>}</td></>}
                      {tab === 'await' && <><td className="m">{c.sentAt?.slice(0, 10)}</td><td>{c.waitingDays !== null && <span className={c.waitingDays > 180 ? 'ss-tag ss-warn' : 'ss-tag'}>{c.waitingDays} days</span>}</td></>}
                      {tab === 'recv' && <><td className="m">{c.rcvdAt?.slice(0, 10)}</td><td>{c.scans.length ? <span className="ss-tag ss-good">Scanned</span> : <span className="ss-tag">No scan</span>}</td></>}
                    </tr>
                  ))}
                </tbody>
              </table></div>
            )}
          </section>

          <section className="ss-panel" aria-label="Worth a card" style={{ overflow: 'hidden' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px', flexWrap: 'wrap' }}><h2>Worth a card</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Entities worked but not confirmed on LoTW or by a card</span></div>
            {sug.error ? <Failed error={sug.error} retry={sug.reload} /> : !sug.data ? <Loading /> : sug.data.length === 0 ? <div className="ss-empty">Every entity worked is confirmed or already has a card on the way.</div> : (
              <div style={{ overflowX: 'auto' }}><table className="ss-table">
                <thead><tr><th>Entity</th><th>Call</th><th>Latest QSO</th>{!narrow && <th>QSOs</th>}<th>How</th><th></th></tr></thead>
                <tbody>
                  {sug.data.slice(0, 12).map((x) => (
                    <tr key={x.qsoId}>
                      <td style={{ whiteSpace: narrow ? 'normal' : undefined }}>{title(x.entity ?? '')}{(x as { fromCall?: boolean }).fromCall && <span className="ss-tag" style={{ marginLeft: 6 }} title="No QSO with this entity carries a DXCC field: it comes from the callsign prefix. Check the QSO before you send a card.">From the call</span>}</td>
                      <td><CallLink call={x.call} style={{ color: 'var(--ink)' }} /></td>
                      <td style={{ color: 'var(--ink-2)' }}><Link to={`/qso/${x.qsoId}`} style={{ color: 'inherit', textDecoration: 'none' }}>{narrow ? `${band(x.band)} ${x.mode}` : `${date(x.ts)} · ${band(x.band)} ${x.mode}`}</Link></td>
                      {!narrow && <td className="m">{x.qsos}</td>}
                      <td><div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', alignItems: 'center' }}>
                        {x.advice.paper === false ? <span className="ss-tag ss-warn" title="QRZ says this station does not return paper cards">No paper cards</span>
                          : <span className={x.route === 'bureau' ? 'ss-tag' : 'ss-tag ss-info'}>{ROUTE[x.route]}{x.via && !narrow ? ` · ${x.via}` : ''}</span>}
                        {x.via && narrow && x.advice.paper !== false && <span className="m" style={{ fontSize: 11, color: 'var(--ink-2)' }}>via {x.via}</span>}
                        <Alternatives a={x.advice} />
                      </div></td>
                      <td><button className="ss-btn" type="button" style={{ height: 26, fontSize: 12, padding: narrow ? '0 8px' : undefined }} onClick={() => void (async () => {
                        const why = [x.advice.paper === false ? `${x.call} says on QRZ that they do not return paper cards.` : '', (x as { fromCall?: boolean }).fromCall ? 'The entity comes from the callsign only.' : ''].filter(Boolean).join(' ');
                        if (why && !(await confirmAsk({ title: 'Queue a card anyway?', body: why, action: 'Queue a card' }))) return;
                        void qslApi.queue({ qsoId: x.qsoId, reason: x.reason, route: x.route, via: x.via }).then(reload);
                      })()}>{narrow ? 'Queue' : 'Queue a card'}</button></td>
                    </tr>
                  ))}
                </tbody>
              </table></div>
            )}
          </section>
        </div>

        <div style={{ flex: '1 1 300px', maxWidth: '100%', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
          {cur && <CardDetail c={cur} onChange={reload} />}
          <ScanInbox onChange={reload} />
        </div>
      </div>
    </>
  );
}

function Setup({ s, onSaved }: { s: { returnAddress: string; postageUs: number; postageIntl: number }; onSaved: () => void }) {
  const [ret, setRet] = useState(s.returnAddress);
  const [us, setUs] = useState((s.postageUs / 100).toFixed(2));
  const [intl, setIntl] = useState((s.postageIntl / 100).toFixed(2));
  const [note, setNote] = useState('');
  async function save(e: React.FormEvent) {
    e.preventDefault();
    try { await qslApi.settings({ returnAddress: ret, postageUs: Math.round(Number(us) * 100), postageIntl: Math.round(Number(intl) * 100) }); setNote('Saved.'); onSaved(); } catch (x) { setNote((x as Error).message); }
  }
  return (
    <form className="ss-panel" aria-label="Postage and return address" onSubmit={save} style={{ padding: '14px 16px', display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'flex-end' }}>
      <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">Domestic stamp $</span><input className="ss-input m" value={us} onChange={(e) => setUs(e.target.value)} style={{ width: 110 }} /></label>
      <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}><span className="ss-label">International $</span><input className="ss-input m" value={intl} onChange={(e) => setIntl(e.target.value)} style={{ width: 110 }} /></label>
      <label style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: '1 1 280px' }}><span className="ss-label">Return address (for address labels)</span><textarea className="ss-input" rows={3} value={ret} onChange={(e) => setRet(e.target.value)} style={{ height: 'auto', padding: 8 }} /></label>
      <button className="ss-btn ss-btn-primary" type="submit">Save</button>
      {note && <span role="status" style={{ fontSize: 12, color: 'var(--muted)' }}>{note}</span>}
    </form>
  );
}

export default function Qsl() {
  const [view, setView] = useQueryState('view', 'cards');
  const lotw = view === 'lotw';
  return (
    <>
      <div>
        <a className="ss-btn ss-btn-primary" href="/next/qsl">Open the new QSL cards page</a>
      </div>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>QSL Cards</h1>
        <Seg label="Section" large value={lotw ? 'lotw' : 'cards'} options={[{ value: 'cards', label: 'Paper cards' }, { value: 'lotw', label: 'LoTW confirmations' }]} onChange={setView} />
      </header>
      {lotw ? <Lotw /> : <Paper />}
    </>
  );
}

function Lotw() {
  const { stations, status } = useApp();
  const { go } = useRouter();
  const [old, setOld] = useQueryState('archive', '');
  const [page, setPage] = useState(0);
  useEffect(() => setPage(0), [old]);
  const list = useLoad(() => api.qsos({ confirmed: true, sort: 'qsl', limit: PAGE, offset: page * PAGE, ...(old ? {} : { archive: false }) }), [page, old]);
  const stName = (id: string) => stations.find((s) => s.id === id);
  // The live stations' counts; an archived profile's are its own and never added in
  const per = status?.stations ?? [];
  const live = per.filter((s) => !stName(s.station)?.archive), gone = per.filter((s) => stName(s.station)?.archive);
  const confirmed = live.reduce((a, s) => a + s.confirmed, 0);
  const awaiting = live.reduce((a, s) => a + Math.max(0, s.in_lotw + s.uploaded - s.confirmed), 0);
  const wide2 = !useNarrow();
  const rows = list.data?.rows ?? [];

  return (
    <>
      <div style={{ display: 'flex', gap: '4px 14px', flexWrap: 'wrap', alignItems: 'center', fontSize: 14 }}>
        {status && <span><span className="m" style={{ fontWeight: 600 }}>{n(confirmed)}</span> confirmed, <span className="m" style={{ fontWeight: 600 }}>{n(awaiting)}</span> waiting for the other station to upload.</span>}
        {gone.length > 0 && <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13, color: 'var(--muted)' }}><input type="checkbox" checked={!!old} onChange={(e) => setOld(e.target.checked ? '1' : '')} />List archived stations too ({gone.map((s) => `${stName(s.station)?.grid ?? s.name} ${n(s.confirmed)}`).join(', ')})</label>}
      </div>

      <section className="ss-panel" aria-label="LoTW confirmations" style={{ overflow: 'hidden' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '14px 16px 6px', flexWrap: 'wrap' }}>
          <h2>LoTW confirmations</h2><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>Newest confirmation first</span>
        </div>
        {list.error ? <Failed error={list.error} retry={list.reload} /> : !list.data ? <Loading /> : rows.length === 0 ? (
          <div className="ss-empty">No LoTW confirmations yet.</div>
        ) : (
          <div style={{ overflowX: 'auto' }}>
            <table className="ss-table">
              <thead><tr><th>Confirmed</th><th>Call</th>{!wide2 ? <th>Band</th> : <><th>QSO date</th><th>Band</th><th>Mode</th><th>Entity</th><th>Station</th></>}</tr></thead>
              <tbody>
                {rows.map((r) => {
                  const st = stName(r.station);
                  return (
                    <tr key={r.id} className="click" onClick={() => go(`/qso/${r.id}`)}>
                      <td className="m">{adifDate(r.lotw.confirmedOn)}</td>
                      <td><CallLink call={r.call} style={{ color: 'var(--ink)' }} /></td>
                      {!wide2 ? <td style={{ whiteSpace: 'nowrap' }}>{band(r.band)} {mode(r)}</td> : <>
                      <td className="m" style={{ color: 'var(--ink-2)' }}>{date(r.time)}</td>
                      <td>{band(r.band)}</td><td>{mode(r)}</td>
                      <td style={{ color: 'var(--ink-2)' }}>{title(r.fields.COUNTRY)}{r.fields.STATE ? ` · ${r.fields.STATE}` : ''}</td>
                      <td><span className={st?.archive ? 'ss-tag' : 'ss-tag ss-info'}>{st ? `${st.grid}${st.archive ? ' · archive' : ''}` : r.station}</span></td></>}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {list.data && list.data.total > 0 && (
          <div style={{ display: 'flex', alignItems: 'center', padding: '10px 14px', fontSize: 12, color: 'var(--muted)', gap: 10, flexWrap: 'wrap' }}>
            <span>Showing {n(page * PAGE + 1)}–{n(Math.min((page + 1) * PAGE, list.data.total))} of {n(list.data.total)}</span>
            <div style={{ flex: 1 }} />
            <button className="ss-btn" style={{ height: 28 }} disabled={page === 0} onClick={() => setPage(page - 1)}>Previous</button>
            <button className="ss-btn" style={{ height: 28 }} disabled={(page + 1) * PAGE >= list.data.total} onClick={() => setPage(page + 1)}>Next</button>
          </div>
        )}
      </section>

    </>
  );
}
