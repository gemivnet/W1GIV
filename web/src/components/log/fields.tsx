// The boxes of a QSO, shared by adding one and changing one.
import { type CSSProperties, type ReactNode } from 'react';
import { useLoad } from '../../api';
import { parseMhz, rigsApi } from '../../api/rigs';
import { bandName as bandLabel } from './list';

/** The ADIF bands and their edges in MHz (the server's table is src/qso.ts). */
export const BAND_EDGES: [string, number, number][] = [
  ['160M', 1.8, 2], ['80M', 3.5, 4], ['60M', 5.06, 5.45], ['40M', 7, 7.3], ['30M', 10.1, 10.15], ['20M', 14, 14.35], ['17M', 18.068, 18.168],
  ['15M', 21, 21.45], ['12M', 24.89, 24.99], ['10M', 28, 29.7], ['6M', 50, 54], ['4M', 70, 71], ['2M', 144, 148], ['1.25M', 222, 225],
  ['70CM', 420, 450], ['33CM', 902, 928], ['23CM', 1240, 1300], ['13CM', 2300, 2450], ['9CM', 3300, 3500], ['6CM', 5650, 5925], ['3CM', 10000, 10500],
];
export const bandOfMhz = (mhz: number) => BAND_EDGES.find(([, lo, hi]) => mhz >= lo && mhz <= hi)?.[0] ?? '';
/** Modes to pick from; the server files each one under its ADIF mode and submode. */
export const MODE_LIST = ['USB', 'LSB', 'CW', 'AM', 'FM', 'FT8', 'FT4', 'RTTY', 'PSK31', 'JS8', 'JT65', 'Q65', 'MSK144', 'FST4', 'OLIVIA', 'SSTV', 'DMR', 'C4FM', 'DSTAR', 'FREEDV', 'SSB'];
/** The usual report for a mode, filled in when a QSO is added. */
export const usualRst = (m: string) => (m === 'CW' || m === 'RTTY' ? '599' : /^(USB|LSB|SSB|AM|FM|DMR|C4FM|DSTAR|FREEDV)$/.test(m) ? '59' : '');

