// The memory model: every field an entry holds, each radio's profile (banks, channel names, what its memories can
// hold), channel settings, the operator's Verified mark, positions and distance from home. Invented data only: the
// fixture's home station is DM79wa (Denver area), the radios are made up.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { rigs } from '../src/features/rigs.ts';
import { saveRig, saveMemory, assignSlot, listMemories, planGroup, setVerified, exportChirp, importChirp, importInventory } from '../src/features/rigs/index.ts';
import { parseChirp, csvSplit } from '../src/features/rigs/chirp.ts';
import { shortName, channelLabel, channelFromLabel, bankNames, fitFor, readProfile, homePoint, fromHome, parseLatLon, EMPTY_PROFILE, powerLevels, levelWatts, wattsLevel } from '../src/features/rigs/fit.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const logs: Log[] = [];
function freshLog(): Log {
  const log = new Log(':memory:', stations);
  log.db.exec(rigs.schema!);
  logs.push(log);
  return log;
}
after(() => { for (const l of logs) l.close(); });

const HT_PROFILE = {
  nameLen: 10, tx: '144-148, 420-450', memModes: ['FM', 'NFM', 'AM', 'USB'], ctcss: true, dcs: true, split: false, maxOffsetMhz: 10,
  steps: [2.5, 5, 6.25, 12.5, 25], scanLists: 3, powers: 'High 5 W, Low 1 W', programming: 'CHIRP',
  settings: { power: ['High', 'Low'], scanLists: ['1', '2', '3', '1+2'], compander: ['Off', 'TX', 'RX', 'TX+RX'] },
};

test('short names: fit the display, keep a trailing channel number, stay unique on the radio', () => {
  assert.equal(shortName('Calling', 10), 'Calling');
  assert.equal(shortName('Fire Dispatch Main 1', 10).length <= 10, true);
  assert.match(shortName('Fire Dispatch Main 12', 10), / 12$/);
  assert.equal(shortName('N0CALL Springfield 447.125', 10), 'N0CALL Spr');
  const taken = new Set(['N0CALL SPR']);
  const second = shortName('N0CALL Springfield 147.125', 10, taken);
  assert.notEqual(second.toUpperCase(), 'N0CALL SPR');
  assert.ok(second.length <= 10);
  assert.equal(shortName('Anything', 0), '');
});

test('banks: channel 23 of a radio with banks A-E of 99 shows as A23, and A23 reads back as 23', () => {
  const p = { banks: bankNames('A-E').join(','), bankSize: 99 };
  assert.deepEqual(bankNames('A-E'), ['A', 'B', 'C', 'D', 'E']);
  assert.equal(channelLabel(p, 23), 'A23');
  assert.equal(channelLabel(p, 99), 'A99');
  assert.equal(channelLabel(p, 100), 'B01');
  assert.equal(channelLabel(p, 495), 'E99');
  assert.equal(channelFromLabel(p, 'B01'), 100);
  assert.equal(channelFromLabel(p, 'e99'), 495);
  assert.equal(channelFromLabel(p, 'F01'), null);
  assert.equal(channelLabel({ banks: '', bankSize: null }, 7), '007');
  assert.throws(() => readProfile({ banks: 'A-E' }), /bankSize/);
});

