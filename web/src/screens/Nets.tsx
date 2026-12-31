// Nets & skeds: week and month calendar of followed directory nets, your own nets and skeds, and hamfests (contests are on the Contest page)
// (all from /api/nets/calendar), the detail card with check-in, the area net directory and upcoming hamfests.
import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from 'react';
import { useLoad } from '../api';
import { Link } from '../router';
import { CallLink } from '../components/CallLink';
import { remindersApi, useNotifyPermission } from '../api/reminders';
import { confirmAsk, Failed, Loading, Seg, say } from '../components/ui';
import { TuneLog } from '../components/nets/TuneLog';
import { band as fmtBand } from '../format';
import { netsApi, type CalEvent, type Calendar, type DirectoryNet, type Hamfest, type Kind, type MyNet, type MyNetInput, type SourceState } from '../api/nets';

type Range = 'Week' | 'Month';
const KIND_BG: Record<Kind, string> = { net: 'var(--kind-net)', sked: 'var(--kind-sked)', contest: 'none', hamfest: 'var(--kind-hamfest)', sat: 'var(--kind-sat)' };
const DOW = ['MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT', 'SUN'];
const DAY_NAMES = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const MONTH_NAMES = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const BANDS = ['160M', '80M', '40M', '20M', '10M', '6M', '2M', '1.25M', '70CM', '23CM'];
const box = { background: 'var(--sunken)', borderRadius: 'var(--radius-lg)', padding: '10px 12px' } as const;

// ─── Date helpers on "YYYY-MM-DD" ────────────────────────────────────────────
const utcOf = (d: string) => Date.UTC(+d.slice(0, 4), +d.slice(5, 7) - 1, +d.slice(8, 10));
const iso = (ms: number) => new Date(ms).toISOString().slice(0, 10);
const addDays = (d: string, n: number) => iso(utcOf(d) + n * 86400000);
const wday = (d: string) => new Date(utcOf(d)).getUTCDay();
const monday = (d: string) => addDays(d, -((wday(d) + 6) % 7));
const monthStart = (d: string) => `${d.slice(0, 8)}01`;
const monthEnd = (d: string) => addDays(monthStart(addDays(monthStart(d), 40)), -1);
const dnum = (d: string) => Number(d.slice(8, 10));
const short = (d: string) => `${MON[+d.slice(5, 7) - 1]} ${dnum(d)}`;
const span = (a: string, b: string) => Math.round((utcOf(b) - utcOf(a)) / 86400000);
const isoDate = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s);
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const ZONES: Record<string, string> = { 'America/Chicago': 'Central time', 'America/New_York': 'Eastern time', 'America/Denver': 'Mountain time', 'America/Los_Angeles': 'Pacific time' };
const zoneLabel = (z: string) => ZONES[z] ?? z;
const zoneAbbr = (ms: number, zone: string) => new Intl.DateTimeFormat('en-US', { timeZone: zone, timeZoneName: 'short' }).formatToParts(new Date(ms)).find((p) => p.type === 'timeZoneName')?.value ?? '';
const localHM = (t: string, zone: string) => new Intl.DateTimeFormat('en-GB', { timeZone: zone, hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).format(new Date(t));
const statusWord = (s: string) => (s === 'cancelled' ? 'Canceled' : cap(s));
const statusCls = (s: string) => `ss-tag ${s === 'confirmed' ? 'ss-good' : s === 'cancelled' ? 'ss-bad' : 'ss-warn'}`;
function rangeLabel(r: Range, from: string, to: string) {
  if (r === 'Month') return `${MONTH_NAMES[+from.slice(5, 7) - 1]} ${from.slice(0, 4)}`;
  return `${short(from)} - ${from.slice(0, 7) === to.slice(0, 7) ? dnum(to) : short(to)}, ${to.slice(0, 4)}`;
}

// ─── What a day shows ────────────────────────────────────────────────────────
type Item = { id: string; kind: Kind; t: string; n: string; f: string; cancelled?: boolean; e?: CalEvent; passes?: CalEvent[]; day?: string; marker?: boolean };
/** Pass predictions run 72 hours ahead (src/features/nets.ts): orbital elements get less accurate past that. */
const PASS_HOURS = 72;
const maxEl = (e: CalEvent) => Number(/Max (\d+)/.exec(e.timeText ?? '')?.[1] ?? 0);
const satName = (e: CalEvent) => e.title.replace(/ pass$/, '');

function itemsFor(day: string, events: CalEvent[], passEnd?: { date: string; time: string }): Item[] {
  const on = events.filter((e) => e.date <= day && (e.endDate ?? e.date) >= day);
  const label = (e: CalEvent) => {
    if (!e.endDate || day === e.date) return e.time ?? 'All day';
    if (day === e.endDate && e.endTime) return `Until ${e.endTime}`;
    return 'All day';
  };
  const sub = (e: CalEvent) => {
    if (e.kind === 'hamfest') return e.cancelled ? 'Canceled' : e.location ?? '';
    if (e.kind === 'sat') return [e.mode, e.timeText?.split(',')[0]].filter(Boolean).join(' · ');
    return [e.freq, e.mode].filter(Boolean).join(' ') || e.location || '';
  };
  const items: Item[] = [];
  // Satellite passes on one day become one entry: a dozen a day would push everything else off the screen.
  const passes = on.filter((e) => e.kind === 'sat');
  let passAt = -1;
  for (const e of on) {
    if (e.kind === 'sat' && passes.length > 1) {
      if (passAt < 0) passAt = items.length;
      continue;
    }
    items.push({ id: e.id, kind: e.kind, t: label(e), n: e.kind === 'sked' ? `Sked · ${e.title}` : e.title, f: sub(e), cancelled: e.cancelled, e });
  }
  if (passes.length > 1) {
    const best = passes.slice().sort((a, b) => maxEl(b) - maxEl(a)).slice(0, 2).map((p) => `${satName(p)} ${maxEl(p)}°`).join(', ');
    items.splice(passAt, 0, {
      id: `sats:${day}`, kind: 'sat', day, t: `${passes[0]!.time} to ${passes[passes.length - 1]!.time}`,
      n: `${passes.length} good passes`, f: `Best: ${best}`, passes,
    });
  }
  if (passEnd && passEnd.date === day) {
    items.push({ id: `passend:${day}`, kind: 'sat', day, t: passEnd.time, n: 'Pass predictions end', f: `Passes are predicted ${PASS_HOURS} hours ahead`, marker: true });
  }
  // In time order, all-day and carried-over entries first.
  const key = (it: Item) => /^\d\d:\d\d/.exec(it.t)?.[0] ?? '';
  return items.sort((a, b) => key(a).localeCompare(key(b)));
}

function EventButton({ it, on, pick, compact }: { it: Item; on: boolean; pick: (it: Item) => void; compact?: boolean }) {
  if (it.marker) {
    return (
      <div role="note" style={{ display: 'flex', flexDirection: 'column', gap: 1, padding: compact ? '3px 6px' : '6px 8px', borderRadius: 'var(--radius-md)', border: '1.5px dashed var(--data-violet)', fontSize: 11, color: 'var(--ink-2)', minWidth: 0 }}>
        <span className="m">{it.t}</span><span style={{ fontWeight: 600, overflowWrap: 'anywhere' }}>{it.n}</span>
        {!compact && <span style={{ color: 'var(--muted)', overflowWrap: 'anywhere' }}>{it.f}</span>}
      </div>
    );
  }
  return (
    <button type="button" aria-pressed={on} onClick={() => pick(it)}
      style={{ display: 'flex', flexDirection: 'column', gap: 1, padding: compact ? '4px 6px' : '7px 8px', borderRadius: compact ? 6 : 8, border: 0, font: 'inherit', textAlign: 'left', cursor: 'pointer', color: 'var(--ink)', background: KIND_BG[it.kind], boxShadow: on ? 'inset 0 0 0 2px var(--accent-ink)' : undefined, minWidth: 0 }}>
      <span className="m" style={{ fontSize: 11, color: 'var(--ink-2)' }}>{it.t}</span>
      <span style={{ fontSize: compact ? 11 : 12, fontWeight: 600, lineHeight: 1.3, textDecoration: it.cancelled ? 'line-through' : undefined, overflowWrap: 'anywhere' }}>{it.n}</span>
      {!compact && it.f && <span style={{ fontSize: 11, color: 'var(--ink-2)', overflowWrap: 'anywhere' }}>{it.f}</span>}
    </button>
  );
}

// ─── Detail card ─────────────────────────────────────────────────────────────

function whenLine(e: CalEvent, cal: Calendar, now: number): string {
  let head = DAY_NAMES[wday(e.date)]!;
  if (span(cal.from, cal.to) > 7) head += ` ${short(e.date)}`;
  if (e.endDate) head += ` - ${short(e.endDate)}`;
  const parts = [head];
  if (e.start) {
    parts.push(`${e.time} ${zoneAbbr(Date.parse(e.start), cal.zone)}`);
    const h = (Date.parse(e.start) - now) / 3600000;
    if (h > 0 && h < 48) parts.push(h < 1 ? `in ${Math.max(1, Math.round(h * 60))} min` : `in ${Math.round(h)} h`);
  } else if (e.timeText) parts.push(e.timeText);
  else if (e.time) parts.push(e.time);
  return parts.join(' · ');
}

function Links({ links }: { links?: string[] }) {
  if (!links?.length) return null;
  return <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', fontSize: 13 }}>{links.map((l) => <a key={l} href={l} target="_blank" rel="noreferrer">{l.replace(/^https?:\/\/(www\.)?/, '').replace(/\/$/, '')}</a>)}</div>;
}

/** Net control is free text ("W1ABC", "rotating"): only a single callsign becomes a QRZ link. */
const isCall = (s: string) => /^[A-Z0-9]{1,3}\d[A-Z0-9]{0,3}[A-Z](\/[A-Z0-9]+)?$/i.test(s.trim());

function Boxes({ items }: { items: [string, ReactNode, boolean?][] }) {
  return (
    <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(150px,1fr))', gap: 10 }}>
      {items.map(([l, v, mono]) => <div key={l} style={box}><div className="ss-label">{l}</div><div className={mono ? 'm' : undefined} style={{ fontSize: 15, fontWeight: 600 }}>{v}</div></div>)}
    </div>
  );
}

