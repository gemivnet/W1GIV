// Rigs: the station's real rig inventory (database), with live frequency, mode, S meter, power and SWR from hamlib's
// rigctld (usually on the shack Pi) for rigs set to control = rigctld. Manual rigs are logged by name.
import { useRef, useState, type FormEvent } from 'react';
import { useLoad } from '../api';
import { PageHeader, Loading, Failed, useConfirm, useNotes } from '../components/ui';
import { Link, useQueryState } from '../router';
import { parseMhz, parseWatts, rigsApi, rigControllable, useAllRigStates, fmtFreq, fmtS, type Rig, type RigInput, type RigState, type Antenna } from '../api/rigs';

const G = 'var(--data-green)', N = 'var(--line-strong)', Y = 'var(--data-orange)';
const tile = { background: 'var(--sunken)', borderRadius: 10, padding: '10px 12px' } as const;
const fld = { display: 'flex', flexDirection: 'column', gap: 4 } as const;
const MODES = ['USB', 'LSB', 'CW', 'CWR', 'AM', 'FM', 'RTTY', 'PKTUSB', 'PKTLSB', 'PKTFM'];

type Group = 'ctl' | 'manual' | 'acc';
const GROUPS: { key: Group; label: string; sub: string }[] = [
  { key: 'ctl', label: 'Computer controlled', sub: 'rigctld on the shack Pi' },
  { key: 'manual', label: 'Manual', sub: 'Picked when logging' },
  { key: 'acc', label: 'Accessories', sub: 'Logged as part of chain' },
];
const groupOf = (r: Rig): Group => (r.kind === 'accessory' ? 'acc' : r.control === 'rigctld' ? 'ctl' : 'manual');
const KIND: Record<string, string> = { transceiver: 'Transceiver', receiver: 'Receiver', accessory: 'Accessory' };

function listState(r: Rig, s?: RigState): { text: string; dot: string } {
  if (r.kind === 'accessory') return { text: 'Accessory', dot: N };
  if (r.control !== 'rigctld') return { text: 'Manual', dot: N };
  if (s?.unreachable) return { text: 'Server not answering', dot: Y };
  if (!r.rigctld || s?.status === 'unconfigured') return { text: 'No address', dot: Y };
  if (s?.status === 'online' && s.freq) return { text: `${fmtFreq(s.freq)}${s.mode ? ` ${s.mode}` : ''}`, dot: G };
  if (s?.status === 'offline') return { text: 'Offline', dot: N };
  return { text: 'Connecting', dot: N };
}

const shortDate = (iso: string) => new Date(iso).toLocaleDateString('en-US', { month: 'short', day: '2-digit', timeZone: 'UTC' });

