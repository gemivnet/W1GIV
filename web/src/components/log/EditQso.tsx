// Change a QSO. One LoTW has not been sent changes in place, and so does one whose LoTW match the change leaves alone
// (same call, band and kind of mode, within 30 minutes). Any other change of those makes a corrected QSO. The form
// says which, before saving.
import { useState, type FormEvent } from 'react';
import { api, type Qso, type QsoEdit } from '../../api';
import { confirmAsk } from '../ui';
import { parseMhz } from '../../api/rigs';
import { FIELD_GRID, parseTime, QsoFields, type Values } from './fields';

export const sentToLotw = (q: Qso) => q.lotw.sent ?? (!!q.lotw.uploadedAt || q.lotw.status === 'uploaded' || q.lotw.status === 'in_lotw');
/** How LoTW pairs modes (src/qso.ts). */
const kind = (m: string) => (m === 'CW' ? 'CW' : /^(SSB|USB|LSB|AM|FM|DIGITALVOICE|C4FM|DMR|DSTAR|FREEDV)$/.test(m) ? 'PHONE' : /^(SSTV|ATV|FAX)$/.test(m) ? 'IMAGE' : 'DATA');
/** LoTW's copy still matches after this edit, so a sent QSO changes in place. */
export function keepsMatch(q: Qso, e: QsoEdit): boolean {
  const was = q.fields.APP_W1GIV_SENT_TS ?? q.time;
  return (e.call === undefined || e.call === q.call) && (e.band === undefined || e.band === q.band)
    && (e.mode === undefined || kind(e.mode) === kind(q.submode || q.mode))
    && (e.time === undefined || Math.abs(Date.parse(e.time) - Date.parse(was)) <= 30 * 60_000);
}

/** What changed, as the server's edit: an untouched time (shown to the minute) must not move the QSO. */
export function changes(before: Values, v: Values): QsoEdit {
  const e: QsoEdit = {};
  for (const k of ['call', 'band', 'mode', 'rstSent', 'rstRcvd', 'grid', 'name', 'qth', 'comment', 'state', 'power', 'rig', 'antenna'] as const) if (v[k] !== before[k]) e[k] = v[k];
  if (v.freq !== before.freq) { const mhz = parseMhz(v.freq); e.freq = mhz ? String(mhz) : v.freq; }
  const time = parseTime(v.time) || v.time;
  if (v.date !== before.date || time !== before.time) e.time = `${v.date}T${time.length === 5 ? `${time}:00` : time}Z`;
  return e;
}

export function EditQso({ q, archive, onDone, onCancel }: { q: Qso; /** It was made from an archived station. */ archive?: boolean; onDone: (r: { id: number; busted?: number }) => void; onCancel: () => void }) {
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
  const corrected = core && sent && !keepsMatch(q, e);
  const refused = corrected && !!archive, loses = corrected && q.lotw.confirmed;

  async function save(ev: FormEvent) {
    ev.preventDefault(); setErr('');
    if (!n) { onCancel(); return; }
    if (e.time !== undefined && (!v.date || !parseTime(v.time))) { setErr('Give the UTC date and time.'); return; }
    if (corrected && !(await confirmAsk({ title: 'Save as a corrected QSO?', danger: loses, body: `${loses ? 'You lose this confirmation: LoTW confirmed the old version, and the new one starts over. ' : ''}LoTW keeps the old version for good. The corrected contact with ${v.call} is added as a new QSO, which uploads, and this one is marked busted.`, action: 'Save corrected' }))) return;
    setBusy(true);
    try { onDone(await api.editQso(q, loses ? { ...e, loseConfirmation: true } : e)); } catch (x) { setErr(`Not saved: ${(x as Error).message}`); } finally { setBusy(false); }
  }
  const what = !n ? 'Nothing changed yet.'
    : refused ? 'LoTW has this QSO from an archived station, and a corrected one could not be sent. The call, band, mode and time stay as they are.'
    : loses ? 'LoTW has confirmed this QSO. Saving this gives that confirmation up: the corrected contact is added as a new QSO, which uploads, and this one is marked busted.'
    : corrected ? 'LoTW already has the old version and keeps it. Saving adds the corrected contact as a new QSO, which uploads, and marks this one busted so it stops counting. QRZ drops the old one and gets the new one.'
    : sent ? `LoTW keeps what it was sent: it is not sent again for this, and its match there is not affected. It changes here${q.qrz?.linked === false ? '' : ', and QRZ gets the new version with its next sync'}.`
    : `LoTW has not seen this QSO, so it changes in place${q.lotw.status === 'new' ? ' and uploads as corrected' : ''}${q.qrz?.linked === false ? '' : '. QRZ gets the new version with its next sync'}.`;
  return (
    <form className="ss-panel" onSubmit={save} aria-label="Edit QSO" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div style={FIELD_GRID}><QsoFields v={v} set={(p) => setV((x) => ({ ...x, ...p }))} /></div>
      <div aria-live="polite" style={{ fontSize: 13, color: corrected ? 'var(--warn-ink)' : 'var(--muted)' }}>{what}</div>
      {err && <div role="alert" style={{ fontSize: 13, color: 'var(--bad-ink)' }}>{err}</div>}
      <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
        <button className="ss-btn" type="button" onClick={onCancel}>Cancel</button>
        <button className="ss-btn ss-btn-primary" type="submit" disabled={busy || !n || refused}>{busy ? 'Saving…' : corrected ? 'Save as a corrected QSO' : 'Save'}</button>
      </div>
    </form>
  );
}