/** Reminder for a followed directory net: off, or a notification some minutes before it starts. */
function DirReminder({ netKey, note }: { netKey: string; note: (s: string) => void }) {
  const st = useLoad(() => remindersApi.settings(), [netKey]);
  const [perm, ask] = useNotifyPermission();
  const cur = st.data?.nets[netKey];
  const pick = (v: string) => {
    const m = v === '' ? null : Number(v);
    if (m !== null && perm === 'default') ask();
    remindersApi.setNet(netKey, m).then(() => { st.reload(); note(m === null ? 'Reminder off.' : `Reminder set: ${m} min before.`); }, (err: Error) => note(`Not saved: ${err.message}`));
  };
  return (
    <dl className="ss-kv"><dt>Reminder</dt><dd>
      <select className="ss-input ss-input-sm" aria-label="Reminder" value={cur === undefined ? '' : String(cur)} onChange={(ev) => pick(ev.target.value)} disabled={!st.data} style={{ width: 'auto' }}>
        <option value="">Off</option>{[0, 5, 10, 15, 30, 60].map((m) => <option key={m} value={m}>{m === 0 ? 'At the start' : `${m} min before`}</option>)}
      </select>
      {perm === 'denied' && <span style={{ fontSize: 12, color: 'var(--muted)', marginLeft: 8 }}>Notifications are blocked for this site in the browser.</span>}
    </dd></dl>
  );
}