interface Draft {
  name: string; maker: string; model: string; kind: string; control: string; rigctld: string; hamlibModel: string; civ: string; maxPower: string; bands: string; modes: string; channels: string; coverage: string; notes: string;
  hardware: string; firmware: string; firmwareDate: string; bootloader: string; serial: string; cable: string; serviceNotes: string;
  // the profile: what its memory channels can hold
  nameLen: string; tx: string; memModes: string; ctcss: string; dcs: string; tones: string; split: string; maxOffsetMhz: string; steps: string; scanLists: string; powers: string; programming: string;
  banks: string; bankSize: string; bankWord: string; numberFrom: string; bankInLabel: string; settings: string;
}
const blank: Draft = {
  name: '', maker: '', model: '', kind: 'transceiver', control: 'manual', rigctld: '', hamlibModel: '', civ: '', maxPower: '', bands: '', modes: '', channels: '', coverage: '', notes: '',
  hardware: '', firmware: '', firmwareDate: '', bootloader: '', serial: '', cable: '', serviceNotes: '',
  nameLen: '', tx: '', memModes: '', ctcss: '', dcs: '', tones: '', split: '', maxOffsetMhz: '', steps: '', scanLists: '', powers: '', programming: '', banks: '', bankSize: '', bankWord: '', numberFrom: '1', bankInLabel: 'yes', settings: '',
};
const yn = (v: boolean | null) => (v === null ? '' : v ? 'yes' : 'no');
const fromYn = (v: string) => (v === 'yes' ? true : v === 'no' ? false : null);
/** Channel settings as typed, one per line: "power: High, Low". */
const settingsText = (o: Record<string, string[]>) => Object.entries(o).map(([k, v]) => `${k}: ${v.join(', ')}`).join('\n');
const settingsFrom = (t: string) => Object.fromEntries(t.split('\n').map((l) => l.split(':')).filter((p) => p[0]?.trim()).map(([k, ...v]) => [k!.trim(), v.join(':').split(',').map((x) => x.trim()).filter(Boolean)]));
const toDraft = (r: Rig): Draft => ({
  name: r.name, maker: r.maker, model: r.model, kind: r.kind, control: r.control, rigctld: r.rigctld, hamlibModel: r.hamlibModel?.toString() ?? '',
  civ: r.civ, maxPower: r.maxPower?.toString() ?? '', bands: r.bands.join(', '), modes: r.modes.join(', '), channels: r.channels?.toString() ?? '', coverage: r.coverage ?? '', notes: r.notes,
  hardware: r.hardware, firmware: r.firmware, firmwareDate: r.firmwareDate, bootloader: r.bootloader, serial: r.serial, cable: r.cable, serviceNotes: r.serviceNotes,
  nameLen: r.profile.nameLen?.toString() ?? '', tx: r.profile.tx, memModes: r.profile.memModes.join(', '), ctcss: yn(r.profile.ctcss), dcs: yn(r.profile.dcs), tones: r.profile.tones.join(', '), split: yn(r.profile.split),
  maxOffsetMhz: r.profile.maxOffsetMhz?.toString() ?? '', steps: r.profile.steps.join(', '), scanLists: r.profile.scanLists?.toString() ?? '', powers: r.profile.powers, programming: r.profile.programming,
  banks: r.profile.banks, bankSize: r.profile.bankSize?.toString() ?? '', bankWord: r.profile.bankWord,
  numberFrom: String(r.profile.numberFrom ?? 1), bankInLabel: r.profile.bankInLabel === false ? 'no' : 'yes', settings: settingsText(r.profile.settings),
});
const fromDraft = (d: Draft): RigInput => ({
  name: d.name.trim(), maker: d.maker.trim(), model: d.model.trim(), kind: d.kind as Rig['kind'], control: d.control as Rig['control'], rigctld: d.rigctld.trim(),
  hamlibModel: d.hamlibModel ? Number(d.hamlibModel) : null, civ: d.civ.trim(), maxPower: d.maxPower ? Number(d.maxPower) : null,
  bands: d.bands.split(',').map((s) => s.trim()).filter(Boolean), modes: d.modes.split(',').map((s) => s.trim()).filter(Boolean),
  channels: d.channels ? Number(d.channels) : null, coverage: d.coverage.trim(), notes: d.notes,
  hardware: d.hardware.trim(), firmware: d.firmware.trim(), firmwareDate: d.firmwareDate.trim(), bootloader: d.bootloader.trim(), serial: d.serial.trim(), cable: d.cable.trim(), serviceNotes: d.serviceNotes,
  profile: {
    nameLen: d.nameLen ? Number(d.nameLen) : null, tx: d.tx.trim(), memModes: d.memModes.split(',').map((x) => x.trim()).filter(Boolean),
    ctcss: fromYn(d.ctcss), dcs: fromYn(d.dcs), tones: d.tones.split(',').map((x) => Number(x.trim())).filter((x) => x > 0), split: fromYn(d.split), maxOffsetMhz: d.maxOffsetMhz ? Number(d.maxOffsetMhz) : null,
    steps: d.steps.split(',').map((x) => Number(x.trim())).filter((x) => x > 0), scanLists: d.scanLists ? Number(d.scanLists) : null,
    powers: d.powers.trim(), programming: d.programming.trim(), banks: d.banks.trim(), bankSize: d.bankSize ? Number(d.bankSize) : null, bankWord: d.bankWord.trim(),
    numberFrom: d.numberFrom === '0' ? 0 : 1, bankInLabel: d.bankInLabel !== 'no',
    settings: settingsFrom(d.settings),
  },
});