test('profile: a mode or frequency it cannot hold is refused; what only transmitting needs leaves it receive only', () => {
  const rig = { modes: ['FM', 'AM', 'SSB'], coverage: [[18e6, 1300e6]] as [number, number][], profile: readProfile(HT_PROFILE), kind: 'transceiver' };
  const base = { name: 'x', offset: 0, tone: null, notes: '' };
  assert.equal(fitFor(rig, { ...base, freq: 146.52e6, mode: 'FM' }).refuse, null);
  assert.match(fitFor(rig, { ...base, freq: 10e6, mode: 'AM' }).refuse!, /does not receive 10 MHz/);
  assert.match(fitFor(rig, { ...base, freq: 155e6, mode: 'P25' }).refuse!, /do not store P25/);
  // a split or a long offset only matters to transmit: the radio still listens there
  const split = fitFor(rig, { ...base, freq: 146.52e6, mode: 'FM', duplex: 'split', offset: 300e6 });
  assert.deepEqual([split.refuse, split.rxOnly], [null, true]);
  assert.match(split.warnings.join(), /split/);
  const far = fitFor(rig, { ...base, freq: 446e6, mode: 'FM', offset: -25e6 });
  assert.deepEqual([far.refuse, far.rxOnly], [null, true]);
  assert.match(far.warnings.join(), /largest offset is 10 MHz/);
  const six = fitFor(rig, { ...base, freq: 53.03e6, mode: 'FM', offset: -1e6 });
  assert.equal(six.refuse, null);
  assert.equal(six.rxOnly, true, '6 m is a ham band but this radio does not transmit there');
  // no DCS in its memories: kept without the code, hearing everything there, and never keying into that repeater
  const noDcs = { ...rig, profile: readProfile({ dcs: false }, rig.profile) };
  const d = fitFor(noDcs, { ...base, freq: 446e6, mode: 'FM', toneMode: 'DTCS', offset: -5e6 });
  assert.deepEqual([d.refuse, d.rxOnly, d.noTone], [null, true, true]);
  assert.match(d.warnings.join(), /without its DCS code/);
  // a receiver with no tone squelch still listens to a toned repeater
  const rx = { ...rig, kind: 'receiver', profile: readProfile({ ctcss: false, dcs: false }, EMPTY_PROFILE) };
  const r = fitFor(rx, { ...base, freq: 146.94e6, mode: 'FM', offset: -0.6e6, tone: 107.2, toneMode: 'TSQL' });
  assert.deepEqual([r.refuse, r.rxOnly, r.noTone], [null, true, true]);
  // a radio with only some tones (the VX-5R has 39 of the 50)
  const few = { ...rig, profile: readProfile({ ctcss: true, tones: '67, 71.9, 100' }, rig.profile) };
  assert.equal(fitFor(few, { ...base, freq: 146.94e6, mode: 'FM', offset: -0.6e6, tone: 100, toneMode: 'Tone' }).noTone, false);
  const odd = fitFor(few, { ...base, freq: 146.94e6, mode: 'FM', offset: -0.6e6, tone: 159.8, toneMode: 'Tone' });
  assert.deepEqual([odd.refuse, odd.rxOnly, odd.noTone], [null, true, true]);
  assert.match(odd.warnings.join(), /no 159\.8 Hz/);
  assert.throws(() => readProfile({ tones: '12' }), /tones/);
  const unknown = { modes: [], coverage: [], profile: { ...EMPTY_PROFILE }, kind: 'transceiver' };
  assert.equal(fitFor(unknown, { ...base, freq: 155e6, mode: 'P25' }).refuse, null, 'a radio nobody described refuses nothing');
});