function NetDetail({ e, cal, now, onChange, note, edit }: { e: CalEvent; cal: Calendar; now: number; onChange: () => void; note: (s: string) => void; edit: (id: number) => void }) {
  const [heardOpen, setHeardOpen] = useState(false);
  const [heard, setHeard] = useState(e.checkedIn?.heard ?? '');
  const [busy, setBusy] = useState(false);
  const opensAt = e.start ? Date.parse(e.start) - 30 * 60000 : Date.parse(`${e.date}T00:00:00`);
  const open = now >= opensAt;
  const run = async (f: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try { await f(); note(ok); setHeardOpen(false); onChange(); } catch (err) { note(`Not saved: ${(err as Error).message}`); } finally { setBusy(false); }
  };
  const mine = e.source === 'mine';
  const stats = e.checkins;
  const tone = e.tone ? (/^\d+(\.\d+)?$/.test(e.tone) ? `${e.tone} Hz` : e.tone) : '';
  const about = mine ? e.notes : e.info && !/^\S+$/.test(e.info) ? e.info : '';
  return (
    <>
      <Boxes items={[
        mine ? ['Net control', e.ncs ? (isCall(e.ncs) ? <CallLink call={e.ncs.trim().toUpperCase()} /> : e.ncs) : 'Not set', true] : ['Sponsor', e.sponsor || 'Not listed'],
        stats && stats.count ? ['Your check-ins', `${stats.count} of last ${stats.of}`, true] : ['Your check-ins', 'None yet'],
        mine ? ['Reminder', e.reminderMin != null ? `${e.reminderMin} min before` : 'Off'] : ['Schedule', e.schedule || 'Not listed'],
      ]} />
      {!mine && (e.location || e.type || (e.freqs?.length ?? 0) > 1) && (
        <dl className="ss-kv">
          {e.location && <><dt>Location</dt><dd>{e.location}</dd></>}
          {e.type && <><dt>Type</dt><dd>{e.type}</dd></>}
          {(e.freqs?.length ?? 0) > 1 && <><dt>Frequencies</dt><dd className="m">{e.freqs!.join(', ')}</dd></>}
        </dl>
      )}
      {mine && (tone || e.mode) && <dl className="ss-kv"><dt>Mode</dt><dd>{[e.mode, tone].filter(Boolean).join(' · ')}</dd></dl>}
      <TuneLog freqs={e.freqs?.length ? e.freqs : e.freq ? [e.freq] : []} mode={e.mode} name={e.title} note={note} />
      {!mine && <DirReminder netKey={e.ref} note={note} />}
      {about && <div style={{ fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.5, whiteSpace: 'pre-wrap' }}>{about}</div>}
      <Links links={e.links} />
      {e.checkedIn && <div className="ss-well" style={{ padding: '8px 12px', fontSize: 13 }}>Checked in at {localHM(e.checkedIn.at, cal.zone)}{e.checkedIn.heard ? ` · stations heard: ${e.checkedIn.heard.split(/[\s,]+/).filter(Boolean).length}` : ''}</div>}
      {heardOpen && (
        <form onSubmit={(ev) => { ev.preventDefault(); void run(() => netsApi.checkIn(e, { heard }), 'Stations heard saved with the check-in.'); }} style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <label className="ss-label" htmlFor="heard">Stations heard (calls, one per line or separated by spaces)</label>
          <textarea id="heard" className="ss-input m" value={heard} onChange={(ev) => setHeard(ev.target.value)} rows={4} style={{ height: 'auto', padding: 10 }} />
          <div style={{ display: 'flex', gap: 8 }}><button className="ss-btn ss-btn-primary" disabled={busy || !heard.trim()}>Save list</button><button type="button" className="ss-btn" onClick={() => setHeardOpen(false)}>Cancel</button></div>
        </form>
      )}
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <button className="ss-btn ss-btn-primary" disabled={busy || !open || !!e.checkedIn} title={open ? undefined : 'Check-in opens 30 minutes before the net'}
          onClick={() => void run(() => netsApi.checkIn(e), 'Check-in recorded.')}>{e.checkedIn ? 'Checked in' : 'Check in'}</button>
        <button className="ss-btn" disabled={busy || !open} title={open ? undefined : 'Opens 30 minutes before the net'} onClick={() => setHeardOpen(true)}>Log list of stations heard</button>
        <div style={{ flex: 1 }} />
        {mine
          ? <button className="ss-btn" onClick={() => edit(Number(e.ref))}>Edit</button>
          : <button className="ss-btn" disabled={busy} onClick={() => void run(() => netsApi.follow(e.ref, false), `${e.title} is off your calendar.`)}>Unfollow</button>}
      </div>
    </>
  );
}