/** "1432", "932" and "14:32" as "14:32" (seconds kept); '' when it is not a time. */
export function parseTime(text: string): string {
  const t = text.trim();
  const m = /^(\d{1,2}):?(\d{2})(?::?(\d{2}))?$/.exec(t);
  if (!m || Number(m[1]) > 23 || Number(m[2]) > 59 || Number(m[3] ?? 0) > 59) return '';
  return `${m[1]!.padStart(2, '0')}:${m[2]}${m[3] ? `:${m[3]}` : ''}`;
}
/** A UTC date and time as the local day and hour, for "that was Tue evening here". */
export function localWords(date: string, time: string): string {
  const d = new Date(`${date}T${time.length === 5 ? `${time}:00` : time}Z`);
  return Number.isNaN(d.getTime()) ? '' : d.toLocaleString('en-US', { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

export interface Values {
  call: string; date: string; time: string; band: string; mode: string; freq: string; rstSent: string; rstRcvd: string; grid: string;
  name: string; qth: string; state: string; comment: string; power: string; rig: string; antenna: string;
}
export const BLANK: Values = { call: '', date: '', time: '', band: '', mode: '', freq: '', rstSent: '', rstRcvd: '', grid: '', name: '', qth: '', state: '', comment: '', power: '', rig: '', antenna: '' };

const label = (text: string, input: ReactNode, style?: CSSProperties) => (
  <label style={{ display: 'flex', flexDirection: 'column', gap: 5, minWidth: 0, ...style }}><span className="ss-label">{text}</span>{input}</label>
);
const pick = (values: string[], now: string) => (now && !values.includes(now) ? [now, ...values] : values);

/** My rig, power and antenna. `defaults`: what the station fills in when a box is left alone. */
export function MineFields({ v, set, defaults }: { v: Pick<Values, 'rig' | 'power' | 'antenna'>; set: (p: Partial<Values>) => void; defaults?: { rig: string; antenna: string } }) {
  const rigs = useLoad(() => rigsApi.list().catch(() => []));
  const ants = useLoad(() => rigsApi.antennas().catch(() => []));
  const rigNames = (rigs.data ?? []).filter((r) => r.kind === 'transceiver').map((r) => ({ value: r.model || r.name, text: r.name }));
  return (
    <>
      {label('Rig', <select className="ss-input" value={v.rig} onChange={(e) => set({ rig: e.target.value })}>
        <option value="">{defaults?.rig ? `${defaults.rig} (station)` : 'Station\'s own'}</option>
        {v.rig && !rigNames.some((r) => r.value === v.rig) && <option value={v.rig}>{v.rig}</option>}
        {rigNames.map((r) => <option key={`${r.value} ${r.text}`} value={r.value}>{r.text}</option>)}
      </select>)}
      {label('Power, W', <input className="ss-input m" inputMode="decimal" value={v.power} onChange={(e) => set({ power: e.target.value })} />)}
      {label('Antenna', <select className="ss-input" value={v.antenna} onChange={(e) => set({ antenna: e.target.value })}>
        <option value="">{defaults?.antenna ? `${defaults.antenna} (station)` : 'Station\'s own'}</option>
        {pick([...new Set((ants.data ?? []).map((a) => a.name))], v.antenna).map((a) => <option key={a}>{a}</option>)}
      </select>)}
    </>
  );
}

/** Every box. `defaults` as in MineFields. */
export function QsoFields({ v, set, defaults, autoFocus }: { v: Values; set: (p: Partial<Values>) => void; defaults?: { rig: string; antenna: string }; autoFocus?: boolean }) {
  const text = (k: keyof Values, name: string, extra: React.InputHTMLAttributes<HTMLInputElement> = {}, style?: CSSProperties, cls = 'ss-input') =>
    label(name, <input className={cls} autoComplete="off" value={v[k]} onChange={(e) => set({ [k]: e.target.value })} {...extra} />, style);
  const setFreq = (t: string) => { const mhz = parseMhz(t), b = mhz ? bandOfMhz(mhz) : ''; set(b ? { freq: t, band: b } : { freq: t }); };
  const setBand = (b: string) => { const mhz = parseMhz(v.freq); set(mhz && bandOfMhz(mhz) !== b ? { band: b, freq: '' } : { band: b }); };
  const t = parseTime(v.time), local = v.date && t ? localWords(v.date, t) : '';
  const badTime = v.time.trim().length >= 4 && !t;
  return (
    <>
      {text('call', 'Callsign', { autoFocus, spellCheck: false, onChange: (e) => set({ call: e.target.value.toUpperCase().replace(/\s/g, '') }) }, { gridColumn: 'span 2' }, 'ss-input m')}
      {text('date', 'UTC date', { type: 'date', style: { padding: '0 8px' } }, undefined, 'ss-input m')}
      {label('UTC time', <input className="ss-input m" autoComplete="off" inputMode="numeric" placeholder="14:32" value={v.time} aria-invalid={badTime}
        onChange={(e) => set({ time: e.target.value })} onBlur={() => { if (t && t !== v.time) set({ time: t }); }} />)}
      <div style={{ gridColumn: '1 / -1', fontSize: 12, color: badTime ? 'var(--warn-ink)' : 'var(--muted)', marginTop: -6 }}>
        {badTime ? 'Time as 14:32, in UTC.' : local ? `${local} your time.` : 'Date and time are UTC.'}
      </div>
      {label('MHz', <input className="ss-input m" autoComplete="off" inputMode="decimal" placeholder="14.205" value={v.freq} onChange={(e) => setFreq(e.target.value)} />)}
      {label('Band', <select className="ss-input" value={v.band} onChange={(e) => setBand(e.target.value)}>
        <option value="">Pick</option>{pick(BAND_EDGES.map(([b]) => b), v.band).map((b) => <option key={b} value={b}>{bandLabel(b)}</option>)}
      </select>)}
      {label('Mode', <select className="ss-input" value={v.mode} onChange={(e) => set({ mode: e.target.value })}>
        <option value="">Pick</option>{pick(MODE_LIST, v.mode).map((m) => <option key={m}>{m}</option>)}
      </select>)}
      {text('rstSent', 'RST sent', {}, undefined, 'ss-input m')}
      {text('rstRcvd', 'RST rcvd', {}, undefined, 'ss-input m')}
      {text('name', 'Name', {}, { gridColumn: 'span 2' })}
      {text('grid', 'Grid', { spellCheck: false }, undefined, 'ss-input m')}
      {text('qth', 'QTH')}
      {text('state', 'State', { maxLength: 3, onChange: (e) => set({ state: e.target.value.toUpperCase() }) }, undefined, 'ss-input m')}
      <MineFields v={v} set={set} defaults={defaults} />
      {text('comment', 'Comment', {}, { gridColumn: '1 / -1' })}
    </>
  );
}

export const FIELD_GRID: CSSProperties = { display: 'grid', gridTemplateColumns: 'repeat(auto-fill,minmax(136px,1fr))', gap: 12, alignItems: 'start' };