function RigForm({ title, initial, onCancel, onSave, focus = 'name' }: { title: string; initial: Draft; onCancel: () => void; onSave: (d: Draft) => Promise<void>; focus?: keyof Draft }) {
  const [d, setD] = useState(initial);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const set = (k: keyof Draft) => (e: { target: { value: string } }) => setD({ ...d, [k]: e.target.value });
  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true); setErr('');
    try { await onSave(d); } catch (x) { setErr((x as Error).message); } finally { setBusy(false); }
  }
  const input = (k: keyof Draft, label: string, ph = '', extra: object = {}) => (
    <label style={{ ...fld, flex: '1 1 140px' }}><span className="ss-label">{label}</span><input className="ss-input" value={d[k]} onChange={set(k)} placeholder={ph} autoFocus={k === focus} {...extra} /></label>
  );
  return (
    <form className="ss-panel" style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 10 }} onSubmit={submit}>
      <h2>{title}</h2>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        {input('name', 'Name', 'Yaesu FT-101E')}
        {input('maker', 'Maker', 'Yaesu')}
        {input('model', 'Model', 'FT-101E')}
      </div>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        <label style={{ ...fld, flex: '1 1 140px' }}><span className="ss-label">Kind</span>
          <select className="ss-input" value={d.kind} onChange={set('kind')}><option value="transceiver">Transceiver</option><option value="receiver">Receiver</option><option value="accessory">Accessory</option></select></label>
        <label style={{ ...fld, flex: '1 1 140px' }}><span className="ss-label">Control</span>
          <select className="ss-input" value={d.control} onChange={set('control')}><option value="rigctld">Computer</option><option value="manual">Manual</option><option value="none">None</option></select></label>
        {input('maxPower', 'Max power (W)', '100', { inputMode: 'decimal' })}
      </div>
      {d.control === 'rigctld' && (
        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          {input('rigctld', 'rigctld address', 'shack-pi.lan:4532')}
          {input('hamlibModel', 'Hamlib model', '3070', { inputMode: 'numeric' })}
          {input('civ', 'Serial / CI-V', 'CI-V 88h, 19200 baud')}
        </div>
      )}
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        {input('bands', 'Bands', '80m, 40m, 20m')}
        {input('modes', 'Modes', 'SSB, CW')}
        {input('channels', 'Memory channels', '99', { inputMode: 'numeric' })}
      </div>
      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
        {input('coverage', 'Receives (MHz)', '0.03-199.999, 400-470')}
        {input('tx', 'Transmits (MHz)', '144-148, 420-450')}
      </div>
      <details open={!!(d.nameLen || d.memModes || d.banks)}>
        <summary className="ss-label" style={{ cursor: 'pointer', padding: '4px 0' }}>Profile: what its channels can hold</summary>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, paddingTop: 8 }}>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {input('nameLen', 'Name length', '10', { inputMode: 'numeric' })}
            {input('memModes', 'Modes a channel stores', 'FM, NFM, AM, USB')}
            {input('steps', 'Steps (kHz)', '2.5, 5, 12.5, 25')}
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {(['ctcss', 'dcs', 'split'] as const).map((k) => (
              <label key={k} style={{ ...fld, flex: '1 1 100px' }}><span className="ss-label">{k === 'ctcss' ? 'CTCSS' : k === 'dcs' ? 'DCS' : 'Split TX'}</span>
                <select className="ss-input" value={d[k]} onChange={set(k)}><option value="">Not known</option><option value="yes">Yes</option><option value="no">No</option></select></label>
            ))}
            {input('maxOffsetMhz', 'Largest offset (MHz)', '10', { inputMode: 'decimal' })}
          </div>
          {d.ctcss === 'yes' && (
            <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
              {input('tones', 'CTCSS tones it has (empty: all 50)', '67.0, 71.9, 74.4')}
            </div>
          )}
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {input('banks', 'Banks', 'A-E')}
            {input('bankSize', 'Channels per bank', '99', { inputMode: 'numeric' })}
            {input('bankWord', 'Maker\'s word for bank', 'memory group')}
            {input('scanLists', 'Scan lists', '3', { inputMode: 'numeric' })}
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            <label style={{ ...fld, flex: '1 1 160px' }}><span className="ss-label">First channel shows as</span>
              <select className="ss-input" value={d.numberFrom} onChange={set('numberFrom')}><option value="1">1 (001)</option><option value="0">0 (000)</option></select></label>
            <label style={{ ...fld, flex: '1 1 220px' }}><span className="ss-label">The radio shows a channel as</span>
              <select className="ss-input" value={d.bankInLabel} onChange={set('bankInLabel')} disabled={!d.banks.trim()}><option value="yes">Bank and number (A23)</option><option value="no">Plain number (345)</option></select></label>
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {input('powers', 'Power levels', 'High 5 W, Low 1 W')}
            {input('programming', 'How channels get in', 'CHIRP, CI-V, front panel only')}
          </div>
          <label style={fld}><span className="ss-label">Channel settings (one per line: name: value, value)</span>
            <textarea className="ss-input" rows={3} value={d.settings} onChange={set('settings')} placeholder={'power: High, Low\nscanLists: 1, 2, 3, 1+2'} style={{ height: 'auto', fontFamily: 'inherit' }} /></label>
        </div>
      </details>
      <details open={!!(d.firmware || d.hardware || d.serial)}>
        <summary className="ss-label" style={{ cursor: 'pointer', padding: '4px 0' }}>For reference: hardware and firmware</summary>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, paddingTop: 8 }}>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {input('hardware', 'Hardware', 'board or revision')}
            {input('firmware', 'Firmware', 'name and version')}
            {input('firmwareDate', 'Flashed', 'YYYY-MM-DD')}
          </div>
          <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
            {input('bootloader', 'Bootloader', '')}
            {input('serial', 'Serial number', '')}
            {input('cable', 'Programming cable and port', '')}
          </div>
          <label style={fld}><span className="ss-label">Service notes</span><textarea className="ss-input" rows={2} value={d.serviceNotes} onChange={set('serviceNotes')} style={{ height: 'auto', fontFamily: 'inherit' }} /></label>
        </div>
      </details>
      <label style={fld}><span className="ss-label">Notes</span><input className="ss-input" value={d.notes} onChange={set('notes')} /></label>
      {err && <div role="alert" style={{ fontSize: 12, color: 'var(--bad-ink)' }}>{err}</div>}
      <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
        <button type="button" className="ss-btn" onClick={onCancel}>Cancel</button>
        <button type="submit" className="ss-btn ss-btn-primary" disabled={!d.name.trim() || busy}>{busy ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  );
}

