// The station app's jobs. Each is a step that returns how long until it runs again, so the tests can drive them one
// step at a time against a fake computer and a fake server. Behaviour kept from the scripts this replaces
// (station/windows/legacy/), each rule there learned on the air:
//   radio watch   radio connected (its serial port and sound card, two polls in a row): rigctld, WSJT-X, drive and
//                 noise start; radio gone: drive and noise stop first, then WSJT-X is closed (so it saves its settings,
//                 forced after 20 s), then rigctld. Nothing restarts while the radio is off.
//                 It listens on a hidden loopback address; the station's port is this app's guard in front of it (guard.ts).
//                 The app's own calls go to rigctld itself, so unkeying never depends on the guard.
//   rigctld       every 30 s: 'ok' clears the trouble, 'radio' (connected, the radio does not answer) waits and
//                 restarts nothing, 'dead' twice in a row restarts rigctld with a backoff of 30 s doubling to 10 min.
//                 When the radio answers again WSJT-X is restarted once (at most every 2 min) to clear its rig errors.
//   drive         the radio sound card's playback level as the server says (ALC); Hold Tx Freq, the Tx frequency
//                 box and Enable Tx pressed only when the server asks; Restart radio and Start WSJT-X from the site.
//                 WSJT-X that quits by itself is not started again (it may have been closed on purpose): the job
//                 says so within 30 s and the site offers Start WSJT-X.
//   noise         the receive audio, every block, to the Noise page. Receive only.
//   audio         the radio's USB sound card can stop sending audio while Windows still lists it as working (seen
//                 2026-12-17 and twice on 2026-12-30, each time on 40 m within 90 s of a transmission; reopening it and
//                 a fresh WSJT-X do not help). No audio block for 45 s with the radio connected: WSJT-X halted, the
//                 radio confirmed on receive, WSJT-X closed, the guard closed (nothing but this app reaches rigctld
//                 and this app keys nothing until it is over), the sound card restarted (a task an administrator set up
//                 once, which restarts only the device chosen then) and its result waited for, WSJT-X started again;
//                 'ok' only once audio comes again. Never while keyed or sending a picture; at most every 10 min and 3
//                 times an hour, then the operator is asked to turn the radio off and on.
//   sstv          the receive audio at 12 kHz to the server while it decodes SSTV; and an SSTV picture the operator
//                 sent from the site: the app keys the radio over rigctld, plays the WAV into the radio's sound card at
//                 WSJT-X's own output level, and unkeys at the end, on a stop from the server, or after 10 s without
//                 the server (never waiting for anything else). One picture at a time.
//   vna           the NanoVNA's shell commands from the server, port open only while there is work.
//   civ           a CI-V bus (CT-17) with several old Icoms: each served as its own rigctld port (civ.ts), receive and
//                 memory control only (nothing on it can transmit). A radio not used for a minute is asked its frequency,
//                 so the page can say whether it answers.
//   update        to the server's version, only when the server says the station is idle; never while transmitting.
//   link          the server out of reach for over 60 s while WSJT-X runs: Halt Tx pressed once. Nothing else stops a
//                 transmission when the operator's control link (the web page, through the server) is gone; 47 CFR
//                 97.213(b) asks for no more than 3 minutes. Nothing is started again when the server comes back.
import { createHash } from 'node:crypto';
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync, copyFileSync, createReadStream, createWriteStream, unlinkSync, rmSync } from 'node:fs';
import { hostname, networkInterfaces, tmpdir, arch } from 'node:os';
import { dirname, join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import type { Client } from './client.js';
import { editIni, wantedSettings } from './ini.js';
import { forget, log, logChange } from './log.js';
import { parseModels, powerOn, rigHealth, rigQuery, syncRadioClock, type RigModel } from './rigctl.js';
import { iniValue } from './ini.js';
import type { Devices, Platform } from './platform/types.js';
import { RELEASE_PUBLIC_KEY, releaseSigned } from './release-key.js';
import { FAILED } from './supervise.js';
import { CivBus, CivRadio, serveRadio } from './civ.js';
import { addrInCmd, Guard, HIDDEN, pickAddr, readHidden, type RigAddr } from './guard.js';
import { ANSWER, chunks, PROGRAM, readText } from './limits.js';
import { unkey } from './watch.js';
import { createConnection, type Server } from 'node:net';

export const REPO = 'gemivnet/W1GIV';

export interface RadioConfig { model: number; port: string; baud?: number; civ?: string; rigctldPort?: number; extra?: string }
export interface CivConfig { port: string; baud?: number; radios: { model: string; address?: string; tcp: number }[] }
export interface StationConfig {
  radio?: RadioConfig; civ?: CivConfig; audio?: { playback?: string; capture?: string }; wsjtx?: { path?: string; manage?: boolean };
  jobs?: { drive?: boolean; noise?: boolean; vna?: boolean; clock?: boolean }; udp?: string; autoUpdate?: boolean;
}
export interface HelloAnswer {
  id: number; name: string; config: StationConfig; server: { version: string };
  update: { version: string } | null; idle: { idle: boolean; reason: string };
  station?: { callsign?: string; grid?: string } | null; udp?: { host?: string | null; port?: number | null } | null;
}
type JobState = { state: string; detail?: string };
/** No receive audio block for this long, with the sound card open: it stopped sending. */
export const AUDIO_DEAD_MS = 45_000;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const UPDATE_TRIED = 'update-tried.json';
/** Holds the rigctld port while this app may have left the radio keyed. */
const KEYED = 'keyed';
const PTT_UNREADABLE = 'The radio does not say whether it is transmitting: check that it is on receive.';
/** How every refusal text begins. */
const REFUSES = 'The radio refuses';
const SAVED_RADIO = 'radio.json';
const OPEN_RIGCTLD = 'A rigctld of an older version still runs without the guard: it is replaced when the station is idle.';
const UNKEY_REFUSED_KEYED = 'The radio refuses to be switched to receive and says it is still transmitting: switch the radio off, then on again.';
const UNKEY_REFUSED_UNREACHED = 'The radio refuses to be switched to receive: rigctld does not reach it. Check the cable and that the radio is on and not transmitting, then press Restart radio on the Station Computer page.';
const UNKEY_REFUSED = 'The radio refuses to be switched to receive: check that it is not transmitting (switch it off if it is), then press Start WSJT-X on the Station Computer page.';
const WSJTX_WAITS = 'WSJT-X is not started: the radio has not confirmed it is on receive. Check that it is switched on and not transmitting.';
const RELEASE = /^\d+\.\d+\.\d+(-[\w.]+)?$/;

/** Pictures sent since the start, for the names of their files. */
let pictures = 0;

/** The server's answer to the SSTV poll: `job` a picture to send, `cancel` the one to stop. */
interface SstvAnswer { listen?: boolean; job?: { id: number; seconds: number }; cancel?: number; pollMs?: number }

export class Agent {
  config: StationConfig = {};
  hello: HelloAnswer | null = null;
  jobs: Record<string, JobState> = {};
  problems = new Set<string>();
  devices: Devices | null = null;
  models: RigModel[] | null = null;
  wsjtxExe: string | null = null;
  wsjtxVersion: string | undefined;
  rigctldExe: string | null = null;
  /** The station (rigctld, WSJT-X, drive, noise) is meant to run: the radio is connected, or WSJT-X is not managed here. */
  stationOn = false;
  // radio watch
  private seen: boolean | null = null;
  /** Why the radio last counted as gone, for the log and the site. */
  goneWhy: string | null = null;
  private seenCount = 0;
  radioPresent = false;
  // rigctld
  private rigChild: ChildProcess | null = null;
  /** The guarded rigctld's address; null when the one on the station's port is itself rigctld (none of ours guarded). */
  hidden: RigAddr | null = null;
  /** The rigctld that runs is one an older version started: open to the network and to any web page here. */
  private openRigctld = false;
  readonly guard = new Guard(() => this.hidden);
  private guardProblem: string | null = null;
  /** Where the next rigctld listens (tests choose it). */
  pickRigAddr: () => RigAddr = pickAddr;
  /** Starts the small process that unkeys when this one ends (main.ts sets it). */
  startUnkeyWatch: () => void = () => {};
  /** Around a step that may hold the event loop up, so that the watch waits it out (set with the watch). */
  longStep: <T>(run: () => T) => T = (run) => run();
  private unkeyWatched = false;
  private rigWanted = false;
  rigBad = 0;
  rigBackoff = 30_000;
  radioDown = false;
  needWsjtx = false;
  private settingsTried = '';
  nextRig = 0;
  nextClock = 0;
  lastWsjtxRestart = 0;
  private nextWsjtxCheck = 0;
  /** WSJT-X was running at the last look: its going is noticed. */
  private wsjtxSeen = false;
  rigState: 'ok' | 'radio' | 'dead' | 'gone' | null = null;
  // drive
  private hold: boolean | null = null;
  private nextHold = 0;
  // noise
  private noiseStarted = false;
  private nextNoiseStart = 0;
  // audio: when the last block came (0: not listening), the sound card restarts of the last hour
  private audioAt = 0;
  private cardRestarts: number[] = [];
  private nextCardTry = 0;
  /** After a restart, until audio comes again: how long it had been silent. */
  private cardWait: number | null = null;
  /** The sound card is being restarted: its going away is not the radio going away, and nothing keys. */
  recovering = false;
  // sstv
  sstvListen = false;
  sstv: { id: number; state: 'playing' | 'done' | 'stopped' | 'error'; error?: string; startedAt: number; seconds: number; path: string } | null = null;
  private sstvOk = 0;
  // vna
  private vnaLastUse = 0;
  private vnaOpen = false;
  private vnaErr: string | null = null;
  // civ
  private civKey = 'null';
  civRadios: { radio: CivRadio; tcp: number; server: Server | null; listening: string | null }[] = [];
  // update
  updateState: JobState = { state: 'current' };
  /** Why the newest version is not installed yet, shown among the problems. */
  private updateProblem: string | null = null;
  private fullReportAt = 0;
  // link
  lastServerOk: number;
  private haltedForOutage = false;

  /** The key SHA256SUMS must be signed with (tests swap it). */
  releaseKey = RELEASE_PUBLIC_KEY;

  constructor(readonly p: Platform, readonly client: Client, readonly version: string, readonly home: string, private now = () => Date.now()) {
    this.lastServerOk = now();
    // the radio settings the app before this one was told, so that a restart with the server away can still unkey
    try { this.config = JSON.parse(readFileSync(join(home, SAVED_RADIO), 'utf8')) as StationConfig; } catch { /* none kept */ }
    try { this.keyedPort = Number(readFileSync(join(home, KEYED), 'utf8')) || null; } catch { /* nothing was left keyed */ }
    this.hidden = readHidden(home);
    this.mayBeKeyed = this.keyedPort !== null;
  }

  private serverOk(): void {
    if (this.haltedForOutage) log('link', 'the server answers again (Enable Tx stays off until the operator turns it on)');
    this.lastServerOk = this.now(); this.haltedForOutage = false;
    forget('link.halt');
  }

  // ── what the app reports ────────────────────────────────────────────────────────────────────────────────────
  private manage = () => this.config.wsjtx?.manage !== false;
  // (before the server said anything: where the app before this one left the radio keyed)
  private rigPort = () => (this.config.radio ? this.config.radio.rigctldPort ?? 4532 : this.keyedPort ?? 4532);
  /** Where this app itself reaches rigctld: never through its own guard. */
  private rigAt = (): RigAddr => (this.manage() && this.hidden ? this.hidden : { host: '127.0.0.1', port: this.rigPort() });
  private rig(lines: string[], done: (text: string) => boolean, timeoutMs: number): Promise<string> {
    const at = this.rigAt();
    return rigQuery(at.port, lines, done, timeoutMs, at.host);
  }

  private setHidden(a: RigAddr | null): void {
    // (on the station's own port there is nothing in front of it to hide behind)
    if (a && a.port === this.rigPort()) a = null;
    if (a?.host === this.hidden?.host && a?.port === this.hidden?.port) return;
    this.hidden = a;
    try {
      if (a) writeFileSync(join(this.home, HIDDEN), JSON.stringify(a));
      else rmSync(join(this.home, HIDDEN), { force: true });
    } catch (e) { logChange('rigctld.hidden', `could not keep where rigctld listens: ${(e as Error).message}`); }
  }

  /** The guard on the station's port while a hidden rigctld is this app's to serve. */
  async guardUp(): Promise<void> {
    // (closed while the sound card is restarted: see audio)
    if (!this.manage() || !this.hidden || this.recovering) { this.guard.close(); this.guardProblem = null; return; }
    const port = this.rigPort();
    try {
      await this.guard.listen(port);
      // a sound card restart that began while it opened closes it again
      if (this.recovering) { this.guard.close(); return; }
      this.guardProblem = null;
      forget('guard');
      if (!this.unkeyWatched) { this.unkeyWatched = true; this.startUnkeyWatch(); }
    } catch (e) {
      this.guardProblem = `The station app could not listen on port ${port}, so WSJT-X and the server cannot reach the radio. Close the program that holds the port.`;
      logChange('guard', `could not listen on port ${port}: ${(e as Error).message}`);
    }
  }

  /** An older version's rigctld gives way to a guarded one, but only while nothing is on the air. */
  private async replaceOpenRigctld(a: HelloAnswer): Promise<void> {
    if (!this.openRigctld || !this.stationOn || !this.manage() || !this.rigctldExe || !this.hasRig()) return;
    if (!a.idle.idle || this.mayBeKeyed || this.pictureActive() || this.quitting) return;
    // WSJT-X is started again in this same step, on this answer's word that the station is idle: not while a restart
    // would be put off
    if (this.now() - this.lastWsjtxRestart < 120_000) return;
    // (only a plain "on receive" will do)
    const ptt = await this.rig(['t'], (x) => x.includes('\n'), 3000).catch(() => '');
    if (ptt.trim().split('\n')[0]!.trim() !== '0') return;
    const running = !!this.wsjtxExe && (await this.p.processes(this.p.wsjtxImage).catch(() => [])).length > 0;
    log('rigctld', 'the rigctld of an older version is replaced by a guarded one');
    const old = await this.rigctldPids();
    await this.stopRigctld();
    // the old one still holds the port until it is gone, and would be taken for the new one: 5 s for that
    await this.gone(old, 5000);
    this.openRigctld = false;
    await this.startRigctld();
    if (running) await this.restartWsjtx('its radio link was replaced');
  }

  /** Waits until none of these rigctld processes is listed any more, `forMs` of clock time at most. */
  private async gone(pids: number[], forMs: number): Promise<void> {
    let late = false, timer: NodeJS.Timeout | undefined;
    const look = async () => {
      while (!late) {
        const all = await Promise.all(this.p.rigctldImages.map((i) => this.p.processes(i))).catch(() => null);
        if (all && !all.flat().some((x) => pids.includes(x.pid))) return;
        await this.pause(250);
      }
    };
    await Promise.race([look(), new Promise<void>((r) => { timer = setTimeout(r, forMs); })]);
    late = true;
    clearTimeout(timer);
  }

  /** WSJT-X and rigctld are run by hand now: a guarded rigctld of this app's could not be reached any more, and holds
   *  the radio's port. It goes, after the key, and its address is forgotten. */
  private async dropHidden(): Promise<void> {
    this.guard.close();
    this.guardProblem = null;
    const hidden = this.hidden;
    if (!hidden) return;
    const all = (await Promise.all(this.p.rigctldImages.map((i) => this.p.processes(i).catch(() => [])))).flat();
    const mine = all.filter((x) => x.cmd.includes('--port=') && addrInCmd(x.cmd));
    if (mine.length || this.rigChild) {
      this.rigWanted = false;
      await unkey(hidden.port, hidden.host);
      const c = this.rigChild; this.rigChild = null;
      c?.kill();
      for (const x of mine) this.p.kill(x.pid);
    }
    this.setHidden(null);
  }

  /** What an app started while the server is away needs to reach the radio. No token and no password is in it. */
  private saveConfig(c: StationConfig): void {
    const file = join(this.home, SAVED_RADIO);
    try {
      if (!c.radio) { rmSync(file, { force: true }); return; }
      writeFileSync(file, JSON.stringify({ radio: c.radio, wsjtx: { manage: c.wsjtx?.manage } }));
    } catch (e) { logChange('radio.saved', `could not keep the radio settings: ${(e as Error).message}`); }
  }

  private noteKeyed(): void {
    try { writeFileSync(join(this.home, KEYED), String(this.rigPort())); } catch (e) { logChange('keyed', `could not note that the radio is keyed: ${(e as Error).message}`); }
  }

  /** The radio is known to be on receive (or cannot say, and was told). */
  private offKey(): void {
    this.mayBeKeyed = false;
    this.unkeyRefused = 0;
    this.forgetRefusal();
    rmSync(join(this.home, KEYED), { force: true });
    // what waits for the radio is done now, not at the end of a long backoff and in the middle of a transmission
    if (this.needWsjtx || this.radioDown) this.nextRig = 0;
  }
  private forgetRefusal(): void { for (const m of this.problems) if (m.startsWith(REFUSES)) this.problems.delete(m); }
  /** Where "Start WSJT-X" does not override (see startWsjtxFromSite), the text says what does help. */
  private refusal(): string {
    if (this.saidKeyed) return UNKEY_REFUSED_KEYED;
    return this.refusedCode === -5 || this.refusedCode === -6 ? UNKEY_REFUSED_UNREACHED : UNKEY_REFUSED;
  }
  private on = (k: keyof NonNullable<StationConfig['jobs']>) => this.config.jobs?.[k] !== false;
  private set(job: string, state: string, detail?: string) {
    const was = this.jobs[job];
    this.jobs[job] = { state, detail };
    if (!was || was.state !== state || was.detail !== detail) log(job, detail ? `${state}: ${detail}` : state);
  }

  lanAddresses(): string[] {
    return Object.values(networkInterfaces()).flat().filter((i) => i && i.family === 'IPv4' && !i.internal).map((i) => i!.address);
  }

  /** For the Halts: false only when a look, answered in time, says WSJT-X is not running. A failed or late look counts
   *  as running (a Halt with nothing there does nothing), and a hung one never holds the Halt up. */
  private async wsjtxMayRun(): Promise<boolean> {
    let timer: NodeJS.Timeout | undefined;
    const late = new Promise<null>((r) => { timer = setTimeout(() => r(null), 1000); });
    const found = await Promise.race([this.p.processes(this.p.wsjtxImage).catch(() => null), late]);
    clearTimeout(timer);
    return found === null || found.length > 0;
  }

  async report(full: boolean): Promise<Record<string, unknown>> {
    this.problems.clear();
    if (this.pttUnknown) this.problems.add(PTT_UNREADABLE);
    if (this.unkeyRefused >= 3) this.problems.add(this.refusal());
    if (this.wsjtxDeferred) this.problems.add(WSJTX_WAITS);
    if (this.guardProblem) this.problems.add(this.guardProblem);
    if (this.openRigctld) this.problems.add(OPEN_RIGCTLD);
    if (this.updateProblem) this.problems.add(this.updateProblem);
    const r = this.config.radio;
    if (this.manage() && (!r?.model || !r.port)) this.problems.add('Choose the radio (model and serial port) on the Station Computer page.');
    if (this.on('drive') && !this.config.audio?.playback) this.problems.add('Choose the sound device toward the radio (transmit).');
    if (this.on('noise') && !this.config.audio?.capture) this.problems.add('Choose the sound device from the radio (receive).');
    if (!this.wsjtxExe) this.problems.add('WSJT-X is not installed on this computer.');
    if (this.manage() && !this.rigctldExe) this.problems.add('rigctld (hamlib) was not found: it comes with WSJT-X.');
    const out: Record<string, unknown> = {
      version: this.version, platform: this.p.name, host: hostname(), arch: arch(),
      wsjtx: { found: !!this.wsjtxExe, path: this.wsjtxExe ?? undefined, version: this.wsjtxVersion, running: this.wsjtxExe ? (await this.p.processes(this.p.wsjtxImage).catch(() => [])).length > 0 : false },
      hamlib: { found: !!this.rigctldExe, path: this.rigctldExe ?? undefined },
      radio: { present: this.radioPresent, answering: this.rigState === 'ok', detail: this.rigState === 'radio' ? 'rigctld runs, the radio does not answer' : undefined },
      rigctld: { port: this.rigPort(), addresses: this.lanAddresses() },
      civ: this.config.civ ? {
        port: this.config.civ.port,
        radios: this.civRadios.map((r) => ({ model: r.radio.model, address: r.radio.address.toString(16).toUpperCase().padStart(2, '0'), tcp: r.tcp, answering: r.radio.state.answering, detail: r.listening ?? r.radio.state.detail })),
      } : undefined,
      jobs: this.jobs, problems: [...this.problems], update: this.updateState,
    };
    if (full) { out.devices = this.devices; if (this.models) out.models = this.models; }
    return out;
  }

  // ── hello: config in, report out, update when idle ──────────────────────────────────────────────────────────
  async discover(): Promise<void> {
    const w = await this.p.findWsjtx(this.config.wsjtx?.path);
    this.wsjtxExe = w?.exe ?? null; this.wsjtxVersion = w?.version;
    this.rigctldExe = await this.p.findRigctld(this.wsjtxExe ?? undefined);
    this.devices = await this.p.devices().catch((e: Error) => { log('devices', e.message); return this.devices; });
    if (!this.models && this.rigctldExe) this.models = await listModels(this.rigctldExe).catch(() => null);
  }

  async helloStep(): Promise<number> {
    const full = this.now() >= this.fullReportAt;
    if (full) { await this.discover(); this.fullReportAt = this.now() + 10 * 60_000; }
    try {
      const a = await this.client.call<HelloAnswer>('/api/station/hello', await this.report(full), 20_000);
      const radioChanged = JSON.stringify(a.config.radio ?? null) !== JSON.stringify(this.config.radio ?? null);
      const wsjtxMoved = (a.config?.wsjtx?.path ?? '') !== (this.config.wsjtx?.path ?? '');
      // the old rigctld is let go under the old settings: the unkey goes to its port
      const restartRig = radioChanged && this.rigWanted;
      if (restartRig) { log('rigctld', 'the radio settings changed: starting rigctld again'); await this.stopRigctld(); }
      this.hello = a; this.config = a.config ?? {};
      this.saveConfig(this.config);
      this.serverOk();
      this.set('server', 'ok', `${this.client.server}, version ${a.server.version}`);
      // a WSJT-X path from the site is looked for now, not at the next full report 10 minutes on
      if (wsjtxMoved) await this.discover();
      if (restartRig) await this.startRigctld();
      if (!this.manage()) await this.dropHidden();
      await this.replaceOpenRigctld(a);
      await this.settingsStep(a);
      await this.updateStep(a);
    } catch (e) {
      const m = (e as Error).message;
      this.set('server', 'error', m);
      if ((e as { status?: number }).status === 401) this.problems.add(m);
      return 30_000;
    }
    return 60_000;
  }

  // ── radio watch ─────────────────────────────────────────────────────────────────────────────────────────────
  /**
   * What went: the radio's port, or its sound card. A port still there with no sound card of any kind is the Windows
   * session, not the radio: Remote Desktop takes the session's sound until someone logs in at the PC itself
   * (2026-12-17: "radio disconnected (COM6 gone)" was logged while COM6 never left).
   */
  async whyGone(port: string): Promise<string> {
    const d = await this.p.devices().catch(() => null);
    if (!d) return `${port} or the radio's sound card is gone`;
    if (!d.serial.some((x) => x.path === port)) return `${port} gone`;
    if (!d.capture.length && !d.playback.length) return `${port} is still there, but this session sees no sound cards at all; Remote Desktop takes them, so log in at the PC itself (or reattach the session to the console) to bring the radio back`;
    return `${port} is still there, the radio's sound card is not`;
  }

  async watchStep(): Promise<number> {
    // sleep is held off while the station is on, and let go again after
    const at = this.rigAt();
    await this.p.power?.(this.stationOn && this.manage(), at.port, at.host);
    if (!this.hello) return 5000; // nothing until the server has said what the radio is
    if (this.recovering) return 2000;
    if (!this.manage()) {
      // WSJT-X and rigctld are run by hand: the helpers run whenever their sound device is there
      if (!this.stationOn) { this.stationOn = true; this.set('radio-watch', 'off', 'WSJT-X and rigctld are not started by the station app'); }
      return 5000;
    }
    const r = this.config.radio;
    if (!r?.port) { this.set('radio-watch', 'waiting', 'no radio chosen yet'); return 5000; }
    let now: boolean;
    // on its own: a sound or device look that fails must not hide a WSJT-X that died
    await this.checkWsjtxRunning();
    try { now = await this.p.radioPresent(r.port, this.config.audio?.capture); } catch (e) { this.set('radio-watch', 'error', (e as Error).message); return 5000; }
    if (now === this.seen) this.seenCount++; else { this.seen = now; this.seenCount = 1; }
    if (this.seenCount >= 2 && now !== this.radioPresent) {
      this.radioPresent = now;
      if (now) { this.goneWhy = null; log('radio-watch', `radio connected (${r.port}): starting rigctld, WSJT-X and the helpers`); await this.startStation(); }
      else {
        this.goneWhy = await this.whyGone(r.port);
        log('radio-watch', `radio disconnected (${this.goneWhy}): stopping the helpers, WSJT-X and rigctld`);
        await this.stopStation();
      }
    }
    this.set('radio-watch', 'ok', this.radioPresent ? 'radio connected' : this.goneWhy ? `radio not connected: ${this.goneWhy}` : 'radio not connected');
    return 5000;
  }

  /** Every 30 s while the station is on: WSJT-X started here or seen running, and gone since (closed or quit), is
   *  reported, not hidden, and the radio unkeyed. */
  async checkWsjtxRunning(): Promise<void> {
    // (also with the station off: one started by Restart radio or by hand may die keyed all the same)
    if (!this.wsjtxExe || this.now() < this.nextWsjtxCheck) return;
    this.nextWsjtxCheck = this.now() + 30_000;
    // a failed look counts as running
    if ((await this.p.processes(this.p.wsjtxImage).catch(() => [{ pid: 0, cmd: '' }])).length) { this.wsjtxSeen = true; return; }
    // one that was open while its job waits (settings to change) or is in error counts too
    const ok = this.jobs.wsjtx?.state === 'ok';
    if (!ok && !this.wsjtxSeen) return;
    this.wsjtxSeen = false;
    if (ok) this.set('wsjtx', 'off', 'not running: it was closed or quit. Start WSJT-X on the site starts it again');
    await this.wsjtxClosed();
  }

  /** "Start WSJT-X" from the site: started if it is not running; one that runs but sends the server nothing is
   *  halted, closed, the radio unkeyed through rigctld, and started fresh. */
  async startWsjtxFromSite(): Promise<void> {
    // (not while the sound card is restarted: that ends with WSJT-X started)
    if (!this.wsjtxExe || !this.manage() || this.recovering) return;
    this.lastWsjtxRestart = this.now();
    // the way out of a radio that only ever refuses 'T 0' (a person has looked at it and pressed Start): not while it
    // says it transmits, nor when the refusal was rigctld not reaching it
    if (this.unkeyRefused >= 3 && !this.saidKeyed && this.refusedCode !== -5 && this.refusedCode !== -6) {
      log('rigctld', "started by hand although the radio refuses 'T 0'");
      this.offKey(); this.startedOnce = true; this.wsjtxSeen = false; this.wsjtxDeferred = false;
    }
    // (a failed look counts as running: what keys is halted before anything is done to it)
    if ((await this.p.processes(this.p.wsjtxImage).catch(() => [{ pid: 0, cmd: '' }])).length) {
      log('wsjtx', 'start asked from the site, but WSJT-X runs without sending: closing it first');
      await this.haltAndCloseWsjtx();
      await this.pause(2000);
    } else log('wsjtx', 'start asked from the site');
    await this.startWsjtx();
  }

  /** Halt and unkey before what keys is closed (and, after 20 s, killed); then once more, as after any close. */
  private async haltAndCloseWsjtx(): Promise<void> {
    await this.haltBeforeRigStop();
    await this.unkeyWithin(3000);
    log('wsjtx', `close: ${await this.p.closeWsjtx(20_000).catch((e: Error) => e.message)}`);
    await this.wsjtxClosed();
  }

  /** After any close, kill or disappearance of WSJT-X: it may have left the radio keyed over CAT. */
  private async wsjtxClosed(): Promise<void> {
    this.wsjtxSeen = false;
    if (!this.hasRig()) return;
    this.mayBeKeyed = true;
    await this.unkeyWithin(5000);
  }

  private hasRig(): boolean { return !!this.config.radio?.model; }

  async startStation(): Promise<void> {
    if (!this.rigWanted) await this.startRigctld();
    await this.pause(3000);
    if (this.wsjtxExe) {
      try {
        if (!(await this.p.processes(this.p.wsjtxImage)).length) await this.startWsjtx();
        else { this.wsjtxSeen = true; this.set('wsjtx', 'ok', 'already running'); } // so its quitting later is noticed too
      } catch (e) {
        // no second one is started on a guess: the next look that works says whether it runs
        this.wsjtxSeen = true; this.wsjtxOwed = true; this.set('wsjtx', 'waiting', `could not see whether it runs: ${(e as Error).message}`);
      }
    }
    this.stationOn = true;
    this.nextRig = this.now() + 30_000;
  }

  async stopStation(): Promise<void> {
    this.rigStopping++;
    try {
      // the helpers first: the drive job would otherwise start rigctld again
      this.stationOn = false; this.wsjtxDeferred = false; this.wsjtxOwed = false;
      await this.letGoOfRadio('the station is stopping');
      await this.p.noiseStop(); this.noiseStarted = false;
      if (this.wsjtxExe) {
        log('wsjtx', `close: ${await this.p.closeWsjtx(20_000).catch((e: Error) => e.message)}`);
        await this.wsjtxClosed();
      }
      await this.stopRigctld();
      this.rigState = null; this.radioDown = false; this.rigBad = 0; this.needWsjtx = false;
    } finally { this.rigStopping--; }
  }

  // ── rigctld ─────────────────────────────────────────────────────────────────────────────────────────────────
  rigArgs(at: RigAddr = this.pickRigAddr()): string[] {
    const r = this.config.radio!;
    const a = ['-m', String(r.model), '-r', r.port, '-s', String(r.baud ?? 19200)];
    if (r.civ) a.push('-c', r.civ.startsWith('0x') ? r.civ : `0x${r.civ}`);
    if (r.extra) a.push('-C', r.extra);
    // hidden, with the guard on the station's port. The first port is never used (the last one counts): it is how an
    // app of an older version, put back over this one, still knows this rigctld as the one on its port and replaces it
    a.push(`--port=${this.rigPort()}`, '-T', at.host, '-t', String(at.port));
    return a;
  }

  async rigctldPids(): Promise<number[]> {
    return (await this.rigctldScan()).pids;
  }

  /** `pids`: ours, which may be killed. `unreadable`: ones whose command line cannot be read, which count as running and
   *  are never killed. */
  private async rigctldScan(): Promise<{ pids: number[]; unreadable: number; failed: boolean }> {
    const port = String(this.rigPort());
    let failed = false;
    const all = (await Promise.all(this.p.rigctldImages.map((i) => this.p.processes(i).catch(() => { failed = true; return []; })))).flat();
    const unreadable = all.filter((x) => !x.cmd?.trim()).length;
    const ours = all.filter((x) => x.cmd?.trim() && (new RegExp(`(-t|--port)[ =]?${port}(\\s|$)`).test(x.cmd) || !/-t\s/.test(x.cmd)));
    // where it listens is read back from its own command line
    const guarded = ours.map((x) => addrInCmd(x.cmd)).find((a) => a);
    if (guarded) { this.setHidden(guarded); this.openRigctld = false; }
    else if (ours.length) {
      // (every version before this one started it with -T 0.0.0.0)
      this.openRigctld = ours.some((x) => /-T\s*0\.0\.0\.0(\s|$)/.test(x.cmd));
      this.setHidden(null);
    }
    return { pids: ours.map((x) => x.pid), unreadable, failed };
  }

  /** Whether a rigctld runs, and whether that is known. A look at the programs that failed is "do not know": then one
   *  that takes connections on its port runs. */
  private async rigctldLook(): Promise<{ running: boolean; sure: boolean }> {
    const { pids, unreadable, failed } = await this.rigctldScan();
    if (pids.length || unreadable) return { running: true, sure: true };
    if (!failed) return { running: false, sure: true };
    const listens = await new Promise<boolean>((r) => {
      const c = createConnection(this.rigAt());
      const end = (ok: boolean) => { clearTimeout(t); c.destroy(); r(ok); };
      const t = setTimeout(() => end(false), 3000);
      c.once('connect', () => end(true)).once('error', () => end(false));
    });
    return { running: listens, sure: false };
  }

  async startRigctld(): Promise<void> {
    this.rigWanted = true;
    if (!this.rigctldExe || !this.config.radio?.model) { this.set('rigctld', 'waiting', !this.rigctldExe ? 'rigctld not found' : 'no radio chosen'); return; }
    if ((await this.rigctldLook()).running) {
      this.set('rigctld', 'ok', 'already running');
      // a hidden one found with no guard up: an app before this one ended, and since then nothing could unkey through
      // the station's port. The key comes off, and a WSJT-X that lost its radio link is started again
      if (this.hidden && !this.guard.listening && this.hasRig()) {
        this.mayBeKeyed = true;
        if (this.wsjtxExe && (await this.p.processes(this.p.wsjtxImage).catch(() => [])).length) this.needWsjtx = true;
      }
      this.unkeySoon();
    } else this.spawnRigctld();
    await this.guardUp();
  }

  private spawnRigctld(): void {
    const at = this.pickRigAddr();
    this.setHidden(at);
    this.openRigctld = false;
    const exe = this.rigctldExe!, args = this.rigArgs(at);
    const c = spawn(exe, args, { detached: true, stdio: 'ignore', windowsHide: true, cwd: dirname(exe) });
    this.rigChild = c;
    // (where it listens is not for the log or the site)
    this.set('rigctld', 'ok', `started: ${args.slice(0, args.indexOf('-T')).join(' ')}`);
    this.unkeySoon(); // (also the start again after it exits)
    c.on('exit', (code) => {
      if (this.rigChild !== c) return;
      this.rigChild = null;
      log('rigctld', `exited with code ${code}`);
      // whatever keyed through it cannot unkey now
      this.mayBeKeyed = true;
      void this.haltBeforeRigStop().catch((e: Error) => log('rigctld', `Halt Tx: ${e.message}`));
      // like the old .cmd loop: started again after 2 s while it is wanted
      if (this.rigWanted) setTimeout(() => { if (this.rigWanted && !this.rigChild) void this.rigctldLook().then(async (l) => { if (!l.running && this.rigWanted) { this.spawnRigctld(); await this.guardUp(); } }).catch((e: Error) => log('rigctld', `not started again: ${e.message}`)); }, 2000);
    });
    c.on('error', (e) => { log('rigctld', `could not start ${exe}: ${e.message}`); if (this.rigChild === c) this.rigChild = null; });
  }

  /** Before rigctld is stopped under a running WSJT-X: Halt Tx, and a moment for WSJT-X to unkey through rigctld,
   *  so the radio is never left keyed with nothing left to unkey it. */
  async haltBeforeRigStop(): Promise<void> {
    if (!this.wsjtxExe || !(await this.wsjtxMayRun())) return;
    if (this.hasRig()) this.mayBeKeyed = true; // it uses the rigctld about to go
    log('rigctld', `Halt Tx first: ${await this.p.pressHaltTx().catch((e: Error) => e.message)}`);
    await this.pause(1500);
  }

  /** Everything that keys lets go of the radio: a picture ends, WSJT-X is halted. */
  private async letGoOfRadio(why: string): Promise<void> {
    // a 'T 1' on its way ends first, so that the unkey comes after it
    for (let i = 0; i < 500 && this.keying; i++) await sleep(20);
    await this.sstvEnd('stopped', why);
    await this.haltBeforeRigStop();
  }

  /** The only way rigctld is stopped by this app: the radio is let go of and unkeyed, within a bounded time, first. */
  async stopRigctld(): Promise<void> {
    this.rigStopping++;
    try {
      await this.letGoOfRadio('the radio link is stopping');
      await this.unkeyWithin(8000);
      this.rigWanted = false;
      const c = this.rigChild; this.rigChild = null;
      c?.kill();
      for (const pid of await this.rigctldPids()) this.p.kill(pid);
      this.set('rigctld', 'off');
    } finally { this.rigStopping--; }
  }

  /** False when it is put off (at most one restart in two minutes unless forced): still owed then. */
  async restartWsjtx(why: string, force = false): Promise<boolean> {
    if (!this.wsjtxExe || !this.manage()) return true;
    if (this.recovering) return false;
    if (!force && this.now() - this.lastWsjtxRestart < 120_000) return false;
    this.lastWsjtxRestart = this.now();
    log('wsjtx', `restarting WSJT-X: ${why}`);
    await this.haltAndCloseWsjtx();
    await this.pause(2000);
    await this.startWsjtx();
    return true;
  }

  /** rigctld answers 't' with nothing, not even an error. */
  private async rigctldSilent(): Promise<boolean> {
    // 8 s, as the health look gives the frequency: a rigctld that is only slow is not cut off in a transmission (two
    // looks in a row must hear nothing; a test that shortens the waits shortens this one too)
    const limit = Math.min(8000, Math.max(500, (8000 * this.rigSettleMs) / 600));
    return this.rig(['t'], (x) => x.includes('\n'), limit).then((t) => !t.trim(), () => true);
  }

  async rigStep(): Promise<number> {
    if (!this.stationOn || !this.manage() || !this.rigWanted) return 5000;
    if (this.now() < this.nextRig) return Math.min(5000, this.nextRig - this.now());
    this.nextRig = this.now() + 30_000;
    const { running, sure } = await this.rigctldLook();
    // (not seen is not gone: nothing is unkeyed on a guess)
    // (the guard is put back if it could not listen before, or stopped)
    await this.guardUp();
    let state: 'ok' | 'radio' | 'dead' | 'gone' = running ? await rigHealth(this.rigAt().port, this.rigAt().host) : sure ? 'gone' : 'dead';
    // while the radio may be keyed, by this app or by a running WSJT-X (whose own unkey may get lost here), a rigctld
    // that says nothing at all is a hung one, not a radio that is off (that one gets an error for an answer): it is
    // replaced, or nothing could ever unkey
    if (state === 'radio' && (this.mayBeKeyed || (this.hasRig() && this.wsjtxExe && await this.wsjtxMayRun()))
      && await this.rigctldSilent()) state = 'dead';
    this.rigState = state;
    if (state === 'ok') {
      this.rigBad = 0; this.rigBackoff = 30_000;
      if (this.radioDown) { log('rigctld', 'radio answering again'); await this.unkeyStep(); }
      // (read after the unkey: it may have started a fresh WSJT-X, which needs no restart)
      // a restart waits until a picture is over
      const owed = this.radioDown || this.needWsjtx;
      let held = owed && this.pictureActive();
      if (owed && !held) held = !(await this.restartWsjtx('rig back'));
      if (this.on('clock') && (this.radioDown || this.now() >= this.nextClock)) {
        this.nextClock = this.now() + 3600_000;
        const m = await syncRadioClock(this.rigAt().port, new Date(), this.rigAt().host).catch(() => null);
        if (m) log('rigctld', m);
      }
      this.radioDown = false; this.needWsjtx = held;
      this.set('rigctld', 'ok', 'radio answering');
    } else if (state === 'radio') {
      this.rigBad = 0;
      if (!this.radioDown) log('rigctld', 'radio not answering (off or unplugged?): waiting, nothing restarted');
      this.radioDown = true;
      this.set('rigctld', 'waiting', 'the radio does not answer');
    } else {
      if (state === 'gone' && this.hasRig()) this.mayBeKeyed = true;
      this.rigBad++;
      if (this.rigBad >= 2) {
        log('rigctld', `rigctld ${state}: restarting it`);
        await this.stopRigctld(); await this.startRigctld();
        // a rigctld that keeps failing waits longer each time instead of a restart storm
        this.rigBad = 0; this.needWsjtx = true; this.nextRig = this.now() + this.rigBackoff; this.rigBackoff = Math.min(this.rigBackoff * 2, 600_000);
      }
    }
    return 5000;
  }

  /** "Restart radio" from the site: rigctld fresh, a CAT power-on, WSJT-X fresh, past the watchdog's limits. */
  async restartRadioLink(): Promise<void> {
    if (this.recovering) { log('rigctld', 'restart asked from the site: not while the sound card is restarted'); return; }
    log('rigctld', 'restart asked from the site: rigctld, power on, WSJT-X');
    await this.stopRigctld(); await this.startRigctld();
    await this.pause(5000);
    try { log('rigctld', `power on: ${(await powerOn(this.rigAt().port, this.rigAt().host)).trim()}`); } catch { log('rigctld', 'power on: no answer'); }
    await this.pause(3000);
    await this.restartWsjtx('restart asked from the site', true);
    this.rigBad = 0; this.radioDown = false; this.needWsjtx = false; this.rigBackoff = 30_000;
    this.nextRig = this.now() + 40_000;
  }

  // ── WSJT-X settings and start ───────────────────────────────────────────────────────────────────────────────
  /** What WSJT-X.ini needs changed for this station (nothing is written). */
  wsjtxSettingsEdit(): { ini: string; text: string; next: string; changed: string[] } {
    const ini = this.p.wsjtxIni();
    const text = existsSync(ini) ? readFileSync(ini, 'utf8') : '';
    const st = this.hello?.station ?? {};
    const udpHost = this.hello?.udp?.host ?? new URL(this.client.server).hostname;
    const { text: next, changed } = editIni(text, wantedSettings({
      call: st.callsign, grid: st.grid, rigctldPort: this.rigPort(), udpHost, udpPort: this.hello?.udp?.port ?? 2237,
      soundIn: this.config.audio?.capture, soundOut: this.config.audio?.playback,
    }));
    return { ini, text, next, changed };
  }

  /** WSJT-X already running with settings the station needs changed (it was open before the app, or the server's
   *  settings changed): WSJT-X reads its ini only at start, so it is closed and started again, but only while the
   *  station is idle (no transmission for 30 min, or the radio off). Until then the Station page says it waits. */
  async settingsStep(a: HelloAnswer): Promise<void> {
    if (!this.stationOn || !this.wsjtxExe || !this.manage()) return;
    if (!(await this.p.processes(this.p.wsjtxImage).catch(() => [])).length) return;
    let changed: string[];
    try { changed = this.wsjtxSettingsEdit().changed; } catch { return; }
    if (!changed.length) return;
    const key = changed.join(', ');
    if (key === this.settingsTried) { this.set('wsjtx', 'error', `WSJT-X did not keep these settings after a restart: ${key}`); return; }
    if (!a.idle.idle) { this.set('wsjtx', 'waiting', `settings to change (${key}) wait until the station is idle: ${a.idle.reason}`); return; }
    this.settingsTried = key;   // one try per set of settings: never a restart loop
    await this.restartWsjtx(`its settings need changing (${key})`, true);
  }

  /** Write what the station needs into WSJT-X.ini, only while WSJT-X is closed. Returns the keys changed. */
  async applyWsjtxSettings(): Promise<string[]> {
    if ((await this.p.processes(this.p.wsjtxImage)).length) return [];
    const { ini, text, next, changed } = this.wsjtxSettingsEdit();
    if (!changed.length) return [];
    mkdirSync(dirname(ini), { recursive: true });
    if (text && !existsSync(`${ini}.before-w1giv-station`)) copyFileSync(ini, `${ini}.before-w1giv-station`);
    writeFileSync(ini, next);
    log('wsjtx', `settings written: ${changed.join(', ')}`);
    return changed;
  }

  async startWsjtx(): Promise<void> {
    if (!this.wsjtxExe || this.quitting) return;
    // one that ran and is gone without anyone having looked yet may have left the radio keyed, and so may anything
    // before this app's first start (an app or a container that was stopped while transmitting)
    if ((this.wsjtxSeen || !this.startedOnce) && this.hasRig() && !(await this.p.processes(this.p.wsjtxImage).catch(() => [{ pid: 0, cmd: '' }])).length) {
      // (a computer with no rigctld has nothing to ask)
      if (this.rigctldExe || (await this.rigctldLook()).running) { this.mayBeKeyed = true; this.startedOnce = true; }
    }
    // never beside a radio that may still be keyed: the repeated 'T 0' would cut what it sends (see mayBeKeyed)
    await this.unkeyWithin(3000);
    this.wsjtxDeferred = this.mayBeKeyed;
    if (this.wsjtxDeferred) { this.set('wsjtx', 'waiting', 'starts when the radio is back on receive'); return; }
    await this.applyWsjtxSettings().catch((e: Error) => log('wsjtx', `settings not written: ${e.message}`));
    // asked again: a rigctld may have died while the settings were written
    if (this.mayBeKeyed) { this.wsjtxDeferred = true; return; }
    this.p.startWsjtx(this.wsjtxExe);
    this.wsjtxSeen = true;
    // a fresh one owes no restart, for the radio's return or for a new rigctld
    this.wsjtxOwed = false; this.needWsjtx = false; this.radioDown = false;
    this.set('wsjtx', 'ok', 'started');
  }

  // ── drive: the radio's transmit level, and the presses the server asks for ────────────────────────────────────
  async driveStep(): Promise<number> {
    const device = this.config.audio?.playback;
    if (!this.stationOn || !this.on('drive') || !device) { this.set('drive', 'off'); return 5000; }
    try {
      const vol = await this.p.volumeGet(device);
      if (vol < 0) { this.set('drive', 'waiting', `no playback device named like ${device}`); return 30_000; }
      if (this.now() >= this.nextHold) { this.nextHold = this.now() + 5000; this.hold = await this.p.hold(false).catch(() => null); }
      const r = await this.client.call<{ volume?: number | null; pollMs?: number; tickHold?: boolean; txDf?: number; txNext?: number; enableTx?: boolean; restartRig?: boolean; restartWsjtx?: boolean; startWsjtx?: boolean }>(
        '/api/wsjtx/audio', { volume: Math.round(vol * 1000) / 1000, hold: this.hold, slot: true }, 5000);
      if (r.volume !== null && r.volume !== undefined) await this.p.volumeSet(device, r.volume);
      if (r.tickHold) this.hold = await this.p.hold(true).catch(() => null);
      if (r.txDf) logChange('drive.txdf', `Tx frequency ${r.txDf} Hz: ${await this.p.setTxDf(r.txDf).catch((e: Error) => e.message)}`);
      // even or odd before Enable Tx: the next period to start is ours (up to half a second into it still counts)
      const asked = this.now();
      let slotOk = true;
      for (let again = true; r.txNext && again && !this.quitting;) {
        const n = Math.ceil((this.now() - 500) / r.txNext);
        const said = await this.p.setTxFirst(n % 2 === 0).catch((e: Error) => e.message);
        log('drive', `Tx even/1st for the next period: ${said}`);
        // ticked too late for that period: the one after it, while Enable Tx is still off
        again = !!r.enableTx && this.now() > n * r.txNext + 500 && this.now() - asked < 2500;
        // with the wrong slot or after a long wait it is not pressed: it could start mid-period, or after a Halt
        slotOk = (said === 'set' || said === 'already so') && !again && this.now() - asked < 2500;
        if (!slotOk && said !== 'set' && said !== 'already so') break;
      }
      if (r.enableTx && slotOk && !this.quitting) log('drive', `Enable Tx asked by the server: ${await this.p.pressEnableTx().catch((e: Error) => e.message)}`);
      if (r.restartRig && this.manage()) await this.restartRadioLink();
      else if (r.startWsjtx && this.manage()) await this.startWsjtxFromSite();
      if (r.restartWsjtx) await this.restartWsjtx('keyed with 0 W out: no audio reaching the radio');
      this.serverOk();
      this.set('drive', 'ok', `level ${Math.round(vol * 100)}%`);
      return r.pollMs && r.pollMs > 0 ? r.pollMs : 5000;
    } catch (e) {
      this.set('drive', 'error', (e as Error).message);
      return 10_000;
    }
  }

  // ── noise: the receive audio meter ───────────────────────────────────────────────────────────────────────────
  async noiseStep(): Promise<number> {
    const device = this.config.audio?.capture;
    // the capture also feeds SSTV pictures: it runs while either wants it, the meter is posted only for the Noise page
    if (this.recovering) return 1000;
    if (!this.stationOn || !(this.on('noise') || this.sstvListen) || !device) { if (this.noiseStarted) { await this.p.noiseStop(); this.noiseStarted = false; } this.audioAt = 0; if (this.cardWait !== null) { this.cardWait = null; this.set('audio', 'off'); } this.set('noise', 'off'); return 5000; }
    let d = await this.p.noiseDrain().catch(() => null);
    if (this.noiseStarted && d) {
      if (d.blocks.length && this.cardWait !== null) {
        this.set('audio', 'ok', `receive audio back at ${new Date(this.now()).toISOString().slice(11, 16)} UTC after a sound card restart (${this.cardWait} s without)`);
        this.cardWait = null;
      }
      if (d.blocks.length || !this.audioAt) this.audioAt = this.now();
      else if (this.now() - this.audioAt > AUDIO_DEAD_MS) {
        if (this.cardWait !== null) {
          this.cardWait = null;
          this.set('audio', 'error', 'the sound card was restarted but still sends no receive audio: turn the radio off and on');
        }
        await this.soundCardDead(device);
      }
    }
    if ((!this.noiseStarted || (d && d.idleMs > 10_000)) && this.now() >= this.nextNoiseStart) {
      const e = await this.p.noiseStart(device).catch((x: Error) => x.message);
      this.noiseStarted = e === ''; this.nextNoiseStart = this.now() + 30_000;
      logChange('noise.device', this.noiseStarted ? `listening to ${device}` : `could not listen: ${e}`);
      d = await this.p.noiseDrain().catch(() => null);
    }
    if (!this.on('noise')) { this.set('noise', this.noiseStarted ? 'ok' : 'waiting', 'listening for SSTV only'); return 1000; }
    const body = `{"sent":${this.now()},"device":${JSON.stringify(d?.device ?? '')},"error":${JSON.stringify(d?.error ?? '')},"blocks":${JSON.stringify(d?.blocks ?? [])}}`;
    try {
      const r = await this.client.call<{ pollMs?: number }>('/api/noise/audio', body, 5000);
      this.serverOk();
      this.set('noise', this.noiseStarted ? 'ok' : 'waiting', this.noiseStarted ? undefined : d?.error || 'the device is not there');
      return r.pollMs && r.pollMs > 0 ? r.pollMs : 1000;
    } catch (e) { this.set('noise', 'error', (e as Error).message); return 5000; }
  }

  /** No receive audio from a sound card that is there: see `audio` at the top. */
  async soundCardDead(device: string): Promise<void> {
    if (this.recovering || !this.manage() || !this.p.restartSoundCard || this.now() < this.nextCardTry) return;
    // a transmission or a picture under way ends first
    if (this.keying || this.pictureActive()) return;
    const secs = Math.round((this.now() - this.audioAt) / 1000);
    this.cardRestarts = this.cardRestarts.filter((t) => this.now() - t < 3_600_000);
    if (this.cardRestarts.length >= 3) {
      this.nextCardTry = this.now() + 60_000;
      // (the same words each time: every change of the job is an event on the server)
      this.set('audio', 'error', `no receive audio from ${device}, and it stopped 3 times in the last hour: turn the radio off and on`);
      return;
    }
    // from here nothing this app does keys (ptt refuses), and the guard closes so nothing else reaches rigctld
    this.recovering = true;
    this.guard.close();
    this.cardRestarts.push(this.now());
    const wsjtx = !!this.wsjtxExe;
    try {
      log('audio', `no receive audio from ${device} for ${secs} s with the radio connected: restarting its sound card`);
      this.set('audio', 'restarting', `no receive audio for ${secs} s`);
      if (wsjtx) await this.haltAndCloseWsjtx();
      await this.p.noiseStop(); this.noiseStarted = false;
      // the sound card is only touched with the radio known to be on receive, and no picture on its way
      if (this.hasRig()) { this.mayBeKeyed = true; await this.unkeyWithin(5000); }
      if ((this.hasRig() && this.mayBeKeyed) || this.keying || this.pictureActive()) {
        this.set('audio', 'error', 'the radio did not confirm it is on receive: the sound card was not restarted. Turn the radio off and on');
        return;
      }
      const why = await this.p.restartSoundCard();
      if (why) {
        this.set('audio', 'error', `the sound card could not be restarted: ${why}. Turn the radio off and on`);
        return;
      }
      // WSJT-X opens the card again only once Windows lists it again
      const r = this.config.radio;
      let back = false;
      for (let i = 0; i < 15 && !back; i++) {
        back = await this.p.radioPresent(r?.port ?? '', device).catch(() => false);
        if (!back) await this.pause(2000);
      }
      if (!back) { this.set('audio', 'error', 'the sound card did not come back after its restart: turn the radio off and on'); return; }
      this.audioAt = 0;
      this.cardWait = secs;
      this.set('audio', 'restarted', `sound card restarted at ${new Date(this.now()).toISOString().slice(11, 16)} UTC after ${secs} s without receive audio: waiting for audio`);
    } finally {
      this.recovering = false;
      this.nextCardTry = this.now() + 10 * 60_000;
      await this.guardUp();
      if (wsjtx) await this.startWsjtx();
    }
  }

  // ── SSTV ─────────────────────────────────────────────────────────────────────────────────────────────────────
  /** WSJT-X's own transmit level (its Pwr slider, [Common] OutAttenuation in tenths of a dB), so a picture drives the
   * radio as FT8 does at the same Windows playback level. 1 when it cannot be read. */
  wsjtxGain(): number {
    try {
      const v = Number(iniValue(readFileSync(this.p.wsjtxIni(), 'utf8'), 'Common', 'OutAttenuation'));
      return Number.isFinite(v) && v >= 0 && v <= 999 ? Math.pow(10, -v / 200) : 1;
    } catch { return 1; }
  }

  /** The radio may be keyed with nobody left to unkey it. THE RULE: set only for our own 'T 1', and when what keyed is
   *  taken away (WSJT-X closed, killed or gone) or its way to the radio is (rigctld stopped, hung or gone). While it is
   *  set, unkeyStep repeats 'T 0' (never during a picture) and the app starts no WSJT-X: so the repeated 'T 0' never
   *  cuts a transmission of a WSJT-X running normally. It clears when 't' reads receive, or when the radio takes 'T 0'
   *  but cannot say what it does (then a problem is shown). */
  private keyedFlag = false;
  /** The radio may be keyed. Kept on disk too while it is set, so that an app started after this one (a crash, an
   *  update, a logoff) takes the key off. */
  get mayBeKeyed(): boolean { return this.keyedFlag; }
  set mayBeKeyed(v: boolean) { this.keyedFlag = v; if (v) this.noteKeyed(); }
  /** A 'T 1' is under way. */
  keying = false;
  /** WSJT-X was about to be started once: before the first start nobody knows what an app before this one left. */
  private startedOnce = false;
  /** How often the radio has refused 'T 0' while it could not be shown to be on receive, and Hamlib's code for it. */
  unkeyRefused = 0;
  private refusedCode = 0;
  /** What the last 't' said was "transmitting". */
  private saidKeyed = false;
  /** The app is stopping: nothing new is started, pressed or keyed. */
  quitting = false;
  /** The rigctld port an app before this one left keyed (read at start). */
  private keyedPort: number | null = null;
  /** A rigctld is up only to take a key off (the station is stopped). */
  private reviving = false;
  private nextRevive = 0;
  /** rigctld or the station is being stopped: nothing new keys. */
  rigStopping = 0;
  private pttUnreadable = 0;
  private pttUnknown = false;
  /** WSJT-X is to be started once the radio is back on receive. */
  wsjtxDeferred = false;
  /** The station's start could not see whether WSJT-X runs: the first look that works and finds none starts it. */
  wsjtxOwed = false;
  /** The wait past rigctld's memory of a command (see ptt), shorter in tests. */
  rigSettleMs = 600;
  lateWatchMs = 5000;
  /** The other waits, which a test may skip. */
  pause = (ms: number): Promise<unknown> => sleep(ms);

  /** PTT over the station's rigctld: 'T 1' or 'T 0', then read back. True when the radio says it took it. */
  async ptt(on: boolean): Promise<boolean> {
    if (!on) return this.pttTry(false);
    if (this.rigStopping || this.recovering) return false;
    this.mayBeKeyed = true; this.keying = true; this.pttUnreadable = 0;
    try { return await this.pttTry(true); } finally { this.keying = false; }
  }

  private async pttTry(on: boolean): Promise<boolean> {
    let unheard = false;
    for (let i = 0; i < 3; i++) {
      // a stop that came in meanwhile wins: nothing more is tried towards keying after its unkey
      if (on && (this.sstvStopping || this.rigStopping || this.recovering)) break;
      try {
        // 'T 1' is sent once only: one with no answer may still be carried out, and a second would key again after
        // whatever unkeyed the first. The reading is asked for up to three times. ('T 0' is repeated.)
        if (!on || i === 0) {
          try {
            const said = await this.rig([`T ${on ? 1 : 0}`], (t) => /RPRT -?\d+/.test(t), 3000);
            // (-5 is Hamlib's time out, -6 its input or output error: the radio may have had the command)
            unheard ||= on && /RPRT -[56]\b/.test(said);
          } catch (e) {
            // (nothing listening: the command never left)
            unheard ||= on && (e as NodeJS.ErrnoException).code !== 'ECONNREFUSED';
            throw e;
            // again: an unkey that ran while this 'T 1' was on its way saw receive
          } finally { if (on) this.mayBeKeyed = true; }
        }
        // rigctld answers from its memory of our own command for half a second: only after that is it the radio's word
        if (!on) await this.settle();
        const t = await this.rig(['t'], (x) => x.includes('\n'), 3000);
        if (t.trim().split('\n')[0]!.trim() === (on ? '1' : '0')) { if (!on) this.offKey(); return true; }
      } catch { /* tried again */ }
    }
    if (unheard) {
      await this.rig(['T 0'], (t) => t.includes('RPRT'), 3000).catch(() => '');
      await this.watchLateKey();
    }
    return false;
  }

  /** A 'T 1' that got no answer may still be carried out: the radio's PTT is watched for a while, and switched back. */
  private async watchLateKey(): Promise<void> {
    const end = Date.now() + this.lateWatchMs;
    // (a stop ends it: sstvAbort unkeys once more when this is over)
    while (Date.now() < end && !this.sstvStopping) {
      const said = await this.rig(['t'], (x) => x.includes('\n'), 3000).catch(() => '');
      if (said.trim().split('\n')[0]!.trim() === '1') {
        log('sstv', 'the radio keyed late: switching it back to receive');
        await this.rig(['T 0'], (t) => t.includes('RPRT'), 3000).catch(() => '');
      }
      await sleep(Math.max(1, this.lateWatchMs / 10));
    }
  }

  /** While the radio may still be keyed and no picture is going out: 'T 0' (never anything else that writes), read
   *  back. Runs every few seconds, and at once when rigctld starts or the radio answers again. */
  async unkeyStep(): Promise<number> {
    if (this.mayBeKeyed && !this.pictureActive()) { await this.unkeyOnce(); await this.reviveRigctld(); }
    if (((this.wsjtxDeferred && !this.mayBeKeyed) || this.wsjtxOwed) && !this.rigStopping) {
      const running = await this.p.processes(this.p.wsjtxImage).then((v) => v.length > 0).catch(() => null);
      if (running === null) return 3000; // asked again
      const owed = this.wsjtxOwed;
      this.wsjtxDeferred = false; this.wsjtxOwed = false;
      if (!running) await this.startWsjtx();
      else if (owed) { this.wsjtxSeen = true; this.set('wsjtx', 'ok', 'already running'); }
    }
    return 3000;
  }

  /** The radio may be keyed and the station is stopped, so no rigctld runs: one is started for the unkey alone, and
   *  stopped again. (While the station runs, rigStep starts it.) */
  private async reviveRigctld(): Promise<void> {
    const port = this.config.radio?.port;
    // (one wanted while the station is off, after Restart radio, has no watchdog but this)
    const not = () => (this.rigWanted && this.stationOn) || this.rigStopping > 0 || this.reviving;
    if (!this.mayBeKeyed || !this.manage() || not() || !this.rigctldExe || !this.hasRig() || !port || this.now() < this.nextRevive) return;
    if ((await this.rigctldLook()).running) {
      if (!(await this.rigctldSilent())) return;
      // one that is hung can never unkey: it goes, as rigStep does with it while the station runs
      for (const pid of await this.rigctldPids()) this.p.kill(pid);
    }
    // a serial port that is not there cannot be spoken to
    if (!(await this.p.radioPresent(port).catch(() => false))) return;
    if (not()) return;
    this.reviving = true;
    this.nextRevive = this.now() + 30_000;
    try {
      log('rigctld', 'the radio may still be keyed: rigctld for the unkey');
      this.spawnRigctld();
      const end = Date.now() + (6000 * this.rigSettleMs) / 600 + 200;
      while (this.mayBeKeyed && Date.now() < end) {
        await sleep(Math.max(10, this.rigSettleMs));
        await this.unkeyOnce();
      }
    } finally { this.reviving = false; }
    // (a station that started meanwhile keeps it; asked again, as it may have changed while this waited)
    if (this.rigWanted as boolean) return;
    const c = this.rigChild; this.rigChild = null;
    c?.kill();
    this.set('rigctld', 'off');
  }

  private pictureActive(): boolean { return !!this.sstvStarting || this.sstv?.state === 'playing'; }

  private settle(): Promise<unknown> { return sleep(this.rigSettleMs); }

  /** One 'T 0' and a read back. False when there is no rigctld to ask. */
  private async unkeyOnce(): Promise<boolean> {
    try {
      const r = await this.rig(['T 0'], (t) => /RPRT -?\d+/.test(t), 3000);
      const refused = Number(/RPRT (-?\d+)/.exec(r)?.[1] ?? -1);
      // past rigctld's memory of the command (see ptt)
      await this.settle();
      // the radio is asked also when it refused: one that reads receive is on receive
      const said = (await this.rig(['t'], (x) => x.includes('\n'), 3000)).trim().split('\n')[0]!.trim();
      if (this.keying) return true;
      this.saidKeyed = said === '1';
      // (-4 and -11: Hamlib 4.7.1 rig.h RIG_ENIMPL and RIG_ENAVAIL, a radio or setup with no PTT over CAT)
      const noPtt = refused === -4 || refused === -11;
      if (said !== '0' && refused !== 0 && !(said.startsWith('RPRT') && noPtt)) {
        this.pttUnreadable = 0; this.refusedCode = refused;
        if (++this.unkeyRefused === 3) { this.problems.add(this.refusal()); log('rigctld', this.refusal()); }
        return true;
      }
      if (said === '0') {
        this.pttUnreadable = 0; this.offKey(); this.pttUnknown = false; this.problems.delete(PTT_UNREADABLE);
        log('rigctld', 'the radio is back on receive');
      } else if (said.startsWith('RPRT')) {
        if (++this.pttUnreadable >= 5) {
          // this radio cannot say: 'T 0' was taken each time, or it has no PTT over CAT at all
          this.pttUnreadable = 0; this.offKey(); this.pttUnknown = true; this.problems.add(PTT_UNREADABLE);
          log('rigctld', PTT_UNREADABLE);
        }
      } else this.pttUnreadable = 0;
    } catch (e) { return (e as NodeJS.ErrnoException).code !== 'ECONNREFUSED'; }
    return true;
  }

  /** unkeyOnce until the radio reads receive, for `limit` at most; not while a picture goes out, unless the radio link
   *  is stopping (the picture has been ended then). */
  private async unkeyWithin(limit: number): Promise<void> {
    // (the limits are for the real wait of 600 ms: a test that shortens it shortens them alike)
    const end = Date.now() + (limit * this.rigSettleMs) / 600;
    while (Date.now() < end && this.mayBeKeyed && (this.rigStopping || !this.pictureActive())) {
      if (!(await this.unkeyOnce())) return;
      if (this.mayBeKeyed) await this.settle();
    }
  }

  /** unkeyStep as soon as a rigctld just started can be listening. */
  private unkeySoon(): void { setTimeout(() => void this.unkeyStep(), 1000).unref(); }

  /** Back to receive after a picture that did not start: `why`, and that the radio may still be keyed when it is. */
  private async unkeyed(why: string): Promise<string> {
    return (await this.ptt(false)) ? why : `${why}; the radio did not confirm it went back to receive`;
  }

  /** End the picture: the unkey and the sound stop run together, so a stuck player cannot keep the radio keyed. */
  async sstvEnd(state: 'done' | 'stopped' | 'error', why?: string): Promise<void> {
    const s = this.sstv;
    if (!s || s.state !== 'playing') return;
    const [off] = await Promise.all([this.ptt(false), this.p.playStop().catch(() => {})]);
    s.state = state; s.error = off ? why : `${why ? `${why}; ` : ''}the radio did not confirm it went back to receive`;
    log('sstv', `picture ${s.id} ${state}${s.error ? `: ${s.error}` : ''}`);
    try { unlinkSync(s.path); } catch { /* gone */ }
  }

  async sstvStart(job: { id: number; seconds: number }): Promise<void> {
    const device = this.config.audio?.playback;
    // a name of its own: a second station app on this computer must not take the file away between the key and the sound
    const path = join(tmpdir(), `w1giv-sstv-${job.id}-${process.pid}-${pictures++}.wav`);
    const s: NonNullable<Agent['sstv']> = { id: job.id, state: 'playing', startedAt: this.now(), seconds: job.seconds, path };
    this.sstv = s;
    const fail = (why: string) => { s.state = 'error'; s.error = why; log('sstv', `picture ${job.id} not sent: ${why}`); try { unlinkSync(path); } catch { /* never written */ } };
    // the app may be stopping, or the picture ended, while this awaited: then nothing keys, and a key already sent comes off
    const gone = () => this.sstvStopping || this.sstv !== s || s.state !== 'playing';
    if (!device) return fail('no playback device set for the radio');
    let wav: Buffer;
    try { wav = await this.client.bytes(`/api/sstv/agent/wav/${job.id}`); } catch (e) { return fail(`could not fetch it: ${(e as Error).message}`); }
    if (gone()) return;
    const at = wav.indexOf('data');
    if (wav.toString('latin1', 0, 4) !== 'RIFF' || at < 0) return fail('the server sent something that is not a WAV file');
    const g = this.wsjtxGain();
    if (g < 1) for (let i = at + 8; i + 1 < wav.length; i += 2) wav.writeInt16LE(Math.round(wav.readInt16LE(i) * g), i);
    writeFileSync(path, wav);
    if (gone()) { try { unlinkSync(path); } catch { /* gone */ } return; }
    // nothing keys for a picture that cannot be played
    const bad = await this.p.playCheck(device, path).catch((e: Error) => e.message);
    if (bad) return fail(bad);
    if (gone()) { try { unlinkSync(path); } catch { /* gone */ } return; }
    // fetching can take up to 30 s and nothing was asked meanwhile: Stop or Halt may have been pressed. Without the
    // server's word that the picture may still go out, nothing keys
    let last: SstvAnswer;
    try { last = await this.sstvPoll(3000); } catch (e) { return fail(`the server did not say it may still go out: ${(e as Error).message}`); }
    if (gone()) { try { unlinkSync(path); } catch { /* gone */ } return; }
    if (last.cancel === job.id) {
      s.state = 'stopped'; s.error = 'stopped from the site';
      log('sstv', `picture ${job.id} stopped from the site before it was keyed`);
      try { unlinkSync(path); } catch { /* gone */ }
      return;
    }
    if (!(await this.ptt(true))) return fail(await this.unkeyed('the radio did not key (rigctld)'));
    if (gone()) { await this.ptt(false); return; }
    // keyed from here: a player that hangs is not waited for
    const started = await this.player(this.p.playStart(device, path).catch((x: Error) => x.message));
    const e = started ?? 'the player did not start the picture';
    if (started === null) void this.p.playStop().catch(() => {});
    if (e) return fail(await this.unkeyed(e));
    if (gone()) { await Promise.all([this.ptt(false), this.p.playStop().catch(() => {})]); return; }
    log('sstv', `picture ${job.id}: keyed, playing ${job.seconds} s at ${Math.round(20 * Math.log10(g) * 10) / 10} dB`);
  }

  private sstvPlaying() {
    return this.sstv ? { id: this.sstv.id, state: this.sstv.state, ...(this.sstv.error ? { error: this.sstv.error } : {}) } : undefined;
  }

  /** Tell the server what this app does for SSTV and hear what it wants. Throws when it does not answer. */
  private async sstvPoll(timeoutMs: number): Promise<SstvAnswer> {
    const r: SstvAnswer = await this.client.call('/api/sstv/agent', { listening: this.sstvListen && this.noiseStarted, canPlay: !!this.config.audio?.playback && this.manage() && this.stationOn, device: this.config.audio?.capture ?? '', playing: this.sstvPlaying() }, timeoutMs);
    this.sstvOk = this.now(); this.serverOk();
    return r;
  }

  /** The sound player or recorder, given 5 s (null after that): while a picture is keyed nothing may wait on one that hangs. */
  private async player<T>(call: Promise<T>): Promise<T | null> {
    // (the limit is for the real wait of 600 ms: a test that shortens it shortens this alike)
    const limit = Math.max(100, (5000 * this.rigSettleMs) / 600);
    let timer: NodeJS.Timeout | undefined;
    const late = new Promise<null>((r) => { timer = setTimeout(() => r(null), limit); });
    try { return await Promise.race([call, late]); } finally { clearTimeout(timer); }
  }

  async sstvStep(): Promise<number> {
    const s = this.sstv;
    if (s?.state === 'playing') {
      const st = await this.player(this.p.playState().catch(() => null)) ?? { playing: false, error: 'the player did not answer' };
      if (!st.playing) await this.sstvEnd(st.error ? 'error' : 'done', st.error || undefined);
      else if (this.now() - s.startedAt > (s.seconds + 10) * 1000) await this.sstvEnd('error', 'it ran past its length');
    }
    const playing = this.sstvPlaying();
    let r: SstvAnswer;
    try {
      r = await this.sstvPoll(5000);
    } catch {
      // the site is the operator's control: without it a picture stops within 10 s
      if (this.sstv?.state === 'playing' && this.now() - this.sstvOk > 10_000) await this.sstvEnd('stopped', 'the server stopped answering');
      return this.sstv?.state === 'playing' ? 1000 : 5000;
    }
    // a finished picture is reported once, then forgotten
    if (playing && playing.state !== 'playing') this.sstv = null;
    if (r.cancel && this.sstv?.state === 'playing' && r.cancel === this.sstv.id) await this.sstvEnd('stopped', 'stopped from the site');
    if (r.job && !this.sstv) { this.sstvStarting = this.sstvStart(r.job); try { await this.sstvStarting; } finally { this.sstvStarting = null; } }
    this.sstvListen = !!r.listen;
    if (this.noiseStarted) {
      const pcm = await this.player(this.p.pcmDrain().catch(() => null)) ?? Buffer.alloc(0);
      if (this.sstvListen && pcm.length) await this.client.call('/api/sstv/agent/audio', { rate: 12_000, pcm: pcm.toString('base64') }, 10_000).catch(() => {});
    }
    this.set('sstv', this.sstv?.state === 'playing' ? 'sending' : this.sstvListen ? (this.noiseStarted ? 'listening' : 'waiting') : 'off');
    return this.sstv?.state === 'playing' ? 1000 : r.pollMs && r.pollMs > 0 ? r.pollMs : 3000;
  }

  /** The app is stopping (an update, a signal): never leave the radio keyed. */
  /** Set by sstvAbort: a picture still being fetched or keyed when the app stops never goes out. */
  sstvStopping = false;
  /** The picture being fetched or keyed right now, so a stop can wait for it before the app exits. */
  sstvStarting: Promise<void> | null = null;
  async sstvAbort(): Promise<void> {
    this.sstvStopping = true;
    const starting = this.sstvStarting;
    if (this.sstv?.state === 'playing') await this.sstvEnd('stopped', 'the station app stopped');
    if (starting) {
      // a key sent while this stop ran could reach rigctld after our unkey: wait for it, then unkey once more. Keying makes
      // no new try once stopping is set, so the one under way ends within 6 s (3 s for T 1, 3 s for the read back)
      await Promise.race([starting.catch(() => {}), new Promise((r) => setTimeout(r, 10_000))]);
      await this.ptt(false);
    } else if (this.mayBeKeyed) await this.ptt(false);
  }

  /** Lets go of the port and starts nothing more (a test ends its app with this). */
  dispose(): void {
    this.quitting = true;
    this.stationOn = false;
    this.rigWanted = false;
    this.guard.close();
  }

  /** The app stops. A picture ends. Where WSJT-X and rigctld go with it (the Linux image, a logoff), WSJT-X is halted
   *  and the radio read back on receive first: nothing may transmit after this. */
  async shutdown(everythingDies: boolean): Promise<void> {
    this.quitting = true;
    if (!everythingDies) return this.sstvAbort();
    this.rigStopping++;
    try {
      // (the Halt goes first and waits for nothing)
      await Promise.all([this.haltBeforeRigStop(), this.sstvAbort()]);
      if (!this.hasRig()) return;
      this.mayBeKeyed = true;
      const end = Date.now() + 10_000;
      while (this.mayBeKeyed && Date.now() < end) {
        await this.unkeyOnce();
        if (this.mayBeKeyed) await this.settle();
      }
      if (this.mayBeKeyed) log('station', 'stopping with the radio not confirmed on receive');
    } finally { this.rigStopping--; }
  }

  // ── control link ─────────────────────────────────────────────────────────────────────────────────────────────
  // Its own check of the server every 15 s (the other jobs may all be off, and hello waits on a device scan), so a
  // Halt comes only from 60 s without any answer. The Halt is pressed again every 5 s until it works.
  async linkStep(): Promise<number> {
    if (this.now() - this.lastServerOk >= 15_000) {
      try { await this.client.call('/api/station/beat', {}, 5000); this.serverOk(); } catch { /* counted below */ }
    }
    if (this.haltedForOutage || this.now() - this.lastServerOk < 60_000) return 5000;
    if (!this.wsjtxExe || !(await this.wsjtxMayRun())) return 5000;
    const secs = Math.round((this.now() - this.lastServerOk) / 1000);
    try {
      const r = await this.p.pressHaltTx();
      // only a press counts: "no WSJT-X window" (no button found) pressed nothing
      if (!String(r).startsWith('pressed')) throw new Error(String(r));
      this.haltedForOutage = true;
      // "pressed" proves Enable Tx off, not a radio on receive
      this.unkeyAfterHalt();
      log('link', `no answer from the server for ${secs} s: Halt Tx in WSJT-X (${r})`);
    } catch (e) {
      this.unkeyAfterHalt();
      // once per change, not every 5 s (so without the seconds); serverOk forgets it for the next silence
      logChange('link.halt', `no answer from the server: Halt Tx did not work (${(e as Error).message}), trying again every 5 s`);
    }
    return 5000;
  }

  /** The server is gone and Halt was tried: nothing may transmit now, so unkeyStep takes the key off. */
  private unkeyAfterHalt(): void { if (this.hasRig()) this.mayBeKeyed = true; }

  // ── CI-V bus ─────────────────────────────────────────────────────────────────────────────────────────────────
  async civStep(): Promise<number> {
    const c = this.config.civ;
    const key = JSON.stringify(c ?? null);
    if (key !== this.civKey) {
      await this.stopCiv();
      this.civKey = key;
      if (c?.port && c.radios?.length) {
        const port = c.port, baud = c.baud ?? 1200;
        const bus = new CivBus((data, waitMs, until) => this.p.serialXfer(port, baud, data, waitMs, until), () => this.p.serialClose(port));
        for (const r of c.radios) {
          try { this.civRadios.push({ radio: new CivRadio(bus, r.model, r.address, this.now), tcp: r.tcp, server: null, listening: null }); } catch (e) { log('civ', (e as Error).message); }
        }
        log('civ', `CI-V bus on ${port} at ${baud} baud: ${this.civRadios.map((r) => `${r.radio.model} on port ${r.tcp}`).join(', ')}`);
      }
    }
    if (!this.civRadios.length) { this.set('civ', 'off'); return 10_000; }
    for (const r of this.civRadios) {
      if (r.server) continue;
      try { r.server = await serveRadio(r.radio, '0.0.0.0', r.tcp); r.listening = null; } catch (e) { r.listening = `port ${r.tcp} is taken: ${(e as Error).message}`; }
    }
    for (const r of this.civRadios) {
      if (this.now() - r.radio.state.at < 60_000) continue;
      await r.radio.getFreq().catch(() => {});
    }
    const ok = this.civRadios.filter((r) => r.radio.state.answering).length;
    const first = this.civRadios.find((r) => !r.radio.state.answering);
    this.set('civ', ok === this.civRadios.length ? 'ok' : ok ? 'warn' : 'error',
      `${ok} of ${this.civRadios.length} answering on ${this.config.civ!.port}${first ? `; ${first.radio.model}: ${first.listening ?? first.radio.state.detail ?? 'not asked yet'}` : ''}`);
    return 15_000;
  }

  async stopCiv(): Promise<void> {
    for (const r of this.civRadios) r.server?.close();
    const port = JSON.parse(this.civKey)?.port as string | undefined;
    if (port) await this.p.serialClose(port).catch(() => {});
    this.civRadios = [];
  }

  // ── NanoVNA ──────────────────────────────────────────────────────────────────────────────────────────────────
  async vnaStep(): Promise<number> {
    if (!this.on('vna')) { this.set('vna', 'off'); return 30_000; }
    const port = await this.p.vnaFind().catch(() => null);
    if (!port && this.vnaOpen) { await this.p.vnaClose(); this.vnaOpen = false; }
    let r: { job?: { id: number; commands: { cmd: string; timeoutMs: number }[] } | null };
    try { r = await this.client.call('/api/vna/agent', { present: !!port, port, host: hostname(), error: this.vnaErr }, 40_000); } catch { return 10_000; }
    if (r.job) {
      let outputs: string[] = [], error: string | null = null;
      try { outputs = await this.p.vnaRun(r.job.commands); this.vnaOpen = true; this.vnaErr = null; } catch (e) { error = (e as Error).message; this.vnaErr = error; this.vnaOpen = false; }
      this.vnaLastUse = this.now();
      await this.client.call('/api/vna/agent/result', { id: r.job.id, outputs, error }, 30_000).catch(() => {});
    }
    if (this.vnaOpen && this.now() - this.vnaLastUse > 15_000) { await this.p.vnaClose(); this.vnaOpen = false; }
    this.set('vna', port ? 'ok' : 'waiting', port ? `NanoVNA on ${port}` : 'no NanoVNA plugged in');
    return 0;
  }

  // ── update ───────────────────────────────────────────────────────────────────────────────────────────────────
  async updateStep(a: HelloAnswer): Promise<void> {
    const want = a.update?.version;
    const file = join(this.home, UPDATE_TRIED);
    // what was tried is on disk: an installer that fails starts this app again, which must not install at once
    let tried: { version: string; at: number; tries: number } | null = null;
    try { tried = JSON.parse(readFileSync(file, 'utf8')); } catch { /* nothing tried yet */ }
    if (tried?.version === this.version) rmSync(file, { force: true });
    if (!want || !RELEASE.test(want) || want === this.version) { this.updateProblem = null; this.updateState = { state: 'current' }; return; }
    if (!a.idle.idle) { this.updateState = { state: 'waiting', detail: `version ${want} waits until the station is idle (${a.idle.reason})` }; return; }
    // put back by the supervisor (Windows) or the host updater (Linux): not installed again
    let failed = '';
    try { failed = readFileSync(join(this.home, FAILED), 'utf8').trim(); } catch { /* none */ }
    if (failed === want) {
      this.updateFailed(want, `version ${want} did not stay up and was put back`);
      this.updateProblem = `Version ${want} did not stay running here, so the one before is back. A newer release is installed when there is one.`;
      return;
    }
    const now = this.now();
    if (tried?.version !== want) tried = null;
    if (tried) {
      // an hour between tries of one version, a day once it has failed three times
      const since = now - tried.at;
      if (since >= 0 && since < (tried.tries >= 3 ? 86_400_000 : 3_600_000)) {
        // the installer may still be at work; after ten minutes it has not worked
        if (since >= 600_000) this.updateFailed(want, `version ${want} did not install (tried ${tried.tries} times)`);
        return;
      }
    }
    // written before anything is installed; without the note nothing is, or it could go round for ever
    try { writeFileSync(file, JSON.stringify({ version: want, at: now, tries: (tried?.tries ?? 0) + 1 })); } catch (e) {
      this.updateFailed(want, `version ${want} is not installed: the try could not be noted (${(e as Error).message})`);
      return;
    }
    try {
      this.updateState = { state: 'installing', detail: `version ${want}` };
      log('update', `updating ${this.version} -> ${want} (the station is idle: ${a.idle.reason})`);
      if (this.p.name === 'win32') await this.updateWindows(want);
      else this.updateLinux(want);
    } catch (e) {
      this.updateFailed(want, (e as Error).message);
    }
  }

  private updateFailed(want: string, why: string): void {
    logChange('update.failed', `failed: ${why}`);
    this.updateState = { state: 'failed', detail: why };
    this.updateProblem = `The update to version ${want} did not work. It is tried again later; its installer can also be run by hand.`;
  }

  /** Download the release's installer and its checksums from GitHub (never from the server), check, run it silently. */
  async updateWindows(version: string, fetchImpl: typeof fetch = fetch): Promise<string> {
    const base = `https://github.com/${REPO}/releases/download/v${version}`;
    const file = `W1GIV-Station-Setup-${version}.exe`;
    const sums = await readText(await fetchImpl(`${base}/SHA256SUMS`, { signal: AbortSignal.timeout(60_000) }), ANSWER);
    const sig = await readText(await fetchImpl(`${base}/SHA256SUMS.sig`, { signal: AbortSignal.timeout(60_000) }), ANSWER);
    if (!releaseSigned(sums, sig, this.releaseKey)) throw new Error(`SHA256SUMS of ${version} is not signed by the W1GIV release key: not installed`);
    const line = sums.split(/\r?\n/).find((l) => l.trim().endsWith(` ${file}`) || l.trim().endsWith(`*${file}`));
    const want = line?.trim().split(/\s+/)[0]?.toLowerCase();
    if (!want || !/^[0-9a-f]{64}$/.test(want)) throw new Error(`SHA256SUMS of ${version} does not list ${file}`);
    const target = join(tmpdir(), file);
    const res = await fetchImpl(`${base}/${file}`, { signal: AbortSignal.timeout(10 * 60_000) });
    if (!res.ok || !res.body) throw new Error(`download of ${file}: HTTP ${res.status}`);
    // counted as it is written; one that does not end, or not well, leaves no file
    await pipeline(Readable.from(chunks(res, PROGRAM)), createWriteStream(target)).catch((e: Error) => { rmSync(target, { force: true }); throw e; });
    // (in pieces: reading it whole would hold the event loop up)
    const hash = createHash('sha256');
    for await (const part of createReadStream(target)) hash.update(part as Buffer);
    const got = hash.digest('hex');
    if (got !== want) throw new Error(`${file} does not match its checksum: not installed`);
    // the installer stops this app, replaces it and starts it again; rigctld keeps running, and WSJT-X is started again
    // (its radio link went through the app)
    const run = () => {
      const c = spawn(target, ['/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/UPDATE'], { detached: true, stdio: 'ignore' });
      c.on('error', (e) => log('update', `the installer did not start: ${e.message}`));
      c.unref();
    };
    // starting it can block for seconds (a virus scanner looks first). Never while the radio may transmit
    if (this.mayBeKeyed) run();
    else this.longStep(run);
    return target;
  }

  /** The image cannot replace itself: the host's updater (installed by install-station.sh) pulls this tag. */
  updateLinux(version: string): void {
    writeFileSync(join(this.home, 'desired-version'), `${version}\n`);
    this.updateState = { state: 'waiting', detail: `the host updater pulls version ${version}` };
  }
}

/** `rigctld -l`: every radio model this hamlib knows. */
export function listModels(exe: string): Promise<RigModel[]> {
  return new Promise((resolve, reject) => {
    const c = spawn(exe, ['-l'], { stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true });
    let out = '';
    c.stdout!.on('data', (d) => { out += d.toString(); });
    const t = setTimeout(() => c.kill(), 15_000);
    c.on('exit', () => { clearTimeout(t); resolve(parseModels(out)); });
    c.on('error', (e) => { clearTimeout(t); reject(e); });
  });
}

/** Run a step function forever: it returns the wait before its next run. A throw is logged and retried in 10 s. */
export function loop(name: string, step: () => Promise<number>, stop: { stopped: boolean }): void {
  void (async () => {
    while (!stop.stopped) {
      let wait = 10_000;
      try { wait = await step(); } catch (e) { log(name, `step failed: ${(e as Error).message}`); }
      if (wait > 0) await sleep(wait);
    }
  })();
}