function Detail({ it, cal, now, onChange, note, edit }: { it: Item | undefined; cal: Calendar; now: number; onChange: () => void; note: (s: string) => void; edit: (id: number) => void }) {
  const card = (label: string, body: ReactNode) => (
    <section id="nets-detail" className="ss-panel" aria-label={label} style={{ flex: '1 1 560px', minWidth: 0, padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>{body}</section>
  );
  if (!it) return card('Details', <div className="ss-empty">Nothing on the calendar in this range. Follow nets in Browse directory, or add your own with New net or New sked.</div>);
  if (it.passes) {
    return card('Satellite passes', (
      <>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
          <div><div className="ss-label">{DAY_NAMES[wday(it.day!)]!} · satellite passes</div><div style={{ fontSize: 18, fontWeight: 700, marginTop: 2 }}>{it.n}</div></div>
          <div style={{ flex: 1 }} /><span className="ss-tag ss-info">Satellite passes</span>
        </div>
        <div>
          {it.passes.map((p) => (
            <div key={p.id} style={{ display: 'flex', gap: 12, padding: '8px 0', borderTop: '1px solid var(--line)', alignItems: 'baseline' }}>
              <span className="m" style={{ fontSize: 12, color: 'var(--muted)', flex: '0 0 auto', whiteSpace: 'nowrap' }}>{p.time} to {p.endTime}</span>
              <div style={{ flex: 1, minWidth: 0 }}>
                <span style={{ fontSize: 13, fontWeight: 600 }}>{satName(p)}</span>
                <div style={{ fontSize: 12, color: 'var(--muted)' }}>{[p.mode, p.timeText].filter(Boolean).join(' · ')}</div>
              </div>
            </div>
          ))}
        </div>
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>Local times. The calendar shows the passes you set a reminder for on the Satellites page. <Link to="/satellites">Open in Satellites</Link></div>
      </>
    ));
  }
  if (it.marker) return card('Pass predictions', <div style={{ fontSize: 13, color: 'var(--ink-2)' }}>Satellite passes are predicted {PASS_HOURS} hours ahead, so the calendar has none after {it.t} on {short(it.day!)}.</div>);
  const e = it.e!;
  return card(e.title, (
    <>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
        <div style={{ minWidth: 0 }}><div className="ss-label">{whenLine(e, cal, now)}</div><div style={{ fontSize: 18, fontWeight: 700, marginTop: 2, textDecoration: e.cancelled ? 'line-through' : undefined }}>{it.n}</div></div>
        <div style={{ flex: 1 }} />
        {(e.kind === 'net' || e.kind === 'sked') && e.freq && <span className="ss-tag m">{e.freq}{e.kind === 'sked' && e.mode ? ` ${e.mode}` : ''}</span>}
        {e.kind === 'net' && <span className="ss-tag">{e.source === 'mine' ? 'Your net' : 'Directory net'}</span>}
        {e.kind === 'sked' && e.status && <span className={statusCls(e.status)}>{statusWord(e.status)}</span>}
        {e.kind === 'hamfest' && (e.cancelled ? <span className="ss-tag ss-bad">Canceled</span> : <span className="ss-tag">Hamfest</span>)}
        {e.kind === 'sat' && <span className="ss-tag ss-info">Satellite pass</span>}
      </div>
      {e.kind === 'net' && <NetDetail e={e} cal={cal} now={now} onChange={onChange} note={note} edit={edit} />}
      {e.kind === 'sked' && (
        <>
          <Boxes items={[['With', e.title, true], ['Repeats', isoDate(e.schedule ?? '') ? 'Once' : e.schedule], ['Reminder', e.reminderMin != null ? `${e.reminderMin} min before` : 'Off']]} />
          {e.notes && <div style={{ fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.5, whiteSpace: 'pre-wrap' }}>{e.notes}</div>}
          <TuneLog freqs={e.freq ? [e.freq] : []} mode={e.mode} call={isCall(e.title) ? e.title.trim().toUpperCase() : undefined} name={e.title} note={note} />
          <div style={{ display: 'flex', gap: 8 }}><button className="ss-btn" onClick={() => edit(Number(e.ref))}>Edit</button></div>
        </>
      )}
      {e.kind === 'hamfest' && (
        <>
          <Boxes items={[['Date', e.schedule], ['Hours', e.timeText || 'Not listed'], ['At the door', e.price || 'Not listed']]} />
          <dl className="ss-kv">
            <dt>Location</dt><dd>{e.location || 'Not listed'}</dd>
            {e.address && <><dt>Address</dt><dd>{e.address}</dd></>}
            {e.info && <><dt>Note</dt><dd>{e.info}</dd></>}
          </dl>
          <Links links={e.links} />
        </>
      )}
      {e.kind === 'sat' && (
        <>
          <dl className="ss-kv"><dt>Pass</dt><dd>{e.time} to {e.endTime} · {e.timeText}</dd></dl>
          {e.mode && <dl className="ss-kv"><dt>Mode</dt><dd>{e.mode}</dd></dl>}
          <div><Link to="/satellites">Open in Satellites</Link></div>
        </>
      )}
    </>
  ));
}

// ─── New net / New sked form ─────────────────────────────────────────────────

type FormState = { kind: 'net' | 'sked'; net?: MyNet };

function NetForm({ st, today, done, cancel }: { st: FormState; today: string; done: (msg: string) => void; cancel: () => void }) {
  const n = st.net;
  const sked = st.kind === 'sked';
  const [v, setV] = useState({
    name: n?.name ?? '', freq: n?.freq ?? '', mode: n?.mode ?? '', tone: n?.tone ?? '', recurrence: n?.recurrence ?? (sked ? today : ''),
    time: n?.time ?? '', ncs: n?.ncs ?? '', notes: n?.notes ?? '', status: n?.status || (sked ? 'proposed' : ''), following: n?.following ?? true,
    reminder: n ? (n.reminderMin != null ? String(n.reminderMin) : '') : '10',
  });
  const [once, setOnce] = useState(sked && (!n || isoDate(n.recurrence)));
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const set = (k: keyof typeof v) => (ev: { target: { value: string } }) => setV({ ...v, [k]: ev.target.value });
  async function submit(ev: FormEvent) {
    ev.preventDefault();
    setBusy(true); setErr('');
    const body: MyNetInput = {
      kind: st.kind, name: v.name, freq: v.freq, mode: v.mode, tone: v.tone, recurrence: v.recurrence, time: v.time, ncs: v.ncs,
      notes: v.notes, status: v.status, following: v.following, reminderMin: v.reminder.trim() === '' ? null : Number(v.reminder),
    };
    try {
      const saved = n ? await netsApi.update(n.id, body) : await netsApi.create(body);
      done(`${saved.name} saved.`);
    } catch (e) { setErr((e as Error).message); } finally { setBusy(false); }
  }
  async function del() {
    if (!n || !(await confirmAsk({ title: `Delete ${n.name}?`, action: 'Delete', danger: true }))) return;
    try { await netsApi.remove(n.id); done(`${n.name} deleted.`); } catch (e) { setErr((e as Error).message); }
  }
  const field = (label: string, input: ReactNode, wide = false) => (
    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, gridColumn: wide ? '1 / -1' : undefined, minWidth: 0 }}><span className="ss-label">{label}</span>{input}</label>
  );
  return (
    <form className="ss-panel" aria-label={n ? `Edit ${n.name}` : sked ? 'New sked' : 'New net'} onSubmit={submit} style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <h2>{n ? `Edit ${sked ? 'sked' : 'net'}` : sked ? 'New sked' : 'New net'}</h2>
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill,minmax(180px,1fr))', gap: 12 }}>
        {field(sked ? 'Station or group' : 'Name', <input className="ss-input" value={v.name} onChange={set('name')} required placeholder={sked ? 'K1ABC' : 'Club 2 m net'} />)}
        {field('Frequency (MHz)', <input className="ss-input m" value={v.freq} onChange={set('freq')} placeholder="146.940" />)}
        {field('Mode', <input className="ss-input" value={v.mode} onChange={set('mode')} placeholder={sked ? 'SSB' : 'FM'} />)}
        {!sked && field('Tone (Hz)', <input className="ss-input m" value={v.tone} onChange={set('tone')} placeholder="103.5" />)}
        {sked && once
          ? field('Date', <input className="ss-input" type="date" value={isoDate(v.recurrence) ? v.recurrence : ''} onChange={set('recurrence')} required />)
          : field('Days', <input className="ss-input" value={v.recurrence} onChange={set('recurrence')} required placeholder="Tuesday, Weekdays, 1st & 3rd Sunday" />)}
        {field('Time (24 h)', <input className="ss-input m" value={v.time} onChange={set('time')} placeholder="20:00" />)}
        {!sked && field('Net control', <input className="ss-input m" value={v.ncs} onChange={set('ncs')} placeholder="N0CALL" />)}
        {sked && field('Status', <select className="ss-input" value={v.status} onChange={set('status')}><option value="proposed">Proposed</option><option value="confirmed">Confirmed</option><option value="cancelled">Canceled</option></select>)}
        {field('Reminder (min before)', <input className="ss-input m" inputMode="numeric" value={v.reminder} onChange={set('reminder')} placeholder="10" />)}
        {field('Notes', <textarea className="ss-input" value={v.notes} onChange={set('notes')} rows={2} style={{ height: 'auto', padding: 10 }} />, true)}
      </div>
      <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', fontSize: 13 }}>
        <label className="ss-check" style={{ display: 'flex', gap: 6, alignItems: 'center' }}><input type="checkbox" checked={v.following} onChange={(ev) => setV({ ...v, following: ev.target.checked })} /> Show on my calendar</label>
        {sked && <button type="button" className="ss-btn" onClick={() => { setOnce(!once); setV({ ...v, recurrence: once ? '' : today }); }}>{once ? 'Repeats instead' : 'One date instead'}</button>}
      </div>
      {err && <div role="alert" style={{ fontSize: 13, color: 'var(--bad-ink)' }}>{err}</div>}
      <div style={{ display: 'flex', gap: 8 }}>
        <button className="ss-btn ss-btn-primary" disabled={busy}>Save</button>
        <button type="button" className="ss-btn" onClick={cancel}>Cancel</button>
        <div style={{ flex: 1 }} />
        {n && <button type="button" className="ss-btn ss-btn-danger" onClick={() => void del()}>Delete</button>}
      </div>
    </form>
  );
}

