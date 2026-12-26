// The station app's jobs. Each is a step that returns how long until it runs again, so the tests can drive them one
// step at a time against a fake computer and a fake server. Behaviour kept from the scripts this replaces
// (station/windows/legacy/), each rule there learned on the air:
//   radio watch   radio connected (its serial port and sound card, two polls in a row): rigctld, WSJT-X, drive and
//                 noise start; radio gone: drive and noise stop first, then WSJT-X is closed (so it saves its settings,
//                 forced after 20 s), then rigctld. Nothing restarts while the radio is off.
//   rigctld       every 30 s: 'ok' clears the trouble, 'radio' (connected, the radio does not answer) waits and
//                 restarts nothing, 'dead' twice in a row restarts rigctld with a backoff of 30 s doubling to 10 min.
//                 When the radio answers again WSJT-X is restarted once (at most every 2 min) to clear its rig errors.
//   drive         the radio sound card's playback level as the server says (ALC); Hold Tx Freq, the Tx frequency
//                 box and Enable Tx pressed only when the server asks; Restart radio and Start WSJT-X from the site.
//                 WSJT-X that quits by itself is not started again (it may have been closed on purpose): the job
//                 says so within 30 s and the site offers Start WSJT-X.
//   noise         the receive audio, every block, to the Noise page. Receive only.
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
import { existsSync, mkdirSync, readFileSync, writeFileSync, copyFileSync, createWriteStream, unlinkSync } from 'node:fs';
import { hostname, networkInterfaces, tmpdir, arch } from 'node:os';
import { dirname, join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import type { Client } from './client.js';
import { editIni, wantedSettings } from './ini.js';
import { log, logChange } from './log.js';
import { parseModels, powerOn, rigHealth, rigQuery, syncRadioClock, type RigModel } from './rigctl.js';
import { iniValue } from './ini.js';
import type { Devices, Platform } from './platform/types.js';
import { RELEASE_PUBLIC_KEY, releaseSigned } from './release-key.js';
import { CivBus, CivRadio, serveRadio } from './civ.js';
import type { Server } from 'node:net';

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

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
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
  rigState: 'ok' | 'radio' | 'dead' | 'gone' | null = null;
  // drive
  private hold: boolean | null = null;
  private nextHold = 0;
  // noise
  private noiseStarted = false;
  private nextNoiseStart = 0;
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
  private updateTried = new Map<string, number>();
  private fullReportAt = 0;
  // link
  lastServerOk: number;
  private haltedForOutage = false;

  /** The key SHA256SUMS must be signed with (tests swap it). */
  releaseKey = RELEASE_PUBLIC_KEY;

  constructor(readonly p: Platform, readonly client: Client, readonly version: string, readonly home: string, private now = () => Date.now()) {
    this.lastServerOk = now();
  }

  private serverOk(): void {
    if (this.haltedForOutage) log('link', 'the server answers again (Enable Tx stays off until the operator turns it on)');
    this.lastServerOk = this.now(); this.haltedForOutage = false;
  }

  // ── what the app reports ────────────────────────────────────────────────────────────────────────────────────
  private manage = () => this.config.wsjtx?.manage !== false;
  private rigPort = () => this.config.radio?.rigctldPort ?? 4532;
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
      this.hello = a; this.config = a.config ?? {};
      this.serverOk();
      this.set('server', 'ok', `${this.client.server}, version ${a.server.version}`);
      // a WSJT-X path from the site is looked for now, not at the next full report 10 minutes on
      if (wsjtxMoved) await this.discover();
      if (radioChanged && this.rigWanted) { log('rigctld', 'the radio settings changed: starting rigctld again'); await this.haltBeforeRigStop(); await this.stopRigctld(); await this.startRigctld(); }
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
    if (!this.hello) return 5000; // nothing until the server has said what the radio is
    if (!this.manage()) {
      // WSJT-X and rigctld are run by hand: the helpers run whenever their sound device is there
      if (!this.stationOn) { this.stationOn = true; this.set('radio-watch', 'off', 'WSJT-X and rigctld are not started by the station app'); }
      return 5000;
    }
    const r = this.config.radio;
    if (!r?.port) { this.set('radio-watch', 'waiting', 'no radio chosen yet'); return 5000; }
    let now: boolean;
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
    await this.checkWsjtxRunning();
    return 5000;
  }

  /** Every 30 s while the station is on: WSJT-X started here and gone since (closed or quit) is reported, not hidden. */
  async checkWsjtxRunning(): Promise<void> {
    if (!this.stationOn || !this.wsjtxExe || this.jobs.wsjtx?.state !== 'ok' || this.now() < this.nextWsjtxCheck) return;
    this.nextWsjtxCheck = this.now() + 30_000;
    if ((await this.p.processes(this.p.wsjtxImage).catch(() => [{ pid: 0, cmd: '' }])).length) return;
    this.set('wsjtx', 'off', 'not running: it was closed or quit. Start WSJT-X on the site starts it again');
  }

  /** "Start WSJT-X" from the site: started if it is not running; one that runs but sends the server nothing is
   *  halted, closed, the radio unkeyed through rigctld, and started fresh. */
  async startWsjtxFromSite(): Promise<void> {
    if (!this.wsjtxExe || !this.manage()) return;
    this.lastWsjtxRestart = this.now();
    if ((await this.p.processes(this.p.wsjtxImage).catch(() => [])).length) {
      log('wsjtx', 'start asked from the site, but WSJT-X runs without sending: closing it first');
      await this.haltBeforeRigStop();
      log('wsjtx', `close: ${await this.p.closeWsjtx(20_000).catch((e: Error) => e.message)}`);
      await this.pttOffAfterClose();
      await sleep(2000);
    } else log('wsjtx', 'start asked from the site');
    await this.startWsjtx();
  }

  /** A WSJT-X killed while it keyed the radio over CAT leaves PTT on in rigctld: take it off. */
  private async pttOffAfterClose(): Promise<void> {
    try { log('rigctld', `PTT off: ${(await rigQuery(this.rigPort(), ['T 0'], (t) => /RPRT/.test(t), 5000)).trim()}`); } catch { log('rigctld', 'PTT off: no answer'); }
  }

  async startStation(): Promise<void> {
    if (!this.rigWanted) await this.startRigctld();
    await sleep(3000);
    if (this.wsjtxExe && !(await this.p.processes(this.p.wsjtxImage)).length) await this.startWsjtx();
    else if (this.wsjtxExe) this.set('wsjtx', 'ok', 'already running'); // so its quitting later is noticed too
    this.stationOn = true;
    this.nextRig = this.now() + 30_000;
  }

  async stopStation(): Promise<void> {
    // the helpers first: the drive job would otherwise start rigctld again
    this.stationOn = false;
    await this.p.noiseStop(); this.noiseStarted = false;
    if (this.wsjtxExe) log('wsjtx', `close: ${await this.p.closeWsjtx(20_000).catch((e: Error) => e.message)}`);
    await this.stopRigctld();
    this.rigState = null; this.radioDown = false; this.rigBad = 0; this.needWsjtx = false;
  }

  // ── rigctld ─────────────────────────────────────────────────────────────────────────────────────────────────
  rigArgs(): string[] {
    const r = this.config.radio!;
    const a = ['-m', String(r.model), '-r', r.port, '-s', String(r.baud ?? 19200)];
    if (r.civ) a.push('-c', r.civ.startsWith('0x') ? r.civ : `0x${r.civ}`);
    if (r.extra) a.push('-C', r.extra);
    // the server reaches it over the LAN; the computer's firewall decides from where (docs/station.md)
    a.push('-T', '0.0.0.0', '-t', String(this.rigPort()));
    return a;
  }

  async rigctldPids(): Promise<number[]> {
    const port = String(this.rigPort());
    const all = (await Promise.all(this.p.rigctldImages.map((i) => this.p.processes(i).catch(() => [])))).flat();
    return all.filter((x) => new RegExp(`(-t|--port)[ =]?${port}(\\s|$)`).test(x.cmd) || !/-t\s/.test(x.cmd)).map((x) => x.pid);
  }

  async startRigctld(): Promise<void> {
    this.rigWanted = true;
    if (!this.rigctldExe || !this.config.radio?.model) { this.set('rigctld', 'waiting', !this.rigctldExe ? 'rigctld not found' : 'no radio chosen'); return; }
    if ((await this.rigctldPids()).length) { this.set('rigctld', 'ok', 'already running'); this.unkeySoon(); return; }
    this.spawnRigctld();
  }

  private spawnRigctld(): void {
    const exe = this.rigctldExe!, args = this.rigArgs();
    const c = spawn(exe, args, { detached: true, stdio: 'ignore', windowsHide: true, cwd: dirname(exe) });
    this.rigChild = c;
    this.set('rigctld', 'ok', `started: ${args.join(' ')}`);
    this.unkeySoon(); // (also the start again after it exits)
    c.on('exit', (code) => {
      if (this.rigChild !== c) return;
      this.rigChild = null;
      log('rigctld', `exited with code ${code}`);
      // like the old .cmd loop: started again after 2 s while it is wanted
      if (this.rigWanted) setTimeout(() => { if (this.rigWanted && !this.rigChild) void this.rigctldPids().then((p) => { if (!p.length && this.rigWanted) this.spawnRigctld(); }); }, 2000);
    });
    c.on('error', (e) => { log('rigctld', `could not start ${exe}: ${e.message}`); if (this.rigChild === c) this.rigChild = null; });
  }

  /** Before rigctld is stopped under a running WSJT-X: Halt Tx, and a moment for WSJT-X to unkey through rigctld,
   *  so the radio is never left keyed with nothing left to unkey it. */
  async haltBeforeRigStop(): Promise<void> {
    if (!this.wsjtxExe || !(await this.wsjtxMayRun())) return;
    log('rigctld', `Halt Tx first: ${await this.p.pressHaltTx().catch((e: Error) => e.message)}`);
    await sleep(1500);
  }

  async stopRigctld(): Promise<void> {
    await this.unkeyStep(); // the last chance through this rigctld
    this.rigWanted = false;
    const c = this.rigChild; this.rigChild = null;
    c?.kill();
    for (const pid of await this.rigctldPids()) this.p.kill(pid);
    this.set('rigctld', 'off');
  }

  async restartWsjtx(why: string, force = false): Promise<void> {
    if (!this.wsjtxExe || !this.manage()) return;
    if (!force && this.now() - this.lastWsjtxRestart < 120_000) return;
    this.lastWsjtxRestart = this.now();
    log('wsjtx', `restarting WSJT-X: ${why}`);
    await this.p.closeWsjtx(20_000).catch(() => '');
    await this.pttOffAfterClose();
    await sleep(2000);
    await this.startWsjtx();
  }

  async rigStep(): Promise<number> {
    if (!this.stationOn || !this.manage() || !this.rigWanted) return 5000;
    if (this.now() < this.nextRig) return Math.min(5000, this.nextRig - this.now());
    this.nextRig = this.now() + 30_000;
    const running = (await this.rigctldPids()).length > 0;
    const state = running ? await rigHealth(this.rigPort()) : 'gone';
    this.rigState = state;
    if (state === 'ok') {
      this.rigBad = 0; this.rigBackoff = 30_000;
      if (this.radioDown) { log('rigctld', 'radio answering again'); await this.unkeyStep(); }
      if (this.radioDown || this.needWsjtx) await this.restartWsjtx('rig back');
      if (this.on('clock') && (this.radioDown || this.now() >= this.nextClock)) {
        this.nextClock = this.now() + 3600_000;
        const m = await syncRadioClock(this.rigPort()).catch(() => null);
        if (m) log('rigctld', m);
      }
      this.radioDown = false; this.needWsjtx = false;
      this.set('rigctld', 'ok', 'radio answering');
    } else if (state === 'radio') {
      this.rigBad = 0;
      if (!this.radioDown) log('rigctld', 'radio not answering (off or unplugged?): waiting, nothing restarted');
      this.radioDown = true;
      this.set('rigctld', 'waiting', 'the radio does not answer');
    } else {
      this.rigBad++;
      if (this.rigBad >= 2) {
        log('rigctld', `rigctld ${state}: restarting it`);
        await this.haltBeforeRigStop(); await this.stopRigctld(); await this.startRigctld();
        // a rigctld that keeps failing waits longer each time instead of a restart storm
        this.rigBad = 0; this.needWsjtx = true; this.nextRig = this.now() + this.rigBackoff; this.rigBackoff = Math.min(this.rigBackoff * 2, 600_000);
      }
    }
    return 5000;
  }

  /** "Restart radio" from the site: rigctld fresh, a CAT power-on, WSJT-X fresh, past the watchdog's limits. */
  async restartRadioLink(): Promise<void> {
    log('rigctld', 'restart asked from the site: rigctld, power on, WSJT-X');
    await this.haltBeforeRigStop(); await this.stopRigctld(); await this.startRigctld();
    await sleep(5000);
    try { log('rigctld', `power on: ${(await powerOn(this.rigPort())).trim()}`); } catch { log('rigctld', 'power on: no answer'); }
    await sleep(3000);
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
    if (!this.wsjtxExe) return;
    await this.applyWsjtxSettings().catch((e: Error) => log('wsjtx', `settings not written: ${e.message}`));
    this.p.startWsjtx(this.wsjtxExe);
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
      const r = await this.client.call<{ volume?: number | null; pollMs?: number; tickHold?: boolean; txDf?: number; enableTx?: boolean; restartRig?: boolean; restartWsjtx?: boolean; startWsjtx?: boolean }>(
        '/api/wsjtx/audio', { volume: Math.round(vol * 1000) / 1000, hold: this.hold }, 5000);
      if (r.volume !== null && r.volume !== undefined) await this.p.volumeSet(device, r.volume);
      if (r.tickHold) this.hold = await this.p.hold(true).catch(() => null);
      if (r.txDf) logChange('drive.txdf', `Tx frequency ${r.txDf} Hz: ${await this.p.setTxDf(r.txDf).catch((e: Error) => e.message)}`);
      if (r.enableTx) log('drive', `Enable Tx asked by the server: ${await this.p.pressEnableTx().catch((e: Error) => e.message)}`);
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
    if (!this.stationOn || !(this.on('noise') || this.sstvListen) || !device) { if (this.noiseStarted) { await this.p.noiseStop(); this.noiseStarted = false; } this.set('noise', 'off'); return 5000; }
    let d = await this.p.noiseDrain().catch(() => null);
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

  // ── SSTV ─────────────────────────────────────────────────────────────────────────────────────────────────────
  /** WSJT-X's own transmit level (its Pwr slider, [Common] OutAttenuation in tenths of a dB), so a picture drives the
   * radio as FT8 does at the same Windows playback level. 1 when it cannot be read. */
  wsjtxGain(): number {
    try {
      const v = Number(iniValue(readFileSync(this.p.wsjtxIni(), 'utf8'), 'Common', 'OutAttenuation'));
      return Number.isFinite(v) && v >= 0 && v <= 999 ? Math.pow(10, -v / 200) : 1;
    } catch { return 1; }
  }

  /** From before a 'T 1' until 't' reads receive after a 'T 0': unkeyStep repeats the 'T 0' until then. */
  mayBeKeyed = false;

  /** PTT over the station's rigctld: 'T 1' or 'T 0', then read back. True when the radio says it took it. */
  async ptt(on: boolean): Promise<boolean> {
    if (on) this.mayBeKeyed = true;
    for (let i = 0; i < 3; i++) {
      // a stop that came in meanwhile wins: no new try at keying may go out after its unkey
      if (on && this.sstvStopping) return false;
      try {
        try { await rigQuery(this.rigPort(), [`T ${on ? 1 : 0}`], (t) => /RPRT -?\d+/.test(t), 3000); }
        // again: an unkey that ran while this 'T 1' was on its way saw receive
        finally { if (on) this.mayBeKeyed = true; }
        // rigctld answers from its memory of our own command for half a second: only after that is it the radio's word
        if (!on) await new Promise((r) => setTimeout(r, 600));
        const t = await rigQuery(this.rigPort(), ['t'], (x) => x.includes('\n'), 3000);
        if (t.trim().split('\n')[0]!.trim() === (on ? '1' : '0')) { if (!on) this.mayBeKeyed = false; return true; }
      } catch { /* tried again */ }
    }
    return false;
  }

  /** While the radio may still be keyed and no picture is going out: 'T 0' (never anything else that writes), read
   *  back. Runs every few seconds, and at once when rigctld starts or the radio answers again. */
  async unkeyStep(): Promise<number> {
    const wanted = () => this.mayBeKeyed && !this.sstvStarting && this.sstv?.state !== 'playing';
    if (!wanted()) return 3000;
    try {
      await rigQuery(this.rigPort(), ['T 0'], (t) => /RPRT/.test(t), 3000);
      // past rigctld's memory of the command (see ptt)
      await new Promise((r) => setTimeout(r, 600));
      const t = await rigQuery(this.rigPort(), ['t'], (x) => x.includes('\n'), 3000);
      if (t.trim().split('\n')[0]!.trim() === '0' && wanted()) { this.mayBeKeyed = false; log('rigctld', 'the radio is back on receive'); }
    } catch { /* again in a few seconds */ }
    return 3000;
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
    const e = await this.p.playStart(device, path).catch((x: Error) => x.message);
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

  async sstvStep(): Promise<number> {
    const s = this.sstv;
    if (s?.state === 'playing') {
      const st = await this.p.playState().catch(() => ({ playing: false, error: 'the player did not answer' }));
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
      const pcm = await this.p.pcmDrain().catch(() => Buffer.alloc(0));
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
      log('link', `no answer from the server for ${secs} s: Halt Tx in WSJT-X (${r})`);
    } catch (e) {
      log('link', `no answer from the server for ${secs} s: Halt Tx did not work (${(e as Error).message}), trying again`);
    }
    return 5000;
  }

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
    if (!want || !RELEASE.test(want) || want === this.version) { this.updateState = { state: 'current' }; return; }
    if (!a.idle.idle) { this.updateState = { state: 'waiting', detail: `version ${want} waits until the station is idle (${a.idle.reason})` }; return; }
    const last = this.updateTried.get(want);
    if (last !== undefined && this.now() - last < 3600_000) return; // one try an hour per version
    this.updateTried.set(want, this.now());
    try {
      this.updateState = { state: 'installing', detail: `version ${want}` };
      log('update', `updating ${this.version} -> ${want} (the station is idle: ${a.idle.reason})`);
      if (this.p.name === 'win32') await this.updateWindows(want);
      else this.updateLinux(want);
    } catch (e) {
      this.updateState = { state: 'failed', detail: (e as Error).message };
      log('update', `failed: ${(e as Error).message}`);
    }
  }

  /** Download the release's installer and its checksums from GitHub (never from the server), check, run it silently. */
  async updateWindows(version: string, fetchImpl: typeof fetch = fetch): Promise<string> {
    const base = `https://github.com/${REPO}/releases/download/v${version}`;
    const file = `W1GIV-Station-Setup-${version}.exe`;
    const sums = await (await fetchImpl(`${base}/SHA256SUMS`, { signal: AbortSignal.timeout(60_000) })).text();
    const sig = await (await fetchImpl(`${base}/SHA256SUMS.sig`, { signal: AbortSignal.timeout(60_000) })).text();
    if (!releaseSigned(sums, sig, this.releaseKey)) throw new Error(`SHA256SUMS of ${version} is not signed by the W1GIV release key: not installed`);
    const line = sums.split(/\r?\n/).find((l) => l.trim().endsWith(` ${file}`) || l.trim().endsWith(`*${file}`));
    const want = line?.trim().split(/\s+/)[0]?.toLowerCase();
    if (!want || !/^[0-9a-f]{64}$/.test(want)) throw new Error(`SHA256SUMS of ${version} does not list ${file}`);
    const target = join(tmpdir(), file);
    const res = await fetchImpl(`${base}/${file}`, { signal: AbortSignal.timeout(10 * 60_000) });
    if (!res.ok || !res.body) throw new Error(`download of ${file}: HTTP ${res.status}`);
    await pipeline(Readable.fromWeb(res.body as never), createWriteStream(target));
    const got = createHash('sha256').update(readFileSync(target)).digest('hex');
    if (got !== want) throw new Error(`${file} does not match its checksum: not installed`);
    // the installer stops this app, replaces it and starts it again; WSJT-X and rigctld keep running
    spawn(target, ['/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/UPDATE'], { detached: true, stdio: 'ignore' }).unref();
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