test('entries hold every field: DCS both ways with polarity, cross modes, split, data mode, filter, step, skip, D-STAR', () => {
  const log = freshLog();
  const dcs = saveMemory(log, { name: 'DCS rpt', freq: 447.1, offset: -5, toneMode: 'DTCS', dtcs: 'D047', rxDtcs: '754', dtcsPolarity: 'nr' });
  assert.deepEqual([dcs.toneMode, dcs.dtcs, dcs.rxDtcs, dcs.dtcsPolarity, dcs.duplex], ['DTCS', 47, 754, 'NR', '-']);
  assert.throws(() => saveMemory(log, { name: 'Bad', freq: 447.1, toneMode: 'DTCS', dtcs: 48 }), /not a standard DCS code/);
  assert.throws(() => saveMemory(log, { name: 'Bad', freq: 447.1, toneMode: 'DTCS' }), /needs a dtcs code/);
  assert.throws(() => saveMemory(log, { name: 'Bad', freq: 447.1, toneMode: 'Cross' }), /needs a crossMode/);
  const x = saveMemory(log, { name: 'Cross', freq: 146.7, offset: -0.6, toneMode: 'Cross', crossMode: 'Tone->DTCS', tone: 100, dtcs: 23 });
  assert.deepEqual([x.toneMode, x.crossMode, x.tone, x.dtcs], ['Cross', 'Tone->DTCS', 100, 23]);
  const sp = saveMemory(log, { name: 'Odd split', freq: 145.0, duplex: 'split', txFreq: 146.0 });
  assert.deepEqual([sp.duplex, sp.offset], ['split', 1_000_000]);
  const dv = saveMemory(log, { name: 'DV rpt', freq: 145.67, offset: -0.6, mode: 'DV', dvCode: 0, urcall: 'cqcqcq', rpt1call: 'n0call b', rpt2call: 'n0call g' });
  assert.deepEqual([dv.urcall, dv.rpt1call, dv.rpt2call, dv.dvCode], ['CQCQCQ', 'N0CALL B', 'N0CALL G', 0]);
  const usbd = saveMemory(log, { name: 'FT8 20', freq: 14.074, mode: 'USB', dataMode: true, filter: 1, tstep: 0.01, skip: 's' });
  assert.deepEqual([usbd.dataMode, usbd.filter, usbd.tstep, usbd.skip], [true, 1, 0.01, 'S']);
  assert.throws(() => saveMemory(log, { name: 'Bad', freq: 14.074, filter: 4 }), /filter must be 1, 2 or 3/);
  const off = saveMemory(log, { name: 'Listen', freq: 146.52, duplex: 'off' });
  assert.equal(off.duplex, 'off');
  // CHIRP carries all of it
  const rows = parseChirp(exportChirp(log));
  const back = (n: string) => rows.find((r) => r.name === n)!;
  assert.deepEqual([back('DCS rpt').toneMode, back('DCS rpt').dtcs, back('DCS rpt').rxDtcs, back('DCS rpt').dtcsPolarity], ['DTCS', 47, 754, 'NR']);
  assert.deepEqual([back('Cross').crossMode, back('Odd split').duplex, back('Odd split').offset], ['Tone->DTCS', 'split', 1_000_000]);
  assert.deepEqual([back('DV rpt').urcall, back('DV rpt').rpt1call, back('DV rpt').dvCode], ['CQCQCQ', 'N0CALL B', 0]);
  assert.deepEqual([back('FT8 20').tstep, back('FT8 20').skip], [0.01, 'S']);
  assert.equal(back('Listen').duplex, 'off');
});

test('channels: refused when they do not fit, short channel names, channel settings, banks, receive only on the radio', () => {
  const log = freshLog();
  const ht = saveRig(log, { name: 'Test HT', model: 'HT-1', channels: 200, coverage: '18-1300', modes: ['FM', 'AM', 'SSB'], profile: HT_PROFILE });
  assert.equal(ht.profile.nameLen, 10);
  assert.equal(ht.profile.tx, '144-148, 420-450');
  const big = saveRig(log, { name: 'Test base', model: 'BASE-1', channels: 495, profile: { banks: 'A-E', bankSize: 99, bankWord: 'memory group', nameLen: 9 } });
  const rpt = saveMemory(log, { name: 'N0CALL Springfield 447.125', freq: 447.125, offset: -5, tone: 100, group: 'Repeaters' });
  const p25 = saveMemory(log, { name: 'County P25', freq: 155.1, mode: 'P25', group: 'Public safety' });
  const six = saveMemory(log, { name: '6m rpt', freq: 53.03, offset: -1, group: 'Repeaters' });
  assert.throws(() => assignSlot(log, p25.id, ht.id), /does not fit this radio: its memories do not store P25/);
  const a = assignSlot(log, rpt.id, ht.id, 5, { settings: { power: 'Low', scanLists: '1+2' } });
  assert.equal(a.name, 'N0CALL Spr', 'a name too long for the display gets a short channel name');
  assert.equal(a.shown, 'N0CALL Spr');
  assert.deepEqual(a.settings, { power: 'Low', scanLists: '1+2' });
  assert.throws(() => assignSlot(log, rpt.id, ht.id, 5, { settings: { power: 'Medium' } }), /power must be one of High, Low/);
  assert.throws(() => assignSlot(log, rpt.id, ht.id, 5, { settings: { tone: 'x' } }), /no channel setting "tone"/);
  assert.throws(() => assignSlot(log, rpt.id, ht.id, 5, { name: 'Far too long a name' }), /longer than the 10 characters/);
  const renamed = assignSlot(log, rpt.id, ht.id, 5, { name: 'SPRNGFLD' });
  assert.deepEqual([renamed.name, renamed.settings.power], ['SPRNGFLD', 'Low'], 'renaming keeps the settings');
  const s6 = assignSlot(log, six.id, ht.id);
  assert.equal(s6.rxOnly, true);
  // the radio's CHIRP file: its channel names, its power in watts (CHIRP refuses a level name), Duplex off where it may not transmit
  const csv = exportChirp(log, { rig: ht.id }).split('\r\n');
  const head = csvSplit(csv[0]!);
  const row = (name: string) => csv.slice(1).map((l) => csvSplit(l)).find((r) => r[head.indexOf('Name')] === name)!;
  assert.deepEqual([row('SPRNGFLD')[head.indexOf('Location')], row('SPRNGFLD')[head.indexOf('Power')], row('SPRNGFLD')[head.indexOf('Duplex')]], ['5', '1W', '-']);
  assert.equal(row('6m rpt')[head.indexOf('Duplex')], 'off');
  // banks: a channel by its label
  const b = assignSlot(log, rpt.id, big.id, 100);
  assert.equal(b.label, 'B01');
  assert.equal(b.shown.length <= 9, true);
  // a whole Category: what does not fit is listed, not planned
  const r = planGroup(log, ht.id, 'Public safety');
  assert.deepEqual(r.mode, ['County P25']);
});

