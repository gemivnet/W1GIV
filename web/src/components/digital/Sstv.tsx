// The SSTV tab of the Digital page: Switch to SSTV (WSJT-X held, the band's SSTV frequency in USB data), the picture
// coming in, received and sent pictures with Reply and Log, a card over a photo to send, and listening to the ISS.
// Nothing changes on the radio until a button here is pressed; a picture goes out only on Send.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../../api';
import { liveStation, useApp } from '../../app';
import { confirmAsk, Seg } from '../ui';
import { useToasts } from '../Toasts';
import { cardLines, imageUrl, photoUrl, replyMode, sstvApi, type SstvImage, type SstvPhoto, type SstvState } from '../../api/sstv';

type Kind = 'cq' | 'reply' | '73' | 'photo';
const mhz = (hz: number) => (hz / 1e6).toFixed(3);
const SM = { height: 26, padding: '0 9px', fontSize: 12 } as const;
const hhmm = (iso: string) => new Date(iso).toISOString().slice(11, 16);
const errText = (e: unknown) => (e instanceof TypeError ? 'Could not reach the server, so nothing was sent.' : (e as Error).message);

/** The SSTV state, every 2 s while the page is visible (1 s while a picture comes in or goes out). */
export function useSstv(): [SstvState | null, () => void] {
  const [s, setS] = useState<SstvState | null>(null);
  const load = useCallback(() => { sstvApi.state().then(setS, () => {}); }, []);
  const busy = !!s?.live || s?.send?.state === 'playing' || s?.send?.state === 'queued';
  useEffect(() => {
    load();
    const t = setInterval(() => { if (document.visibilityState === 'visible') load(); }, busy ? 1000 : 2000);
    return () => clearInterval(t);
  }, [load, busy]);
  return [s, load];
}

/** On the FT8 tab: SSTV is on, so WSJT-X is held. */
export function SstvOnBanner({ onOpen }: { onOpen: () => void }) {
  const [s] = useSstv();
  if (!s?.on) return null;
  return (
    <section className="ss-panel" role="status" aria-label="SSTV is on" style={{ padding: '10px 14px', display: 'flex', alignItems: 'center', gap: 10, fontSize: 13 }}>
      <span><b>SSTV is on</b> ({s.on.band.toLowerCase()}, {mhz(s.on.freq)} MHz): WSJT-X will not transmit until you go back to FT8.</span>
      <div style={{ flex: 1 }} />
      <button type="button" className="ss-btn" onClick={onOpen}>Open SSTV</button>
    </section>
  );
}

export function SstvTab({ narrow }: { narrow: boolean }) {
  const [s, reload] = useSstv();
  const toasts = useToasts();
  const { stations } = useApp();
  const me = liveStation(stations);
  const my = { call: me?.callsign ?? '', grid: me?.grid ?? '' };
  const [busy, setBusy] = useState('');
  const run = async (what: string, p: () => Promise<unknown>, ok?: string) => {
    setBusy(what);
    try { await p(); if (ok) toasts.push(ok, 'ok'); } catch (e) { toasts.push(errText(e), 'warn'); } finally { setBusy(''); reload(); }
  };

  // the gallery, reloaded when a picture lands or one is sent
  const [dir, setDir] = useState<'all' | 'rx' | 'tx'>('all');
  const [images, setImages] = useState<SstvImage[]>([]);
  const loadImages = useCallback(() => { sstvApi.images(dir === 'all' ? undefined : dir).then(setImages, () => {}); }, [dir]);
  useEffect(loadImages, [loadImages, s?.last, s?.send?.state]);

  // the card being made
  const [kind, setKind] = useState<Kind>('cq');
  const [to, setTo] = useState('');
  const [rst, setRst] = useState('595');
  const [mode, setMode] = useState('S1');
  const [photo, setPhoto] = useState<number | null>(null);
  const [lines, setLines] = useState<[string, string, string]>(['', '', '']);
  useEffect(() => { setLines(cardLines(kind, my, to, rst)); }, [kind, to, rst, my.call, my.grid]); // eslint-disable-line react-hooks/exhaustive-deps

  const replyTo = (im: SstvImage) => {
    setKind('reply'); setTo(im.call ?? ''); setMode(replyMode(im.mode, s?.modes ?? []));
    document.getElementById('sstv-card')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  };

  if (!s) return <section className="ss-panel" style={{ padding: 16, fontSize: 13 }}>Loading SSTV.</section>;
  const sending = s.send && (s.send.state === 'queued' || s.send.state === 'playing') ? s.send : null;
  const issBusy = s.iss.track && (s.iss.track.status === 'waiting' || s.iss.track.status === 'tracking');

  return (
    <div className="dg-cols">
      <div className="dg-main" style={{ gap: 16 }}>
        <SwitchCard s={s} busy={busy} run={run} />
        <LiveCard s={s} />
        <section className="ss-panel" aria-label="Pictures" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <h2 style={{ margin: 0 }}>Pictures</h2>
            <div style={{ flex: 1 }} />
            <Seg label="Which pictures" value={dir} options={[{ value: 'all', label: 'All' }, { value: 'rx', label: 'Received' }, { value: 'tx', label: 'Sent' }]} onChange={setDir} />
          </div>
          {images.length === 0 ? <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)' }}>No pictures yet. They appear here as they come in, and every one is kept.</p>
            : <div style={{ display: 'grid', gridTemplateColumns: `repeat(auto-fill, minmax(${narrow ? 150 : 220}px, 1fr))`, gap: 12 }}>
              {images.map((im) => <Thumb key={im.id} im={im} my={my} onReply={() => replyTo(im)} onLogged={loadImages} />)}
            </div>}
        </section>
      </div>
      <div className="dg-side">
        <CardMaker s={s} my={my} kind={kind} setKind={setKind} to={to} setTo={setTo} rst={rst} setRst={setRst} mode={mode} setMode={setMode}
          photo={photo} setPhoto={setPhoto} lines={lines} setLines={setLines} sending={sending} busy={busy} run={run} />
        <IssCard s={s} busy={busy} run={run} issBusy={!!issBusy} />
      </div>
    </div>
  );
}

