// Sample data for the Rigs screen: there is no rig control backend yet.
export type RigGroup = 'usb' | 'civ' | 'manual' | 'acc';
export type RigPower = 'live' | 'off' | 'scan' | 'manual';

export interface Rig {
  id: string;
  group: RigGroup;
  name: string;
  /** Second line in the list. */
  sub: string;
  /** Right-hand state in the list (frequency, Manual, Bypass...). */
  state: string;
  power: RigPower;
  /** Second line under the big name in the detail card. */
  desc: string;
  freq?: string;
  mode?: string;
  memory?: string;
  note: string;
  connection: [string, string, boolean?][];
  can: { label: string; ok: boolean }[];
  presets: { antenna: string; power: string; amp: string; qsos: string };
}

export const GROUPS: { key: RigGroup; label: string; sub: string }[] = [
  { key: 'usb', label: 'USB', sub: 'Own port' },
  { key: 'civ', label: 'CI-V BUS', sub: 'CT-17 · 1200 baud' },
  { key: 'manual', label: 'MANUAL', sub: 'Picked when logging' },
  { key: 'acc', label: 'ACCESSORIES', sub: 'Logged as part of chain' },
];

const civ = (addr: string, extra: [string, string, boolean?][] = []): [string, string, boolean?][] => [
  ['Interface', 'Shared CI-V bus (CT-17)'], ['Port', '/dev/ttyUSB1', true], ['CI-V address', addr, true], ['Baud', '1200', true],
  ['Transceive', 'On'], ['Bus share', 'Polled only while active'], ...extra,
];
const manualConn: [string, string, boolean?][] = [['Interface', 'None'], ['Control', 'Not computer controlled'], ['Logging', 'Picked from the rig list']];
const manualCan = [{ label: 'Logged by name', ok: true }, { label: 'No freq read', ok: false }, { label: 'No mode read', ok: false }, { label: 'No power read', ok: false }];