function Tune({ rig, state }: { rig: Rig; state: RigState }) {
  const [f, setF] = useState('');
  // '' = keep the radio's mode: a mode remembered from when the page opened must not be sent with every change
  const [m, setM] = useState('');
  const [w, setW] = useState('');
  const [msg, setMsg] = useState('');
  const [note, setNote] = useState('');
  async function go(e: FormEvent) {
    e.preventDefault();
    const mhz = f.trim() ? parseMhz(f) : null;
    if (f.trim() && mhz === null) { setMsg(`"${f}" is not a frequency: type it in MHz, like 14.074`); return; }
    const watts = w.trim() ? parseWatts(w) : null;
    if (w.trim() && watts === null) { setMsg(`"${w}" is not a power: type watts, like 9.1`); return; }
    if (mhz === null && !m && watts === null) { setMsg('Type a frequency, pick a mode or type a power.'); return; }
    try {
      if (mhz === null && !m && watts !== null && state.ptt) setNote(`${watts} W goes in when the transmission ends.`);
      const st = mhz === null && !m && watts !== null ? await rigsApi.setPower(rig.id, watts) : await rigsApi.set(rig.id, { ...(mhz !== null ? { freq: Math.round(mhz * 1e6) } : {}), ...(m ? { mode: m } : {}), ...(watts !== null ? { power: watts } : {}) });
      setMsg(''); setNote(st.notice ?? ''); setF(''); setW(''); setM('');
    } catch (x) { setMsg((x as Error).message); setNote(''); }
  }
  return (
    <form onSubmit={go} style={{ display: 'flex', gap: 8, alignItems: 'flex-end', flexWrap: 'wrap' }}>
      <label style={{ ...fld, flex: '1 1 120px' }}><span className="ss-label">Tune to (MHz)</span><input className="ss-input m" inputMode="decimal" value={f} onChange={(e) => setF(e.target.value)} placeholder="14.074" /></label>
      <label style={{ ...fld, flex: '0 1 110px' }}><span className="ss-label">Mode</span>
        <select className="ss-input" value={m} onChange={(e) => setM(e.target.value)}>
          <option value="">{state.mode ? `Keep ${state.mode}` : 'Keep'}</option>
          {MODES.map((x) => <option key={x}>{x}</option>)}
        </select></label>
      {rig.maxPower ? <label style={{ ...fld, flex: '0 1 90px' }}><span className="ss-label">Power (W)</span><input className="ss-input m" inputMode="decimal" value={w} onChange={(e) => setW(e.target.value.replace(/[^0-9.,]/g, ''))} placeholder={state.power !== undefined ? String(state.power) : `1-${rig.maxPower}`} /></label> : null}
      <button type="submit" className="ss-btn">Set</button>
      {msg && <span role="alert" style={{ fontSize: 12, color: 'var(--bad-ink)', flexBasis: '100%' }}>{msg}</span>}
      {note && !msg && <span role="status" style={{ fontSize: 12, color: 'var(--muted)', flexBasis: '100%' }}>{note}</span>}
    </form>
  );
}