type Run = (what: string, p: () => Promise<unknown>, ok?: string) => Promise<void>;

function SwitchCard({ s, busy, run }: { s: SstvState; busy: string; run: Run }) {
  const [band, setBand] = useState<string>(() => s.rig?.band && s.bands.some((b) => b.band === s.rig!.band) ? s.rig.band : '20M');
  const pick = s.bands.find((b) => b.band === band);
  const st = s.station;
  return (
    <section className="ss-panel" aria-label="SSTV" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0 }}>SSTV</h2>
        <span className={s.on ? 'ss-tag ss-good' : 'ss-tag'}>{s.on ? `On, ${s.on.band.toLowerCase()} ${mhz(s.on.freq)} MHz` : 'Off: the radio is with WSJT-X'}</span>
        <span className={st.online ? (s.listening && !st.audio ? 'ss-tag ss-warn' : 'ss-tag') : 'ss-tag ss-warn'}>
          {!st.online ? 'Station app not connected' : s.listening ? (st.audio ? 'Hearing the radio' : 'No receive audio yet') : 'Station app connected'}
        </span>
        {s.rig && <span className="ss-tag">Radio: {mhz(s.rig.freq)} MHz {s.rig.mode ?? ''}</span>}
      </div>
      {st.error && <p role="alert" style={{ margin: 0, fontSize: 13, color: 'var(--bad-ink)' }}>Station app: {st.error}</p>}
      {s.notice && <p role="alert" style={{ margin: 0, fontSize: 13, color: 'var(--bad-ink)' }}>{s.notice}</p>}
      {s.on ? (
        <>
          <p style={{ margin: 0, fontSize: 13 }}>Listening on {mhz(s.on.freq)} MHz USB. WSJT-X is held: it will not transmit until you go back.
            {s.on.back ? ` Back to FT8 returns the radio to ${mhz(s.on.back.freq)} MHz ${s.on.back.mode}.` : ''}</p>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
            <span style={{ fontSize: 13 }}>Another band:</span>
            {s.bands.map((b) => <button key={b.band} type="button" className={b.band === s.on!.band ? 'ss-btn ss-btn-primary' : 'ss-btn'} disabled={!!busy || b.band === s.on!.band}
              title={b.refused ?? `${mhz(b.freq)} MHz`} onClick={() => void run('band', () => sstvApi.on(b.band), `SSTV on ${b.band.toLowerCase()}, ${mhz(b.freq)} MHz.`)}>{b.band.toLowerCase()}</button>)}
            <div style={{ flex: 1 }} />
            <button type="button" className="ss-btn" disabled={!!busy} onClick={() => void run('off', () => sstvApi.off(), 'Back to FT8: the radio and WSJT-X are as they were.')}>Back to FT8</button>
          </div>
        </>
      ) : (
        <>
          <p style={{ margin: 0, fontSize: 13 }}>Switching stops WSJT-X from transmitting and tunes the band's SSTV frequency in USB data. Back to FT8 puts everything back.</p>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
            <Seg label="SSTV band" value={band} options={s.bands.map((b) => ({ value: b.band, label: `${b.band.toLowerCase()} ${mhz(b.freq)}` }))} onChange={setBand} />
            <button type="button" className="ss-btn ss-btn-primary" disabled={!!busy || !!s.held} onClick={() => void run('on', () => sstvApi.on(band), `SSTV on ${band.toLowerCase()}. WSJT-X is held.`)}>Switch to SSTV</button>
          </div>
          {s.held && <p style={{ margin: 0, fontSize: 13 }}>The radio is busy with {s.held}.</p>}
          {pick?.refused && <p style={{ margin: 0, fontSize: 13, color: 'var(--warn-ink)' }}>Receive only on {mhz(pick.freq)} MHz: {pick.refused}.</p>}
        </>
      )}
    </section>
  );
}