test('rigs keep firmware, hardware, bootloader, serial, cable and service notes for reference', () => {
  const log = freshLog();
  const r = saveRig(log, { name: 'Test HT', hardware: 'Rev B board', firmware: 'Example 1.2', firmwareDate: '2026-01-02', bootloader: '0.9', serial: 'X123', cable: 'USB serial cable, port 3', serviceNotes: 'new battery' });
  assert.deepEqual([r.hardware, r.firmware, r.firmwareDate, r.bootloader, r.serial, r.cable, r.serviceNotes], ['Rev B board', 'Example 1.2', '2026-01-02', '0.9', 'X123', 'USB serial cable, port 3', 'new battery']);
  const again = saveRig(log, { firmware: 'Example 1.3' }, r.id);
  assert.deepEqual([again.firmware, again.hardware], ['Example 1.3', 'Rev B board'], 'a change keeps the other fields');
  assert.equal(importInventory(log, [{ name: 'Test HT', bootloader: '1.0' }]).rigs.updated, 1);
});

test('Verified: heard anywhere, worked only where the operator may transmit, never on a receiver', () => {
  const log = freshLog();
  const ht = saveRig(log, { name: 'Test HT', channels: 10 });
  const rx = saveRig(log, { name: 'Test RX', kind: 'receiver', channels: 10 });
  const rpt = saveMemory(log, { name: 'Ham rpt', freq: 147.0, offset: 0.6 });
  const fire = saveMemory(log, { name: 'Fire', freq: 154.1, mode: 'NFM' });
  const v = setVerified(log, rpt.id, { state: 'txrx', rig: ht.id });
  assert.equal(v.verified!.state, 'txrx');
  assert.equal(v.verified!.rig, ht.id);
  assert.ok(v.verified!.at);
  assert.throws(() => setVerified(log, fire.id, { state: 'txrx', rig: ht.id }), /not a frequency you may transmit on/);
  assert.throws(() => setVerified(log, rpt.id, { state: 'txrx', rig: rx.id }), /receiver cannot have worked/);
  assert.equal(setVerified(log, fire.id, { state: 'rx', rig: rx.id }).verified!.state, 'rx');
  assert.equal(setVerified(log, fire.id, { state: '' }).verified, null);
  assert.throws(() => setVerified(log, fire.id, { state: 'maybe' }), /state must be one of/);
});