export default function Rigs() {
  const rigs = useLoad(rigsApi.list);
  const ants = useLoad(rigsApi.antennas);
  const live = useAllRigStates();
  const [picked, setPicked] = useQueryState('rig', '');
  const setSel = (id: number | null) => setPicked(id === null ? '' : String(id));
  const confirm = useConfirm(), say = useNotes();
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<false | 'name' | 'rigctld'>(false);
  const [presetEdit, setPresetEdit] = useState<{ antennaId: string; power: string } | null>(null);
  const detail = useRef<HTMLElement>(null);

  if (rigs.error) return <><PageHeader title="Rigs" /><Failed error={rigs.error} retry={rigs.reload} /></>;
  if (!rigs.data) return <><PageHeader title="Rigs" /><Loading /></>;
  const list = rigs.data;
  const antennas: Antenna[] = ants.data ?? [];
  const sel = list.find((r) => String(r.id) === picked) ?? list.find((r) => r.active) ?? list[0];
  const st = sel ? live[sel.id] : undefined;

  // Controllable means the server can actually reach it: rigctld with an address. One set to rigctld without one is not yet.
  const controllable = list.filter((r) => r.kind !== 'accessory' && rigControllable(r)).length;
  const noAddress = list.filter((r) => groupOf(r) === 'ctl' && !rigControllable(r)).length;
  const manual = list.filter((r) => groupOf(r) === 'manual').length;
  const accCount = list.filter((r) => groupOf(r) === 'acc').length;

  function pick(id: number) {
    setSel(id); setEditing(false); setPresetEdit(null);
    if (window.matchMedia('(max-width: 820px)').matches) requestAnimationFrame(() => detail.current?.scrollIntoView({ behavior: 'smooth', block: 'start' }));
  }
  async function act(fn: () => Promise<unknown>, done?: string) {
    try { await fn(); if (done) say(done, { tone: 'ok' }); rigs.reload(); } catch (e) { say((e as Error).message, { tone: 'bad' }); }
  }
  async function remove(r: Rig) {
    if (!(await confirm({ title: `Remove ${r.name}?`, body: 'Its memory channel plan goes with it. Contacts made with it stay in the log. This cannot be undone.', action: 'Remove', danger: true }))) return;
    await act(() => rigsApi.remove(r.id), `${r.name} removed.`);
    setSel(null);
  }

  const status = !sel ? null
    : sel.kind === 'accessory' ? <span className="ss-tag">Accessory</span>
    : sel.control !== 'rigctld' ? <span className="ss-tag">Manual · not controlled</span>
    : !sel.rigctld || st?.status === 'unconfigured' ? <button type="button" className="ss-tag ss-warn" title="Open the Edit form to enter the rigctld address" style={{ border: 0, cursor: 'pointer', font: 'inherit', fontSize: 12, fontWeight: 500 }} onClick={() => { setEditing('rigctld'); setAdding(false); requestAnimationFrame(() => detail.current?.scrollIntoView({ behavior: 'smooth', block: 'start' })); }}>Set its address</button>
    : st?.unreachable ? <span className="ss-tag ss-warn" role="alert">Server not answering, this is the last reading</span>
    : st?.status === 'online' ? <span className="ss-tag ss-good">{st.ptt ? 'Transmitting' : 'Live · polled every second'}</span>
    : st?.status === 'offline' ? <span className="ss-tag ss-warn">Offline</span>
    : <span className="ss-tag">Connecting</span>;

  const can: { label: string; ok: boolean }[] = !sel ? []
    : sel.control === 'rigctld' && st?.status === 'online' ? [
      { label: 'Read / set freq', ok: true }, { label: st.mode ? 'Read / set mode' : 'No mode read', ok: !!st.mode },
      { label: st.strength !== undefined ? 'S-meter read' : 'No S-meter read', ok: st.strength !== undefined },
      { label: st.powerLevel !== undefined ? 'Power read' : 'No power read', ok: st.powerLevel !== undefined },
      { label: st.swr !== undefined ? 'SWR read' : 'No SWR read', ok: st.swr !== undefined },
    ]
    : sel.control === 'rigctld' ? [{ label: 'Freq and mode once rigctld answers', ok: false }]
    : sel.kind === 'accessory' ? [{ label: 'Logged as part of the chain', ok: true }]
    : [{ label: 'Logged by name', ok: true }, { label: 'No freq read', ok: false }, { label: 'No mode read', ok: false }, { label: 'No power read', ok: false }];

  const conn: [string, string, boolean?][] = !sel ? [] : [
    ['Control', sel.control === 'rigctld' ? 'rigctld (hamlib)' : sel.control === 'manual' ? 'Manual' : 'None'],
    ...(sel.control === 'rigctld' ? [
      ['rigctld', sel.rigctld || 'Not set', !!sel.rigctld] as [string, string, boolean],
      ['Hamlib model', sel.hamlibModel?.toString() ?? 'Not set', true] as [string, string, boolean],
    ] : []),
    ...(sel.civ ? [['Serial / CI-V', sel.civ] as [string, string]] : []),
    ...(sel.maxPower ? [['Max power', `${sel.maxPower} W`, true] as [string, string, boolean]] : []),
    ...(sel.bands.length ? [['Bands', sel.bands.join(' ')] as [string, string]] : []),
    ...(sel.modes.length ? [['Modes', sel.modes.join(' ')] as [string, string]] : []),
    ...(sel.channels ? [['Memories', `${sel.channels} channels`, true] as [string, string, boolean]] : []),
    ...(sel.coverage ? [['Receives', `${sel.coverage} MHz`, true] as [string, string, boolean]] : []),
    ...(sel.profile.tx ? [['Transmits', `${sel.profile.tx} MHz`, true] as [string, string, boolean]] : []),
    ...(sel.profile.banks ? [['Banks', `${sel.profile.banks.split(',')[0]}-${sel.profile.banks.split(',').pop()} of ${sel.profile.bankSize}${sel.profile.bankWord ? ` (${sel.profile.bankWord})` : ''}`] as [string, string]] : []),
    ...(sel.profile.nameLen !== null ? [['Channel names', sel.profile.nameLen ? `${sel.profile.nameLen} characters` : 'None', true] as [string, string, boolean]] : []),
    ...(sel.profile.memModes.length ? [['Channel modes', sel.profile.memModes.join(' ')] as [string, string]] : []),
    ...([['CTCSS', sel.profile.ctcss], ['DCS', sel.profile.dcs], ['Split TX', sel.profile.split]] as const).filter(([, v]) => v !== null).map(([k, v]) => [k, v ? 'Yes' : 'No'] as [string, string]),
    ...(sel.profile.scanLists ? [['Scan lists', String(sel.profile.scanLists), true] as [string, string, boolean]] : []),
    ...(sel.profile.powers ? [['Power levels', sel.profile.powers] as [string, string]] : []),
    ...(sel.profile.programming ? [['Programmed by', sel.profile.programming] as [string, string]] : []),
    ...([['Hardware', sel.hardware], ['Firmware', [sel.firmware, sel.firmwareDate && `flashed ${sel.firmwareDate}`].filter(Boolean).join(', ')], ['Bootloader', sel.bootloader], ['Serial', sel.serial], ['Cable', sel.cable], ['Service', sel.serviceNotes]] as [string, string][]).filter(([, v]) => v),
  ];
  const desc = sel ? [KIND[sel.kind], sel.maker && sel.model ? `${sel.maker} ${sel.model}` : sel.model, sel.maxPower ? `${sel.maxPower} W` : ''].filter(Boolean).join(' · ') : '';

  const liveBox = !sel ? null : sel.control === 'rigctld' && st?.status === 'online' && st.freq ? (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12, background: 'var(--sunken)', borderRadius: 12, padding: '14px 16px' }}>
      <div style={{ display: 'flex', alignItems: 'flex-end', gap: 16, flexWrap: 'wrap' }}>
        <div><div className="ss-label">Frequency</div><div className="m" style={{ fontSize: 36, fontWeight: 500, letterSpacing: '-0.02em' }}>{fmtFreq(st.freq)}</div></div>
        {st.mode && <div><div className="ss-label">Mode</div><div style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{st.mode}</div></div>}
        {st.strength !== undefined && <div><div className="ss-label">S meter</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{fmtS(st.strength)}</div></div>}
        {st.powerLevel !== undefined && <div><div className="ss-label">Power set</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{st.power !== undefined ? `${st.power} W` : `${Math.round(st.powerLevel * 100)}%`}</div></div>}
        {st.swr !== undefined && <div><div className="ss-label">SWR</div><div className="m" style={{ fontSize: 18, fontWeight: 600, paddingBottom: 4 }}>{st.swr.toFixed(1)}</div></div>}
      </div>
      <Tune key={sel.id} rig={sel} state={st} />
    </div>
  ) : (
    <div style={{ background: 'var(--sunken)', borderRadius: 12, padding: '14px 16px', fontSize: 13, color: 'var(--ink-2)', lineHeight: 1.5 }}>
      {sel.kind === 'accessory' ? 'Logged as part of the chain.'
        : sel.control !== 'rigctld' ? 'Logged by name. Frequency and mode come from the QSO.'
        : !sel.rigctld ? 'This rig is set up for rigctld but has no address yet. Edit it and enter the address and port of the computer it is plugged into, for example shack-pc.lan:4532.'
        : st?.status === 'offline' ? `rigctld at ${sel.rigctld} did not answer${st.error ? `: ${st.error}` : ''}. Check that the radio is on and the computer it is plugged into is running.`
        : `Connecting to rigctld at ${sel.rigctld}.`}
    </div>
  );

  return (
    <>
      <PageHeader title="Rigs" sub={[`${controllable} controllable`, noAddress ? `${noAddress} waiting for an address` : '', `${manual} manual`, `${accCount} ${accCount === 1 ? 'accessory' : 'accessories'}`].filter(Boolean).join(' · ')}>
        <button className="ss-btn ss-btn-primary" onClick={() => { setAdding(true); setEditing(false); }}>Add rig</button>
      </PageHeader>

      <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-start' }}>
        <section aria-label="Rig list" style={{ flex: '0 1 400px', minWidth: 'min(320px, 100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
          {adding && (
            <RigForm title="Add rig" initial={blank} onCancel={() => setAdding(false)}
              onSave={async (d) => { const r = await rigsApi.create(fromDraft(d)); setAdding(false); setSel(r.id); say(`${r.name} added.`, { tone: 'ok' }); rigs.reload(); }} />
          )}
          {GROUPS.map((g) => {
            const rows = list.filter((r) => groupOf(r) === g.key);
            if (!rows.length) return null;
            return (
              <div key={g.key} className="ss-panel" style={{ overflow: 'hidden' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '10px 14px', background: 'var(--sunken)', borderBottom: '1px solid var(--line)' }}>
                  <span className="ss-label">{g.label}</span><div style={{ flex: 1 }} /><span style={{ fontSize: 12, color: 'var(--muted)' }}>{g.sub}</span>
                </div>
                {rows.map((r) => {
                  const ls = listState(r, live[r.id]);
                  const sub = [r.model && r.model !== r.name ? r.model : '', r.control === 'rigctld' ? r.rigctld || 'rigctld, no address' : '', r.bands.slice(0, 4).join(' ')].filter(Boolean).join(' · ') || KIND[r.kind];
                  return (
                    <a key={r.id} href={`#rig-${r.id}`} aria-current={r.id === sel?.id ? 'true' : undefined} onClick={(e) => { e.preventDefault(); pick(r.id); }}
                      style={{ display: 'flex', alignItems: 'center', gap: 12, padding: '10px 14px', margin: 0, borderTop: '1px solid var(--line)', textDecoration: 'none', color: 'var(--ink)', background: r.id === sel?.id ? 'var(--accent-soft)' : 'transparent' }}>
                      <span style={{ width: 8, height: 8, borderRadius: '50%', flex: 'none', background: ls.dot }} aria-hidden="true" />
                      <div style={{ flex: 1, minWidth: 0 }}>
                        <div style={{ fontSize: 14, fontWeight: 600, display: 'flex', alignItems: 'center', gap: 6 }}>{r.name}{r.active && <span className="ss-tag ss-info" style={{ height: 18, fontSize: 11 }}>Active</span>}</div>
                        <div style={{ fontSize: 12, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{sub}</div>
                      </div>
                      <span className="m" style={{ fontSize: 12, color: 'var(--ink-2)' }}>{ls.text}</span>
                    </a>
                  );
                })}
              </div>
            );
          })}
        </section>

        {sel && editing ? (
          <section ref={detail} aria-label={`Edit ${sel.name}`} style={{ scrollMarginTop: 64, flex: '1 1 520px', minWidth: 0 }}>
            <RigForm key={sel.id} title={`Edit ${sel.name}`} initial={toDraft(sel)} focus={editing} onCancel={() => setEditing(false)}
              onSave={async (d) => { await rigsApi.update(sel.id, fromDraft(d)); setEditing(false); say('Saved.', { tone: 'ok' }); rigs.reload(); }} />
          </section>
        ) : sel ? (
          <section ref={detail} aria-label={sel.name} style={{ scrollMarginTop: 64, flex: '1 1 520px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <div className="ss-panel" style={{ padding: '18px 20px', display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                <div>
                  <h2 style={{ fontSize: 22, fontWeight: 700, letterSpacing: '-0.01em' }}>{sel.name}</h2>
                  <div style={{ fontSize: 13, color: 'var(--muted)' }}>{desc}</div>
                </div>
                <div style={{ flex: 1 }} />
                {status}
                {sel.kind !== 'accessory' && (sel.active
                  ? <button className="ss-btn" disabled>Active</button>
                  : <button className="ss-btn ss-btn-primary" onClick={() => act(() => rigsApi.activate(sel.id), `${sel.name} is the active rig.`)}>Make active</button>)}
                <button className="ss-btn" onClick={() => { setEditing('name'); setAdding(false); }}>Edit</button>
                <button className="ss-btn ss-btn-danger" onClick={() => void remove(sel)}>Remove</button>
              </div>
              {liveBox}
              {sel.notes && <div style={{ fontSize: 13, color: 'var(--ink-2)' }}>{sel.notes}</div>}
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(260px,1fr))', gap: 16 }}>
              <div className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <h2>Connection</h2>
                <dl className="ss-kv" style={{ gridTemplateColumns: '130px 1fr' }}>
                  {conn.flatMap(([k, v, mono]) => [<dt key={`k${k}`}>{k}</dt>, <dd key={`v${k}`} className={mono ? 'm' : undefined}>{v}</dd>])}
                </dl>
              </div>
              <div className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 12 }}>
                <h2>Can do</h2>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {can.map((c) => <span key={c.label} className={c.ok ? 'ss-tag ss-good' : 'ss-tag'}>{c.label}</span>)}
                </div>
                <div style={{ fontSize: 12, color: 'var(--muted)', lineHeight: 1.5 }}>Unsupported values come from your session presets when you log.</div>
              </div>
            </div>

            {sel.kind !== 'accessory' && (
              <div className="ss-panel" style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <h2>Logging presets</h2><div style={{ flex: 1 }} />
                  {presetEdit ? (
                    <>
                      <button className="ss-btn" style={{ height: 28 }} onClick={() => setPresetEdit(null)}>Cancel</button>
                      <button className="ss-btn ss-btn-primary" style={{ height: 28 }} onClick={() => act(async () => {
                        await rigsApi.update(sel.id, { preset: { antennaId: presetEdit.antennaId ? Number(presetEdit.antennaId) : null, power: presetEdit.power ? Number(presetEdit.power) : null } });
                        setPresetEdit(null);
                      }, 'Presets saved.')}>Save</button>
                    </>
                  ) : <button className="ss-btn" style={{ height: 28 }} onClick={() => setPresetEdit({ antennaId: sel.preset.antennaId?.toString() ?? '', power: sel.preset.power?.toString() ?? '' })}>Edit</button>}
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(140px,1fr))', gap: 10 }}>
                  {presetEdit ? (
                    <>
                      <label style={{ ...tile, ...fld }}><span className="ss-label">Antenna</span>
                        <select className="ss-input" style={{ height: 30, fontSize: 13 }} value={presetEdit.antennaId} onChange={(e) => setPresetEdit({ ...presetEdit, antennaId: e.target.value })}>
                          <option value="">None</option>{antennas.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
                        </select></label>
                      <label style={{ ...tile, ...fld }}><span className="ss-label">Power (W)</span>
                        <input className="ss-input m" style={{ height: 30, fontSize: 13 }} inputMode="decimal" value={presetEdit.power} onChange={(e) => setPresetEdit({ ...presetEdit, power: e.target.value })} /></label>
                    </>
                  ) : (
                    <>
                      <div style={tile}><div className="ss-label">Antenna</div><div style={{ fontSize: 14, fontWeight: 600 }}>{sel.preset.antennaId !== null && sel.preset.antenna ? <Link to={`/antenna-lab?antenna=${sel.preset.antennaId}`} title="Its NanoVNA scans">{sel.preset.antenna}</Link> : 'None'}</div></div>
                      <div style={tile}><div className="ss-label">Power</div><div className="m" style={{ fontSize: 14, fontWeight: 600 }}>{sel.preset.power ? `${sel.preset.power} W` : 'Not set'}</div></div>
                    </>
                  )}
                  <div style={tile}><div className="ss-label">QSOs</div><div className="m" style={{ fontSize: 14, fontWeight: 600 }}>{sel.qsos.count.toLocaleString('en-US')}{sel.qsos.last ? ` · last ${shortDate(sel.qsos.last)}` : ''}</div></div>
                </div>
              </div>
            )}
          </section>
        ) : <div className="ss-panel ss-empty" style={{ flex: '1 1 520px' }}>No rigs yet. Add one, or send your inventory to POST /api/rigs/import.</div>}
      </div>
    </>
  );
}