function LiveCard({ s }: { s: SstvState }) {
  const p = s.live;
  if (!s.listening && !p) return null;
  return (
    <section className="ss-panel" aria-label="Coming in" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
        <h2 style={{ margin: 0 }}>Coming in</h2>
        {p && <span className="ss-tag ss-info">{p.name}, line {p.lines} of {p.height}{Math.abs(p.shift) >= 20 ? `, ${p.shift > 0 ? '+' : ''}${p.shift} Hz off` : ''}</span>}
      </div>
      {p ? <img src={`/api/sstv/live.png?l=${p.lines}`} alt={`${p.name} picture coming in`} width={p.width} height={p.height}
        style={{ width: '100%', maxWidth: 640, height: 'auto', imageRendering: 'pixelated', background: '#111', borderRadius: 6 }} />
        : <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)' }}>Waiting for a picture. Each one starts with its mode's VIS header; partial pictures are kept too.</p>}
    </section>
  );
}

function Thumb({ im, my, onReply, onLogged }: { im: SstvImage; my: { call: string }; onReply: () => void; onLogged: () => void }) {
  const toasts = useToasts();
  const [logging, setLogging] = useState(false);
  const [call, setCall] = useState(im.call ?? '');
  const [sent, setSent] = useState('595');
  const [rcvd, setRcvd] = useState('595');
  const log = async () => {
    try {
      const r = await api.addEntry({ call: call.trim().toUpperCase(), when: im.at.slice(0, 19), mode: 'SSTV', ...(im.freq ? { freq: (im.freq / 1e6).toFixed(6) } : { band: '' }), rstSent: sent, rstRcvd: rcvd, comment: `SSTV ${im.name}` });
      await sstvApi.linkQso(im.id, r.id);
      toasts.push(`Logged ${r.qso.call}, ${r.qso.band.toLowerCase()} SSTV.`, 'ok');
      setLogging(false); onLogged();
    } catch (e) { toasts.push(errText(e), 'warn'); }
  };
  const who = im.dir === 'rx' ? im.call ?? 'Call not sent' : im.to ? `To ${im.to}` : 'Sent';
  return (
    <figure style={{ margin: 0, display: 'flex', flexDirection: 'column', gap: 4 }}>
      <a href={imageUrl(im.id)} target="_blank" rel="noreferrer"><img src={imageUrl(im.id)} alt={`${im.name} ${im.dir === 'rx' ? 'received' : 'sent'} ${hhmm(im.at)} UTC`} loading="lazy"
        style={{ width: '100%', aspectRatio: `${im.width} / ${im.height}`, objectFit: 'contain', objectPosition: 'top', background: '#111', borderRadius: 6 }} /></a>
      <figcaption style={{ fontSize: 12, display: 'flex', flexDirection: 'column', gap: 4 }}>
        <span><b>{who}</b> · {im.name} · {hhmm(im.at)} UTC{im.freq ? ` · ${mhz(im.freq)}` : ''}</span>
        <span style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
          {im.partial && <span className="ss-tag ss-warn">Partial, {im.lines} lines</span>}
          {im.dir === 'tx' && im.state && im.state !== 'done' && <span className={im.state === 'error' ? 'ss-tag ss-bad' : 'ss-tag ss-warn'}>{im.state === 'stopped' ? 'Stopped' : im.state === 'error' ? 'Did not go out' : im.state}</span>}
          {im.qsoId ? <a className="ss-tag ss-good" href={`/qso/${im.qsoId}`}>Logged</a> : im.dir === 'rx' && !logging && <button type="button" className="ss-btn" style={SM} onClick={() => setLogging(true)}>Log</button>}
          {im.dir === 'rx' && <button type="button" className="ss-btn" style={SM} onClick={onReply}>Reply</button>}
        </span>
        {logging && <span style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
          <input className="ss-input" aria-label="Their call" placeholder="Call" value={call} onChange={(e) => setCall(e.target.value)} style={{ width: 90, height: 28 }} />
          <input className="ss-input" aria-label="Report sent" title="Report sent" value={sent} onChange={(e) => setSent(e.target.value)} style={{ width: 52, height: 28 }} />
          <input className="ss-input" aria-label="Report received" title="Report received" value={rcvd} onChange={(e) => setRcvd(e.target.value)} style={{ width: 52, height: 28 }} />
          <button type="button" className="ss-btn ss-btn-primary" style={SM} disabled={!/^[A-Z0-9/]{3,}$/i.test(call.trim()) || call.trim().toUpperCase() === my.call} onClick={() => void log()}>Log</button>
          <button type="button" className="ss-btn" style={SM} onClick={() => setLogging(false)}>Cancel</button>
        </span>}
      </figcaption>
    </figure>
  );
}