test('Verified suggestion: the scanner\'s last stop on a frequency shows as heard, not as a mark', () => {
  const log = freshLog();
  log.db.exec('CREATE TABLE scanner_hits (id INTEGER PRIMARY KEY, at TEXT NOT NULL, rig INTEGER NOT NULL, name TEXT NOT NULL, freq_hz INTEGER NOT NULL, mode TEXT NOT NULL, seconds INTEGER NOT NULL, peak_db REAL)');
  const m = saveMemory(log, { name: 'Fire', freq: 154.1, mode: 'NFM' });
  log.db.prepare('INSERT INTO scanner_hits (at, rig, name, freq_hz, mode, seconds, peak_db) VALUES (?,?,?,?,?,?,?)').run('2026-01-02T03:04:05Z', 1, 'Fire', 154_100_000, 'FM', 12, -60);
  log.db.prepare('INSERT INTO scanner_hits (at, rig, name, freq_hz, mode, seconds, peak_db) VALUES (?,?,?,?,?,?,?)').run('2026-01-03T03:04:05Z', 1, 'Fire', 154_100_000, 'FM', 4, -70);
  const got = listMemories(log).find((x) => x.id === m.id)!;
  assert.deepEqual(got.heard, { at: '2026-01-03T03:04:05Z', rig: 1, seconds: 4, peakDb: -70 });
  assert.equal(got.verified, null);
});

test('positions: distance and bearing from home; the setting wins over the home station grid', () => {
  const log = freshLog();
  const grid = homePoint(log, {})!;
  assert.equal(grid.from, 'grid');
  assert.ok(Math.abs(grid.lat - 39.0208) < 0.001 && Math.abs(grid.lon - -104.125) < 0.001, 'DM79wa centre');
  const set = homePoint(log, { W1GIV_HOME_LATLON: '39.70, -105.00' })!;
  assert.deepEqual(set, { lat: 39.7, lon: -105, from: 'setting' });
  assert.equal(parseLatLon('91, 0'), null);
  const d = fromHome({ lat: 39.7, lon: -105 }, { lat: 39.7, lon: -104 })!;
  assert.ok(Math.abs(d.miles - 53.2) < 0.3);
  assert.ok(d.bearing >= 89 && d.bearing <= 90);
  const m = saveMemory(log, { name: 'Mountain rpt', freq: 447.0, offset: -5, lat: 39.1, lon: -104.3, site: 'Invented peak' });
  const got = listMemories(log).find((x) => x.id === m.id)!;
  assert.equal(got.site, 'Invented peak');
  assert.ok(got.distanceMi! > 5 && got.distanceMi! < 20);
  assert.ok(got.bearing! > 280 && got.bearing! < 320);
  assert.throws(() => saveMemory(log, { name: 'Half', freq: 447.0, lat: 39 }), /lat and lon go together/);
  // an inventory import gives a position to an entry that has none, and changes nothing else
  const plain = saveMemory(log, { name: 'Plain', freq: 146.94, offset: -0.6 });
  const r = importInventory(log, { memories: [{ name: 'Plain', freq: 146.94, lat: 39.7, lon: -104.9, site: 'Invented town (centre)' }] });
  assert.equal(r.memories.located, 1);
  const p = listMemories(log).find((x) => x.id === plain.id)!;
  assert.deepEqual([p.lat, p.offset], [39.7, -600_000]);
});