export const RIGS: Rig[] = [
  {
    id: 'ic7100', group: 'usb', name: 'Icom IC-7100', sub: 'USB audio + CI-V · /dev/ttyUSB0', state: '14.205.00 USB', power: 'live',
    desc: 'HF/VHF/UHF all-mode · 100 W · main station rig', freq: '14.205.00', mode: 'USB', memory: 'VFO A',
    note: 'Power and S-meter are read from the rig.',
    connection: [['Interface', 'USB (built-in CI-V + audio codec)'], ['Port', '/dev/ttyUSB0', true], ['CI-V address', '88h', true], ['Baud', '19200', true], ['Transceive', 'On'], ['Bus share', 'Own port, always polled']],
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'S-meter read', ok: true }, { label: 'Power read / set', ok: true }, { label: 'USB audio', ok: true }],
    presets: { antenna: 'G5RV Jr', power: '100 W', amp: 'IC-2KL (bypass)', qsos: '1,412 · last Dec 08' },
  },
  {
    id: 'ic735', group: 'civ', name: 'Icom IC-735', sub: 'Address 04h', state: '7.030.00 CW', power: 'live',
    desc: 'HF all-mode · 100 W · compact 1980s rig', freq: '7.030.00', mode: 'CW', memory: 'CH 3',
    note: "Power is set on the front panel; this rig can't report it.",
    connection: civ('04h'),
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'No S-meter read', ok: false }, { label: 'No power read', ok: false }],
    presets: { antenna: 'G5RV Jr', power: '100 W', amp: 'None', qsos: '214 · last Dec 05' },
  },
  {
    id: 'ic275h', group: 'civ', name: 'Icom IC-275H', sub: 'Address 10h · 2 m', state: '144.200.00 USB', power: 'live',
    desc: '2 m all-mode · 100 W · vintage x75 stack', freq: '144.200.00', mode: 'USB', memory: 'CH 12',
    note: "Power is set on the front panel; this rig can't report it.",
    connection: civ('10h'),
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'Satellite uplink', ok: true }, { label: 'No S-meter read', ok: false }, { label: 'No power read', ok: false }],
    presets: { antenna: '2m/70 vertical', power: '25 W', amp: 'None', qsos: '96 · last Dec 08' },
  },
  {
    id: 'ic475h', group: 'civ', name: 'Icom IC-475H', sub: 'Address 14h · 70 cm', state: '432.100.00 USB', power: 'live',
    desc: '70 cm all-mode · 75 W · vintage x75 stack', freq: '432.100.00', mode: 'USB', memory: 'CH 4',
    note: "Power is set on the front panel; this rig can't report it.",
    connection: civ('14h'),
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'Satellite downlink', ok: true }, { label: 'No S-meter read', ok: false }, { label: 'No power read', ok: false }],
    presets: { antenna: '2m/70 vertical', power: '25 W', amp: 'None', qsos: '41 · last Nov 29' },
  },
  {
    id: 'ic1275a', group: 'civ', name: 'Icom IC-1275A', sub: 'Address 18h · 23 cm', state: 'Powered off', power: 'off',
    desc: '23 cm all-mode · 10 W · vintage x75 stack',
    note: 'Not answering on the bus. Turn it on and rescan.',
    connection: civ('18h'),
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'No S-meter read', ok: false }, { label: 'No power read', ok: false }],
    presets: { antenna: '23cm loop yagi', power: '10 W', amp: 'None', qsos: '7 · last Sep 14' },
  },
  {
    id: 'icr7100', group: 'civ', name: 'Icom IC-R7100', sub: 'Address 34h · receiver', state: 'Scanning', power: 'scan',
    desc: '25 MHz to 2 GHz receiver · scan banks from Memories', freq: '118.700.00', mode: 'AM', memory: 'Bank B',
    note: 'Receive only. Driven by the Scanner screen while scanning.',
    connection: civ('34h'),
    can: [{ label: 'Read / set freq', ok: true }, { label: 'Read / set mode', ok: true }, { label: 'Memory read / write', ok: true }, { label: 'S-meter read', ok: true }, { label: 'Receive only', ok: false }],
    presets: { antenna: 'Discone', power: 'RX', amp: 'None', qsos: '0' },
  },
  { id: 'kwm2a', group: 'manual', name: 'Collins KWM-2A', sub: 'Collins station', state: 'Manual', power: 'manual', desc: 'HF SSB/CW transceiver · 175 W PEP', note: 'Logged by name. Frequency and mode come from the QSO.', connection: manualConn, can: manualCan, presets: { antenna: 'G5RV Jr', power: '100 W', amp: 'None', qsos: '22 · last Nov 30' } },
  { id: 'ts520s', group: 'manual', name: 'Kenwood TS-520S', sub: 'Tube hybrid', state: 'Manual', power: 'manual', desc: 'HF SSB/CW hybrid · 100 W', note: 'Logged by name. Frequency and mode come from the QSO.', connection: manualConn, can: manualCan, presets: { antenna: 'G5RV Jr', power: '80 W', amp: 'None', qsos: '38 · last Oct 19' } },
  { id: 'tr3', group: 'manual', name: 'Drake TR-3 + RV-3', sub: 'Restoring', state: 'Manual', power: 'manual', desc: 'HF SSB transceiver + remote VFO · on the bench', note: 'On the bench. Not used for logging yet.', connection: manualConn, can: manualCan, presets: { antenna: 'None', power: '', amp: 'None', qsos: '0' } },
  { id: 'hw101', group: 'manual', name: 'Heathkit HW-101', sub: 'Heathkit station', state: 'Manual', power: 'manual', desc: 'HF SSB/CW transceiver · 100 W', note: 'Logged by name. Frequency and mode come from the QSO.', connection: manualConn, can: manualCan, presets: { antenna: 'G5RV Jr', power: '90 W', amp: 'None', qsos: '15 · last Aug 02' } },
  { id: 'sx110', group: 'manual', name: 'Hallicrafters SX-110', sub: 'Receive only', state: 'Manual', power: 'manual', desc: 'General coverage receiver · SWL and checking signals', note: 'Receive only. Never logged as the transmitting rig.', connection: manualConn, can: manualCan, presets: { antenna: 'Longwire', power: 'RX', amp: 'None', qsos: '0' } },
  { id: 'ic2kl', group: 'acc', name: 'Icom IC-2KL', sub: 'HF amp · with IC-7100 / IC-735', state: 'Bypass', power: 'manual', desc: 'Solid-state HF linear · 500 W', note: 'Logged as part of the chain when switched in.', connection: [['Interface', 'Band data from IC-735'], ['Keying', 'Send line'], ['Logging', 'Adds amp to the QSO']], can: [{ label: 'Band follow', ok: true }, { label: 'No power read', ok: false }], presets: { antenna: '', power: '500 W', amp: '', qsos: '61 · last Dec 01' } },
  { id: 'ldg', group: 'acc', name: 'LDG tuner', sub: 'HF', state: 'Inline', power: 'manual', desc: 'Automatic antenna tuner', note: 'Logged as part of the chain.', connection: [['Interface', 'Tune button on the rig'], ['Logging', 'Adds tuner to the QSO']], can: [{ label: 'Tune from rig', ok: true }, { label: 'No SWR read', ok: false }], presets: { antenna: '', power: '', amp: '', qsos: '' } },
  { id: 'rm35m', group: 'acc', name: 'Astron RM-35M', sub: 'Shack supply', state: '13.8 V', power: 'manual', desc: '35 A linear supply with meters', note: 'Not logged. Listed so the chain is complete.', connection: [['Interface', 'None']], can: [{ label: 'Not logged', ok: false }], presets: { antenna: '', power: '', amp: '', qsos: '' } },
];

export const DEFAULT_SELECTED = 'ic275h';
export const DEFAULT_ACTIVE = 'ic7100';