function CardMaker(p: {
  s: SstvState; my: { call: string; grid: string }; kind: Kind; setKind: (k: Kind) => void; to: string; setTo: (v: string) => void; rst: string; setRst: (v: string) => void;
  mode: string; setMode: (v: string) => void; photo: number | null; setPhoto: (v: number | null) => void; lines: [string, string, string]; setLines: (l: [string, string, string]) => void;
  sending: SstvState['send']; busy: string; run: Run;
}) {
  const { s, kind, mode, photo, lines, sending } = p;
  const toasts = useToasts();
  const m = s.modes.find((x) => x.id === mode) ?? s.modes.find((x) => x.id === 'S1')!;
  const canvas = useRef<HTMLCanvasElement>(null);
  const [photos, setPhotos] = useState<SstvPhoto[]>([]);
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  const loadPhotos = useCallback(() => { sstvApi.photos().then(setPhotos, () => {}); }, []);
  useEffect(loadPhotos, [loadPhotos]);
  useEffect(() => {
    if (photo === null) { setImg(null); return; }
    const i = new Image(); i.onload = () => setImg(i); i.src = photoUrl(photo);
  }, [photo]);
  useEffect(() => { draw(canvas.current, m.width, m.height, img, lines); }, [m.width, m.height, img, lines]);

  const upload = async (f: File | undefined) => {
    if (!f) return;
    try { const r = await sstvApi.addPhoto(f); loadPhotos(); p.setPhoto(r.id); } catch (e) { toasts.push(errText(e), 'warn'); }
  };
  const send = async () => {
    const c = canvas.current;
    if (!c || !s.on) return;
    const freq = s.rig?.freq ?? s.on.freq;
    const ok = await confirmAsk({
      title: `Send this ${m.name} picture?`, action: 'Send',
      body: `It keys the radio on ${mhz(freq)} MHz for about ${m.seconds + 3} seconds, at the power the radio is set to, the same as FT8. Stop or Halt ends it at once.`,
    });
    if (!ok) return;
    const d = c.getContext('2d')!.getImageData(0, 0, m.width, m.height).data;
    const rgb = new Uint8Array(m.width * m.height * 3);
    for (let i = 0, j = 0; i < d.length; i += 4) { rgb[j++] = d[i]!; rgb[j++] = d[i + 1]!; rgb[j++] = d[i + 2]!; }
    let bin = ''; for (let i = 0; i < rgb.length; i += 0x8000) bin += String.fromCharCode(...rgb.subarray(i, i + 0x8000));
    await p.run('send', () => sstvApi.send({ mode: m.id, width: m.width, height: m.height, rgb: btoa(bin), kind, ...(p.to.trim() ? { to: p.to.trim() } : {}) }), `Sending ${m.name}.`);
  };
  const refused = s.rig?.refused ?? null;
  const why = !s.on ? 'Switch to SSTV first.' : !s.station.online ? 'The station app is not connected.' : !s.station.canPlay ? 'The station app updates itself to send SSTV once the station is idle.' : refused ? `Not here: ${refused}.` : null;

  return (
    <section id="sstv-card" className="ss-panel" aria-label="Send a picture" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <h2 style={{ margin: 0 }}>Send a picture</h2>
      <Seg label="Card" value={kind} options={[{ value: 'cq', label: 'CQ' }, { value: 'reply', label: 'Reply' }, { value: '73', label: '73' }, { value: 'photo', label: 'Photo' }]} onChange={p.setKind} />
      <canvas ref={canvas} width={m.width} height={m.height} aria-label="The picture to send" style={{ width: '100%', height: 'auto', borderRadius: 6, background: '#111' }} />
      {(kind === 'reply' || kind === '73') && <label style={{ display: 'flex', gap: 8, alignItems: 'center', fontSize: 13 }}>To <input className="ss-input" value={p.to} onChange={(e) => p.setTo(e.target.value)} placeholder="Their call" style={{ width: 110 }} />
        {kind === 'reply' && <>Report <input className="ss-input" value={p.rst} onChange={(e) => p.setRst(e.target.value)} style={{ width: 60 }} /></>}</label>}
      {lines.map((l, i) => <input key={i} className="ss-input" aria-label={`Line ${i + 1}`} value={l} placeholder={`Line ${i + 1}`} onChange={(e) => { const n = [...lines] as [string, string, string]; n[i] = e.target.value; p.setLines(n); }} />)}
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
        <button type="button" className={photo === null ? 'ss-btn ss-btn-primary' : 'ss-btn'} style={SM} onClick={() => p.setPhoto(null)}>Plain</button>
        {photos.map((ph) => <span key={ph.id} style={{ position: 'relative' }}>
          <img src={photoUrl(ph.id)} alt={ph.name} title={ph.name} onClick={() => p.setPhoto(ph.id)} style={{ width: 48, height: 38, objectFit: 'cover', borderRadius: 4, cursor: 'pointer', outline: photo === ph.id ? '2px solid var(--accent-ink)' : 'none' }} />
          {photo === ph.id && <button type="button" className="ss-btn" aria-label={`Delete ${ph.name}`} style={{ position: 'absolute', top: -8, right: -8, height: 20, padding: '0 6px', fontSize: 11 }}
            onClick={() => void confirmAsk({ title: `Delete ${ph.name}?`, action: 'Delete', danger: true }).then((y) => { if (y) sstvApi.deletePhoto(ph.id).then(() => { p.setPhoto(null); loadPhotos(); }, (e) => toasts.push(errText(e), 'warn')); })}>x</button>}
        </span>)}
        <label className="ss-btn" style={{ ...SM, cursor: 'pointer' }}>Add photo<input type="file" accept="image/jpeg,image/png,image/webp,image/gif" hidden onChange={(e) => { void upload(e.target.files?.[0]); e.target.value = ''; }} /></label>
      </div>
      <label style={{ display: 'flex', gap: 8, alignItems: 'center', fontSize: 13 }}>Mode
        <select className="ss-input flt" value={m.id} onChange={(e) => p.setMode(e.target.value)}>
          {s.modes.filter((x) => x.send).map((x) => <option key={x.id} value={x.id}>{x.name}, {x.seconds} s, {x.width}x{x.height}</option>)}
        </select>
      </label>
      {sending ? (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <progress max={sending.seconds} value={sending.elapsedS} style={{ width: '100%' }} />
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13 }}>
            <span>{sending.state === 'queued' ? 'Handing it to the station app' : `Sending ${sending.name}: ${Math.round(sending.elapsedS)} of ${Math.round(sending.seconds)} s`}</span>
            <div style={{ flex: 1 }} />
            <button type="button" className="ss-btn ss-btn-danger" onClick={() => void p.run('stop', () => sstvApi.stop(), 'Stopped. The radio is back on receive.')}>Stop</button>
          </div>
        </div>
      ) : (
        <>
          {s.send && s.send.state === 'error' && <p role="alert" style={{ margin: 0, fontSize: 13, color: 'var(--bad-ink)' }}>The last picture did not go out: {s.send.error}</p>}
          <button type="button" className="ss-btn ss-btn-primary" disabled={!!why || !!p.busy} onClick={() => void send()}>Send</button>
          {why && <p style={{ margin: 0, fontSize: 13, color: 'var(--muted)' }}>{why}</p>}
          <p style={{ margin: 0, fontSize: 12, color: 'var(--muted)' }}>The picture ends with your call as an FSK ID, as MMSSTV and QSSTV send it.</p>
        </>
      )}
    </section>
  );
}

