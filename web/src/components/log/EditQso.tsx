// Change a QSO. One LoTW has not been sent changes in place; one it has is corrected with a new QSO when the call,
// band, mode or time changes. The form says which, before saving.
import { useState, type FormEvent } from 'react';
import { api, type Qso, type QsoEdit } from '../../api';
import { confirmAsk } from '../ui';
import { parseMhz } from '../../api/rigs';
import { FIELD_GRID, parseTime, QsoFields, type Values } from './fields';

export const sentToLotw = (q: Qso) => !!q.lotw.uploadedAt || q.lotw.status === 'uploaded' || q.lotw.status === 'in_lotw';

/** What changed, as the server's edit: an untouched time (shown to the minute) must not move the QSO. */
export function changes(before: Values, v: Values): QsoEdit {
  const e: QsoEdit = {};
  for (const k of ['call', 'band', 'mode', 'rstSent', 'rstRcvd', 'grid', 'name', 'qth', 'comment', 'state', 'power', 'rig', 'antenna'] as const) if (v[k] !== before[k]) e[k] = v[k];
  if (v.freq !== before.freq) { const mhz = parseMhz(v.freq); e.freq = mhz ? String(mhz) : v.freq; }
  const time = parseTime(v.time) || v.time;
  if (v.date !== before.date || time !== before.time) e.time = `${v.date}T${time.length === 5 ? `${time}:00` : time}Z`;
  return e;
}

export function EditQso({ q, onDone, onCancel }: { q: Qso; onDone: (r: { id: number; busted?: number }) => void; onCancel: () => void }) {
  const f = q.fields, sent = sentToLotw(q);
  const [before] = useState<Values>(() => ({
    call: q.call, date: q.time.slice(0, 10), time: q.time.slice(11, 16), band: q.band, mode: q.submode || q.mode, freq: q.freq ? String(Number(q.freq)) : '',
    rstSent: f.RST_SENT ?? '', rstRcvd: f.RST_RCVD ?? '', grid: f.GRIDSQUARE ?? '', name: f.NAME ?? '', qth: f.QTH ?? '', state: f.STATE ?? '', comment: f.COMMENT ?? '',
    power: f.TX_PWR ?? '', rig: f.MY_RIG ?? '', antenna: f.MY_ANTENNA ?? '',
  }));
  const [v, setV] = useState(before);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const e = changes(before, v), n = Object.keys(e).length;
  const core = (['call', 'band', 'mode', 'time'] as const).some((k) => e[k] !== undefined);
  const corrected = core && sent;

  async function save(ev: FormEvent) {
    ev.preventDefault(); setErr('');
    if (!n) { onCancel(); return; }
    if (e.time !== undefined && (!v.date || !parseTime(v.time))) { setErr('Give the UTC date and time.'); return; }
    if (corrected && !(await confirmAsk({ title: 'Save as a corrected QSO?', body: `LoTW keeps the old version for good. The corrected contact with ${v.call} is added as a new QSO, which uploads, and this one is marked busted.`, action: 'Save corrected' }))) return;
    setBusy(true);
    try { onDone(await api.editQso(q.id, e)); } catch (x) { setErr(`Not saved: ${(x as Error).message}`); } finally { setBusy(false); }
  }
  const what = !n ? 'Nothing changed yet.'
    : corrected ? 'LoTW already has the old version and keeps it. Saving adds the corrected contact as a new QSO, which uploads, and marks this one busted so it stops counting. QRZ drops the old one and gets the new one.'
    : sent ? `LoTW keeps what it was sent: it is not sent again for this. It changes here${q.qrz?.linked === false ? '' : ', and QRZ gets the new version with its next sync'}.`
    : `LoTW has not seen this QSO, so it changes in place${q.lotw.status === 'new' ? ' and uploads as corrected' : ''}${q.qrz?.linked === false ? '' : '. QRZ gets the new version with its next sync'}.`;
  return (
    <form className="card" onSubmit={save} aria-label="Edit QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={FIELD_GRID}><QsoFields v={v} set={(p) => setV((x) => ({ ...x, ...p }))} /></div>
      <div aria-live="polite" style={{ fontSize: 13, color: corrected ? '#9A3D00' : 'var(--muted)' }}>{what}</div>
      {err && <div role="alert" style={{ fontSize: 13, color: '#B0001A' }}>{err}</div>}
      <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
        <button className="btn" type="button" onClick={onCancel}>Cancel</button>
        <button className="btn bp" type="submit" disabled={busy || !n}>{busy ? 'Saving…' : corrected ? 'Save as a corrected QSO' : 'Save'}</button>
      </div>
    </form>
  );
}