test('an older database: DCS and receive only kept in the notes move into their fields once', () => {
  const log = new Log(':memory:', stations);
  logs.push(log);
  log.db.exec(`CREATE TABLE rigs_rigs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, maker TEXT NOT NULL DEFAULT '', model TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'transceiver', bands TEXT NOT NULL DEFAULT '[]', modes TEXT NOT NULL DEFAULT '[]', max_power REAL, control TEXT NOT NULL DEFAULT 'manual',
    rigctld TEXT NOT NULL DEFAULT '', hamlib_model INTEGER, civ TEXT NOT NULL DEFAULT '', notes TEXT NOT NULL DEFAULT '', channels INTEGER,
    active INTEGER NOT NULL DEFAULT 0, sort INTEGER NOT NULL DEFAULT 0, preset_antenna INTEGER, preset_power REAL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
  CREATE TABLE rigs_memories (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, freq_hz INTEGER NOT NULL, mode TEXT NOT NULL DEFAULT 'FM',
    offset_hz INTEGER NOT NULL DEFAULT 0, tone_mode TEXT NOT NULL DEFAULT '', tone REAL, grp TEXT NOT NULL DEFAULT '', notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
  CREATE TABLE rigs_memory_slots (memory_id INTEGER NOT NULL, rig_id INTEGER NOT NULL, channel INTEGER NOT NULL, PRIMARY KEY (rig_id, channel), UNIQUE (rig_id, memory_id));`);
  const ins = log.db.prepare("INSERT INTO rigs_memories (name, freq_hz, offset_hz, notes, created_at, updated_at) VALUES (?, ?, ?, ?, 'x', 'x')");
  ins.run('Old DCS', 155_100_000, 0, 'fire; CHIRP tone mode DTCS 156 NN; two sources');
  ins.run('Old WX', 162_550_000, 0, 'RX only (CHIRP Duplex off); weather');
  ins.run('Old rpt', 147_000_000, 600_000, '');
  const got = listMemories(log);
  const by = (n: string) => got.find((m) => m.name === n)!;
  assert.deepEqual([by('Old DCS').toneMode, by('Old DCS').dtcs, by('Old DCS').dtcsPolarity, by('Old DCS').notes], ['DTCS', 156, 'NN', 'fire; two sources']);
  assert.deepEqual([by('Old WX').duplex, by('Old WX').notes], ['off', 'weather']);
  assert.equal(by('Old rpt').duplex, '+');
});

test('power: CHIRP gets watts for a channel\'s level, and a CHIRP CSV\'s watts come back as the radio\'s nearest level', () => {
  const powers = 'USER, LOW 1 <20 mW, LOW 2 125 mW, MID 2 W, HIGH 5 W';
  assert.deepEqual([...powerLevels(powers)], [['LOW1', 0.02], ['LOW2', 0.125], ['MID', 2], ['HIGH', 5]]);
  assert.equal(levelWatts('HIGH', powers), '5W');
  assert.equal(levelWatts('LOW2', powers), '0.125W');
  assert.equal(levelWatts('5.0W', powers), '5W');
  assert.equal(levelWatts('USER', powers), undefined);
  const p = { powers, settings: { power: ['USER', 'LOW1', 'LOW2', 'MID', 'HIGH'] } };
  assert.equal(wattsLevel('5.0W', p), 'HIGH');
  assert.equal(wattsLevel('0.13W', p), 'LOW2');
  assert.equal(wattsLevel('MID', p), 'MID');
  assert.equal(wattsLevel('banana', p), undefined);

  const log = freshLog();
  const ht = saveRig(log, { name: 'Example HT', kind: 'transceiver', channels: 200, profile: { ...HT_PROFILE, powers, settings: p.settings } });
  const e = saveMemory(log, { name: 'N0CALL Springfield', freq: 147_330_000, offset: 600_000, toneMode: 'Tone', tone: 100, group: 'Repeaters' });
  assignSlot(log, e.id, ht.id, 1, { settings: { power: 'LOW2' } });
  const cells = (csv: string) => { const [h, row] = csv.split('\r\n'); const hs = csvSplit(h!); return csvSplit(row!)[hs.indexOf('Power')]; };
  assert.equal(cells(exportChirp(log, { rig: ht.id })), '0.125W');
  // and CHIRP reads it: a CSV with that row lands on the radio at LOW2 again
  const log2 = freshLog();
  const ht2 = saveRig(log2, { name: 'Example HT', kind: 'transceiver', channels: 200, profile: { ...HT_PROFILE, powers, settings: p.settings } });
  importChirp(log2, exportChirp(log, { rig: ht.id }), { rig: ht2.id });
  assert.equal(listMemories(log2)[0]!.radios[0]!.settings.power, 'LOW2');
});