/** The card: the photo filling the frame (cropped to fit), or a plain background, and three lines of text. */
function draw(c: HTMLCanvasElement | null, w: number, h: number, img: HTMLImageElement | null, lines: [string, string, string]) {
  if (!c) return;
  const g = c.getContext('2d');
  if (!g) return;
  if (img) {
    const k = Math.max(w / img.naturalWidth, h / img.naturalHeight);
    const iw = img.naturalWidth * k, ih = img.naturalHeight * k;
    g.drawImage(img, (w - iw) / 2, (h - ih) / 2, iw, ih);
  } else {
    const gr = g.createLinearGradient(0, 0, w, h);
    gr.addColorStop(0, '#1B3A6B'); gr.addColorStop(1, '#0E6E5C');
    g.fillStyle = gr; g.fillRect(0, 0, w, h);
  }
  const shown = lines.map((l) => l.trim()).filter(Boolean);
  if (!shown.length) return;
  // a band behind the text keeps it readable over any photo; big letters survive a noisy path
  const size = Math.round(h / 7), gap = Math.round(size * 0.25);
  const bandH = shown.length * size + (shown.length + 1) * gap;
  g.fillStyle = 'rgba(0,0,0,0.55)';
  g.fillRect(0, h - bandH, w, bandH);
  g.fillStyle = '#FFFFFF';
  g.textAlign = 'center'; g.textBaseline = 'top';
  shown.forEach((l, i) => {
    let fs = i === 0 ? size : Math.round(size * 0.8);
    g.font = `bold ${fs}px system-ui, sans-serif`;
    while (fs > 8 && g.measureText(l).width > w * 0.94) { fs--; g.font = `bold ${fs}px system-ui, sans-serif`; }
    g.fillText(l, w / 2, h - bandH + gap + i * (size + gap));
  });
}