// ─── Browse directory ────────────────────────────────────────────────────────

const fmtDay = (t: string) => new Date(t).toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' });
function sourceLine(s: SourceState, what: string): string {
  if (!s.configured) return `No ${what} is configured.`;
  if (!s.okAt) return s.error ? `Could not fetch the ${what} yet: ${s.error}` : `The ${what} has not been fetched yet.`;
  const base = `${s.updated ? `Sheet updated ${s.updated} · ` : ''}fetched ${fmtDay(s.okAt)}`;
  return s.error ? `${base}. The last fetch failed (${s.error}), so this is that copy.` : base;
}

function Directory({ note }: { note: (s: string) => void }) {
  const [q, setQ] = useState('');
  const [qd, setQd] = useState('');
  const [day, setDay] = useState('All');
  const [bandSel, setBand] = useState('');
  useEffect(() => { const t = setTimeout(() => setQd(q), 250); return () => clearTimeout(t); }, [q]);
  const dir = useLoad(() => netsApi.directory({ q: qd, day: day === 'All' ? undefined : day, band: bandSel || undefined }), [qd, day, bandSel]);
  const [busy, setBusy] = useState('');
  async function toggle(n: DirectoryNet) {
    setBusy(n.key);
    try { await netsApi.follow(n.key, !n.following); note(n.following ? `${n.name} is off your calendar.` : `${n.name} is on your calendar. Pick a reminder under it.`); dir.reload(); }
    catch (e) { note(`Not saved: ${(e as Error).message}`); } finally { setBusy(''); }
  }
  const d = dir.data;
  return (
    <section className="ss-panel" aria-label="Net directory" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={{ display: 'flex', gap: 10, alignItems: 'baseline', flexWrap: 'wrap' }}>
        <h2>Area net directory</h2>
        <span style={{ fontSize: 13, color: 'var(--ink-2)' }}>Follow a net to put it on your calendar and be reminded of it.</span>
        {d && <span style={{ fontSize: 12, color: 'var(--muted)' }}>{sourceLine(d.source, 'net directory')}</span>}
      </div>
      <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
        <input className="ss-input" style={{ flex: '1 1 220px', width: 'auto' }} placeholder="Search name, club, place or frequency" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search the directory" />
        <Seg label="Day" value={day} options={['All', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const} onChange={setDay} />
        <select className="ss-input" style={{ width: 'auto' }} value={bandSel} onChange={(e) => setBand(e.target.value)} aria-label="Band">
          <option value="">All bands</option>
          {BANDS.map((b) => <option key={b} value={b}>{fmtBand(b)}</option>)}
        </select>
      </div>
      {dir.error ? <Failed error={dir.error} retry={dir.reload} /> : !d ? <Loading what="Loading the directory" /> : !d.nets.length ? (
        <div className="ss-empty">{d.source.okAt ? 'No nets match.' : sourceLine(d.source, 'net directory')}</div>
      ) : (
        <div>
          <div className="ss-label" style={{ fontSize: 12, padding: '0 0 6px' }}>{d.nets.length} nets · {d.nets.filter((n) => n.following).length} followed</div>
          {d.nets.map((n) => (
            <div key={n.key} style={{ display: 'flex', gap: 12, padding: '10px 0', borderTop: '1px solid var(--line)', alignItems: 'center', flexWrap: 'wrap' }}>
              <div style={{ width: 150, flex: '0 0 auto' }}>
                <div style={{ fontSize: 13, fontWeight: 600 }}>{n.day || 'No day listed'}</div>
                <div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{n.at ?? (n.time || 'No time listed')}</div>
              </div>
              <div style={{ flex: '1 1 240px', minWidth: 0 }}>
                <div style={{ fontSize: 13, fontWeight: 600, display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                  {n.name}
                  {n.flagged && <span className="ss-tag ss-warn" title="The day or time in the sheet could not be read, so it is not on the calendar">Schedule not understood</span>}
                  {n.schedule === 'unscheduled' && <span className="ss-tag">Unscheduled</span>}
                </div>
                <div style={{ fontSize: 12, color: 'var(--muted)' }}>{[n.sponsor, n.location, n.type].filter(Boolean).join(' · ')}</div>
              </div>
              <div className="m" style={{ flex: '1 1 150px', fontSize: 12, color: 'var(--ink-2)', minWidth: 0 }}>{n.freqs.map((f, i) => <div key={i}>{f.text}{f.label ? ` (${f.label})` : ''}</div>)}</div>
              <button className={n.following ? 'ss-btn' : 'ss-btn ss-btn-primary'} style={{ width: 96, justifyContent: 'center' }} disabled={busy === n.key} aria-pressed={n.following} onClick={() => void toggle(n)}>{n.following ? 'Following' : 'Follow'}</button>
              {n.following && <div style={{ flexBasis: '100%' }}><DirReminder netKey={n.key} note={note} /></div>}
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

// ─── Side panels ─────────────────────────────────────────────────────────────

function Skeds({ list, today, edit, note }: { list: MyNet[]; today: string; edit: (id: number) => void; note: (s: string) => void }) {
  const sortKey = (n: MyNet) => `${isoDate(n.recurrence) ? n.recurrence : '9'} ${n.time}`;
  const skeds = list.filter((n) => n.kind === 'sked' && !(isoDate(n.recurrence) && n.recurrence < today)).sort((a, b) => sortKey(a).localeCompare(sortKey(b)));
  const nets = list.filter((n) => n.kind === 'net');
  const when = (r: string) => (isoDate(r) ? (span(today, r) >= 0 && span(today, r) < 7 ? `${DAY_NAMES[wday(r)]!.slice(0, 3)} ${dnum(r)}` : short(r)) : r);
  const row = (n: MyNet, right: ReactNode) => (
    <div key={n.id} style={{ borderTop: '1px solid var(--line)', paddingBottom: 9 }}><button type="button" onClick={() => edit(n.id)} title={`Edit ${n.name}`} style={{ display: 'flex', gap: 12, padding: '9px 0', border: 0, background: 'none', font: 'inherit', color: 'inherit', textAlign: 'left', cursor: 'pointer', width: '100%', alignItems: 'flex-start' }}>
      <div style={{ width: 74, flex: '0 0 auto' }}><div style={{ fontSize: 13, fontWeight: 600 }}>{when(n.recurrence)}</div><div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{n.time || 'Any time'}</div></div>
      <div style={{ flex: 1, minWidth: 0 }}><div className={n.kind === 'sked' ? 'm' : undefined} style={{ fontSize: 13, fontWeight: 600 }}>{n.name}</div><div style={{ fontSize: 12, color: 'var(--muted)' }}>{[`${n.freq} ${n.mode}`.trim(), n.notes].filter(Boolean).join(' · ')}</div></div>
      {right}
    </button>
    <TuneLog freqs={n.freq ? [n.freq] : []} mode={n.mode} call={isCall(n.name) ? n.name.trim().toUpperCase() : undefined} name={n.name} note={note} /></div>
  );
  return (
    <section className="ss-panel" aria-label="Skeds" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 4 }}>
      <h2 style={{ marginBottom: 8 }}>Skeds</h2>
      {!skeds.length && <div className="ss-empty" style={{ padding: '12px 0' }}>No skeds yet. New sked adds one.</div>}
      {skeds.map((s) => row(s, s.status ? <span className={statusCls(s.status)}>{statusWord(s.status)}</span> : null))}
      {nets.length > 0 && <>
        <h2 style={{ margin: '14px 0 8px' }}>Your nets</h2>
        {nets.map((n) => row(n, <span className={n.following ? 'ss-tag ss-info' : 'ss-tag'}>{n.following ? 'On calendar' : 'Hidden'}</span>))}
      </>}
    </section>
  );
}

function Hamfests({ list, source }: { list: Hamfest[]; source: SourceState }) {
  const [all, setAll] = useState(false);
  const shown = all ? list : list.slice(0, 6);
  const dates = (h: Hamfest) => (h.start && h.end && h.end !== h.start ? `${short(h.start)} - ${h.end.slice(5, 7) === h.start.slice(5, 7) ? dnum(h.end) : short(h.end)}` : h.start ? short(h.start) : h.dateText);
  return (
    <section className="ss-panel" aria-label="Upcoming hamfests" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 4 }}>
      <h2 style={{ marginBottom: 2 }}>Upcoming hamfests</h2>
      <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 6 }}>{sourceLine(source, 'hamfest list')}</div>
      {!list.length && source.okAt && <div className="ss-empty" style={{ padding: '12px 0' }}>No upcoming hamfests in the list.</div>}
      {shown.map((h) => (
        <div key={h.key} style={{ display: 'flex', gap: 12, padding: '9px 0', borderTop: '1px solid var(--line)', alignItems: 'flex-start' }}>
          <div style={{ width: 74, flex: '0 0 auto' }}>
            <div style={{ fontSize: 13, fontWeight: 600 }}>{dates(h)}</div>
            <div className="m" style={{ fontSize: 12, color: 'var(--muted)' }}>{h.start?.slice(0, 4)}</div>
          </div>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ fontSize: 13, fontWeight: 600, textDecoration: h.cancelled ? 'line-through' : undefined }}>
              {h.link ? <a href={h.link} target="_blank" rel="noreferrer" style={{ color: 'inherit' }}>{h.name}</a> : h.name}
            </div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>{[h.location, h.state].filter(Boolean).join(', ')}{h.price ? ` · ${h.price}` : ''}</div>
            {h.cancelled && h.comment && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{h.comment}</div>}
          </div>
          {h.cancelled && <span className="ss-tag ss-bad">Canceled</span>}
        </div>
      ))}
      {list.length > 6 && <button className="ss-btn" style={{ alignSelf: 'flex-start', marginTop: 6 }} onClick={() => setAll(!all)}>{all ? 'Show fewer' : `Show all ${list.length}`}</button>}
    </section>
  );
}

// ─── Up next ─────────────────────────────────────────────────────────────────

/** "On now", "In 25 min", "In 2 h 10 min", else the day and time. */
function whenText(e: CalEvent, now: number, today: string): string {
  const t = e.start ? Date.parse(e.start) : NaN;
  if (!Number.isFinite(t)) return e.date === today ? 'Today' : short(e.date);
  const min = Math.round((t - now) / 60000);
  if (min <= 0) return 'On now';
  if (min < 60) return `In ${min} min`;
  if (min < 180) return `In ${Math.floor(min / 60)} h ${min % 60} min`;
  const day = e.date === today ? 'Today' : e.date === addDays(today, 1) ? 'Tomorrow' : DAY_NAMES[wday(e.date)]!;
  return `${day} ${e.time ?? ''}`.trim();
}

function UpNext({ now, today, note }: { now: number; today: string; note: (s: string) => void }) {
  const tick = Math.floor(now / 60000);
  const next = useLoad(() => netsApi.nextAll(5), [tick]);
  const list = next.data;
  return (
    <section className="ss-panel" aria-label="Up next" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: '2px 8px', flexWrap: 'wrap' }}>
        <h2 style={{ margin: 0, fontSize: 17, whiteSpace: 'nowrap' }}>Up next</h2>
        <span style={{ fontSize: 12, color: 'var(--muted)' }}>The next nets in the directory and your own, each at its next time</span>
      </div>
      {next.error && !list ? <Failed error={next.error} retry={next.reload} /> : !list ? <Loading what="Loading the next nets" /> : list.length === 0 ? (
        <div style={{ fontSize: 13, color: 'var(--muted)' }}>No nets in the next two days.</div>
      ) : list.map((e) => (
        <div key={e.id} style={{ ...box, display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
          <div style={{ flex: '1 1 220px', minWidth: 0 }}>
            <div style={{ display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap' }}>
              <span style={{ fontSize: 13, fontWeight: 600, color: whenText(e, now, today) === 'On now' ? 'var(--good-ink)' : 'var(--info-ink)', minWidth: 84 }}>{whenText(e, now, today)}</span>
              <span style={{ fontSize: 15, fontWeight: 600 }}>{e.kind === 'sked' ? `Sked · ${e.title}` : e.title}</span>
              {e.following && <span className="ss-tag ss-good">Following</span>}
              {e.cancelled && <span className="ss-tag ss-bad">Canceled</span>}
            </div>
            <div style={{ fontSize: 12, color: 'var(--ink-2)', marginTop: 2 }}>{[e.freq, e.mode, e.sponsor].filter(Boolean).join(' · ')}</div>
          </div>
          <TuneLog freqs={e.freqs?.length ? e.freqs : e.freq ? [e.freq] : []} mode={e.mode} name={e.title} note={note} />
        </div>
      ))}
    </section>
  );
}

// ─── Screen ──────────────────────────────────────────────────────────────────

export default function Nets() {
  const [range, setRange] = useState<Range>('Week');
  const [anchor, setAnchor] = useState<string | null>(null);
  const [browse, setBrowsing] = useState<boolean | null>(null); // null: the directory until a net is followed
  const [form, setForm] = useState<FormState | null>(null);
  const [selId, setSel] = useState<string | null>(null);
  const setMsg = (t: string) => say(t);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 60000); return () => clearInterval(t); }, []);

  const from = anchor ? (range === 'Week' ? monday(anchor) : monthStart(anchor)) : undefined;
  const to = from ? (range === 'Week' ? addDays(from, 6) : monthEnd(from)) : undefined;
  const cal = useLoad(() => netsApi.calendar(from ? { from, to } : { view: range === 'Week' ? 'week' : 'month' }), [from, to, range]);
  const mineL = useLoad(() => netsApi.mine());
  const ham = useLoad(() => netsApi.hamfests(true));
  const dirAll = useLoad(() => netsApi.directory(), [browse]);
  // directory nets followed and own nets on the calendar; only when there is a directory to follow from
  const followed = dirAll.data?.nets.length && mineL.data ? dirAll.data.nets.filter((x) => x.following).length + mineL.data.filter((x) => x.kind === 'net' && x.following).length : undefined;
  const deciding = browse === null && !anchor && ((dirAll.loading && !dirAll.data) || (mineL.loading && !mineL.data));
  const browsing = browse ?? followed === 0;
  // The first load asks the server for "this week", so today follows the server's zone (and its demo clock).
  useEffect(() => { if (!anchor && cal.data) setAnchor(cal.data.today); }, [anchor, cal.data]);
  const refresh = () => { cal.reload(); mineL.reload(); };

  const c = cal.data;
  const days = useMemo(() => {
    const out: string[] = [];
    if (c) for (let d = c.from; d <= c.to; d = addDays(d, 1)) out.push(d);
    return out;
  }, [c]);
  const byDay = useMemo(() => new Map(days.map((d) => [d, itemsFor(d, (c?.events ?? []).filter((e) => e.kind !== 'contest'))])), [days, c]);
  const allItems = useMemo(() => [...byDay.values()].flat(), [byDay]);
  // Default selection: the next net or sked from now, else the first thing in view.
  const sel = allItems.find((i) => i.id === selId)
    ?? allItems.find((i) => i.e && (i.kind === 'net' || i.kind === 'sked') && (i.e.start ? Date.parse(i.e.start) > now - 3600000 : i.e.date >= (c?.today ?? '')))
    ?? allItems.find((i) => i.kind === 'net' || i.kind === 'sked')
    ?? allItems.find((i) => (i.e?.endDate ?? i.e?.date ?? i.day ?? '') >= (c?.today ?? ''));

  const step = (dir: number) => {
    if (!anchor) return;
    setSel(null);
    setAnchor(range === 'Week' ? addDays(anchor, 7 * dir) : monthStart(addDays(monthStart(anchor), dir > 0 ? 32 : -1)));
  };
  const edit = (id: number) => { const n = mineL.data?.find((x) => x.id === id); if (n) { setForm({ kind: n.kind, net: n }); setBrowsing(false); window.scrollTo({ top: 0, behavior: 'smooth' }); } };
  const pick = (it: Item) => {
    setSel(it.id);
    if (window.innerWidth <= 760) setTimeout(() => document.getElementById('nets-detail')?.scrollIntoView({ behavior: 'smooth', block: 'start' }), 0);
  };
  const lead = c && range === 'Month' ? (wday(c.from) + 6) % 7 : 0;

  return (
    <>
      <style>{`
        .nets-week { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 8px; }
        .nets-month { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 6px; min-width: 680px; }
        .nets-side { flex: 0 1 380px; min-width: min(300px, 100%); display: flex; flex-direction: column; gap: 16px; }
        @media (max-width: 760px) { .nets-week { grid-template-columns: 1fr; } .nets-week > div { min-height: 0 !important; } .nets-side { flex: 1 1 100%; } }
      `}</style>
      <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <h1>Nets &amp; Skeds</h1>
        {!browsing && <Seg label="Range" value={range} options={['Week', 'Month'] as const} onChange={(r) => { setRange(r); setSel(null); }} large />}
        {!browsing && c && (
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
            <button className="ss-btn" style={{ padding: '0 10px' }} aria-label={`Previous ${range.toLowerCase()}`} onClick={() => step(-1)}>‹</button>
            <button className="ss-btn" style={{ padding: '0 10px' }} aria-label={`Next ${range.toLowerCase()}`} onClick={() => step(1)}>›</button>
            {(c.today < c.from || c.today > c.to) && <button className="ss-btn" onClick={() => { setAnchor(c.today); setSel(null); }}>Today</button>}
          </span>
        )}
        {!browsing && c && <span style={{ fontSize: 14, color: 'var(--muted)' }}>{rangeLabel(range, c.from, c.to)} · {zoneLabel(c.zone)}</span>}
        <div style={{ flex: 1 }} />
        <button className="ss-btn" aria-pressed={browsing} onClick={() => { if (browsing) refresh(); setBrowsing(!browsing); setForm(null); }}>{browsing ? 'Back to calendar' : 'Browse directory'}</button>
        <button className="ss-btn" onClick={() => { setForm({ kind: 'net' }); setBrowsing(false); }}>New net</button>
        <button className="ss-btn ss-btn-primary" onClick={() => { setForm({ kind: 'sked' }); setBrowsing(false); }}>New sked</button>
      </header>

      {form && <NetForm key={`${form.kind}-${form.net?.id ?? 'new'}`} st={form} today={c?.today ?? ''} cancel={() => setForm(null)} done={(m) => { setForm(null); setMsg(m); refresh(); }} />}

      {!browsing && followed === 0 && (
        <section className="ss-panel" aria-label="Follow nets" style={{ padding: '14px 16px', display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', background: 'var(--accent-soft)' }}>
          <div style={{ flex: '1 1 280px' }}><div style={{ fontSize: 15, fontWeight: 600 }}>You do not follow any nets yet</div>
            <div style={{ fontSize: 13, color: 'var(--ink-2)', marginTop: 2 }}>The directory lists {dirAll.data!.nets.length} nets in the area. The ones you follow show up here with their times, a Tune button and a reminder.</div></div>
          <button type="button" className="ss-btn ss-btn-primary" onClick={() => { setBrowsing(true); setForm(null); }}>Choose nets to follow</button>
        </section>
      )}

      {!form && <UpNext now={now} today={c?.today ?? ''} note={setMsg} />}

      {deciding ? <Loading what="Loading the nets" /> : browsing ? (
        <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          <div style={{ flex: '1 1 560px', minWidth: 0 }}><Directory note={setMsg} /></div>
          <div className="nets-side">{ham.error ? <Failed error={ham.error} retry={ham.reload} /> : ham.data && <Hamfests list={ham.data.hamfests} source={ham.data.source} />}</div>
        </div>
      ) : cal.error ? <Failed error={cal.error} retry={cal.reload} /> : !c ? <Loading what="Loading the calendar" /> : (
        <>
          {range === 'Week' ? (
            <section className="ss-panel nets-week" aria-label="Week" style={{ padding: 12 }}>
              {days.map((d) => (
                <div key={d} style={{ display: 'flex', flexDirection: 'column', gap: 6, minHeight: 230, borderRadius: 'var(--radius-lg)', padding: 8, background: d === c.today ? 'var(--accent-soft)' : 'var(--sunken)', minWidth: 0 }}>
                  <div style={{ display: 'flex', alignItems: 'baseline', gap: 6, padding: '0 2px 4px' }}>
                    <span className="ss-label">{DOW[(wday(d) + 6) % 7]}</span>
                    <span style={{ fontSize: 17, fontWeight: d === c.today ? 700 : 600, color: d === c.today ? 'var(--info-ink)' : 'var(--ink)' }}>{dnum(d)}</span>
                  </div>
                  {byDay.get(d)!.map((it) => <EventButton key={it.id} it={it} on={it.id === sel?.id} pick={pick} />)}
                </div>
              ))}
            </section>
          ) : (
            <section className="ss-panel" aria-label="Month" style={{ padding: 12, overflowX: 'auto' }}>
              <div className="nets-month">
                {DOW.map((d) => <span key={d} className="ss-label" style={{ padding: '0 4px' }}>{d}</span>)}
                {Array.from({ length: lead }, (_, i) => <div key={`x${i}`} />)}
                {days.map((d) => (
                  <div key={d} style={{ display: 'flex', flexDirection: 'column', gap: 4, minHeight: 92, borderRadius: 'var(--radius-md)', padding: 6, background: d === c.today ? 'var(--accent-soft)' : 'var(--sunken)', minWidth: 0 }}>
                    <span style={{ fontSize: 13, fontWeight: d === c.today ? 700 : 600, color: d === c.today ? 'var(--info-ink)' : 'var(--ink)' }}>{dnum(d)}</span>
                    {byDay.get(d)!.map((it) => <EventButton key={it.id} it={it} on={it.id === sel?.id} pick={pick} compact />)}
                  </div>
                ))}
              </div>
            </section>
          )}
          {!c.directory.configured && <div style={{ fontSize: 12, color: 'var(--muted)' }}>No net directory is configured, so only your own nets and skeds can go on the calendar.</div>}
        </>
      )}

      {!browsing && !deciding && (
        <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
          {c && <Detail key={sel?.id ?? 'none'} it={sel} cal={c} now={now} onChange={refresh} note={setMsg} edit={edit} />}
          <div className="nets-side">
            {mineL.error ? <Failed error={mineL.error} retry={mineL.reload} /> : mineL.data && <Skeds list={mineL.data} today={c?.today ?? ''} edit={edit} note={setMsg} />}
            {ham.error ? <Failed error={ham.error} retry={ham.reload} /> : ham.data && <Hamfests list={ham.data.hamfests} source={ham.data.source} />}
          </div>
        </div>
      )}
    </>
  );
}