function IssCard({ s, busy, run, issBusy }: { s: SstvState; busy: string; run: Run; issBusy: boolean }) {
  const [hz, setHz] = useState(String(s.iss.freqs[0] ?? 437_550_000));
  const t = s.iss.track, next = s.iss.next;
  const when = useMemo(() => next ? `${new Date(next.aos).toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' })}, up to ${next.maxEl}°` : null, [next]);
  return (
    <section className="ss-panel" aria-label="The ISS" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 8 }}>
      <h2 style={{ margin: 0 }}>The ISS</h2>
      <p style={{ margin: 0, fontSize: 13 }}>ARISS sends SSTV from the ISS during events: in 2026 on 437.550 MHz FM in Robot 36, before that on 145.800 MHz in PD 120. Receive only; the radio follows the Doppler shift and is put back after the pass.</p>
      <p style={{ margin: 0, fontSize: 13 }}>{when ? `Next pass: ${when}.` : 'No pass in the next 48 hours, or no satellite data yet.'}</p>
      {issBusy && t ? (
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13 }}>
          <span className="ss-tag ss-info">{t.status === 'waiting' ? `Waiting for the pass at ${hhmm(t.aos)} UTC` : `Listening, ${t.el !== null ? `${Math.round(t.el)}° up` : 'tracking'}${t.down ? `, ${(t.down.hz / 1e6).toFixed(4)} MHz` : ''}`}</span>
          <div style={{ flex: 1 }} />
          <button type="button" className="ss-btn" disabled={!!busy} onClick={() => void run('iss', () => sstvApi.issStop(), 'Stopped listening to the ISS. The radio is put back.')}>Stop</button>
        </div>
      ) : (
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <Seg label="ISS downlink" value={hz} options={s.iss.freqs.map((f) => ({ value: String(f), label: `${mhz(f)}` }))} onChange={setHz} />
          <button type="button" className="ss-btn ss-btn-primary" disabled={!!busy || !next || !!s.send && ['queued', 'playing'].includes(s.send.state)}
            onClick={() => void run('iss', () => sstvApi.iss(Number(hz)), 'Listening to the ISS at its next pass.')}>Listen to the ISS</button>
        </div>
      )}
      {t && t.status === 'error' && <p role="alert" style={{ margin: 0, fontSize: 13, color: 'var(--bad-ink)' }}>{t.error}</p>}
      {t && t.status === 'done' && t.restore && !t.restore.ok && <p role="alert" style={{ margin: 0, fontSize: 13, color: 'var(--warn-ink)' }}>After the pass: {t.restore.warnings.join(' ')}</p>}
    </section>
  );
}
