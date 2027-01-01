// Windows: the PowerShell host (station/windows/host.ps1) does the Windows-only work, one host per lane so a slow
// device query never holds up an Enable Tx press: ui (volume, presses), watch (devices, processes, closing WSJT-X),
// procs (the process list: a hung device query never hides WSJT-X), noise (receive audio), play (an SSTV picture out), vna (the NanoVNA's serial port), civ (the CI-V bus's serial port).
import { execFile, spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { asList, LineHost } from './host.js';
import { CARD_SCRIPT, cardResult } from './soundcard.js';
import type { Devices, NoiseDrain, Platform, Proc } from './types.js';

export function hostScript(): string {
  const beside = join(dirname(process.execPath), 'host.ps1');
  if (process.env.W1GIV_STATION_HOST_PS1) return process.env.W1GIV_STATION_HOST_PS1;
  if (existsSync(beside)) return beside;
  return join(process.cwd(), 'station', 'windows', 'host.ps1');
}

export class WindowsPlatform implements Platform {
  readonly name = 'win32' as const;
  readonly wsjtxImage = 'wsjtx.exe';
  readonly rigctldImages = ['rigctld-wsjtx.exe', 'rigctld.exe'];
  private lanes = new Map<string, LineHost>();

  private lane(name: string): LineHost {
    let h = this.lanes.get(name);
    if (!h) {
      h = new LineHost(`host:${name}`, 'powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', hostScript()]);
      this.lanes.set(name, h);
    }
    return h;
  }

  async devices(): Promise<Devices> {
    const d = await this.lane('watch').call<{ serial: unknown; playback: unknown; capture: unknown }>('devices', {}, 30_000);
    return { serial: asList(d.serial), playback: asList<string>(d.playback), capture: asList<string>(d.capture) };
  }
  radioPresent(port: string, capture?: string) { return this.lane('watch').call<boolean>('radio.present', { port, capture: capture ?? '' }, 30_000); }
  async processes(image: string): Promise<Proc[]> {
    // (a command line Windows does not let this user read comes as null: '' is "cannot be read")
    return asList<Proc>(await this.lane('procs').call('processes', { name: image }, 30_000)).map((p) => ({ pid: p.pid, cmd: typeof p.cmd === 'string' ? p.cmd : '' }));
  }
  kill(pid: number): void { try { process.kill(pid); } catch { /* already gone */ } }

  async findWsjtx(hint?: string) {
    const env = process.env;
    const tries = [hint, 'C:\\WSJT\\wsjtx\\bin\\wsjtx.exe', env.ProgramFiles && join(env.ProgramFiles, 'wsjtx', 'bin', 'wsjtx.exe'),
      env['ProgramFiles(x86)'] && join(env['ProgramFiles(x86)']!, 'wsjtx', 'bin', 'wsjtx.exe')].filter((x): x is string => !!x);
    const exe = tries.find((p) => existsSync(p));
    return exe ? { exe } : null;
  }
  async findRigctld(wsjtxExe?: string) {
    const tries = [wsjtxExe && join(dirname(wsjtxExe), 'rigctld-wsjtx.exe'), process.env.ProgramFiles && join(process.env.ProgramFiles, 'hamlib-w64', 'bin', 'rigctld.exe')].filter((x): x is string => !!x);
    return tries.find((p) => existsSync(p)) ?? null;
  }
  startWsjtx(exe: string): void {
    spawn(exe, [], { cwd: dirname(exe), detached: true, stdio: 'ignore', windowsHide: false }).unref();
  }
  closeWsjtx(waitMs: number) { return this.lane('watch').call<string>('wsjtx.close', { waitMs }, waitMs + 15_000); }
  wsjtxIni(): string { return join(process.env.LOCALAPPDATA ?? join(process.env.USERPROFILE ?? 'C:\\', 'AppData', 'Local'), 'WSJT-X', 'WSJT-X.ini'); }

  volumeGet(device: string) { return this.lane('ui').call<number>('volume.get', { device }); }
  volumeSet(device: string, value: number) { return this.lane('ui').call<boolean>('volume.set', { device, value }); }
  pressEnableTx() { return this.lane('ui').call<string>('uia.enableTx', {}); }
  setTxFirst(on: boolean) { return this.lane('ui').call<string>('uia.txFirst', { on }, 2000); }
  // Halt has a lane of its own: it never waits behind a slow volume read or another press
  pressHaltTx() { return this.lane('halt').call<string>('uia.haltTx', {}, 10_000); }
  hold(tick: boolean) { return this.lane('ui').call<boolean | null>('uia.hold', { tick }); }
  setTxDf(hz: number) { return this.lane('ui').call<string>('uia.txdf', { hz }); }

  noiseStart(device: string) { return this.lane('noise').call<string>('noise.start', { device }); }
  async noiseDrain(): Promise<NoiseDrain> {
    const r = await this.lane('noise').call<{ blocks: string; device: string; error: string; idle: number }>('noise.drain');
    const blocks = r.blocks ? JSON.parse(`[${r.blocks}]`) as [number, number, number, number][] : [];
    return { blocks, device: r.device ?? '', error: r.error ?? '', idleMs: Number(r.idle) };
  }
  async noiseStop() { await this.lane('noise').call('noise.stop').catch(() => {}); }
  /** The task allow-sound-card-restart.ps1 registers runs as administrator; this app may only start it (soundcard.ts). */
  async restartSoundCard(): Promise<string> {
    const enc = Buffer.from(CARD_SCRIPT, 'utf16le').toString('base64');
    const ps = `${process.env.SystemRoot ?? 'C:\\Windows'}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe`;
    const out = await new Promise<string>((res) => execFile(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', enc],
      { windowsHide: true, timeout: 120_000 }, (e, o, err) => res(e && !`${o}`.trim() ? `${err || e.message}` : `${o}`)));
    return cardResult(out);
  }
  async pcmDrain() { const r = await this.lane('noise').call<{ pcm: string }>('noise.pcm'); return Buffer.from(r.pcm ?? '', 'base64'); }
  // playback has a lane of its own: a long noise read never delays a stop
  playCheck(device: string, path: string) { return this.lane('play').call<string>('play.check', { device, path }, 30_000); }
  playStart(device: string, path: string) { return this.lane('play').call<string>('play.start', { device, path }, 30_000); }
  async playState() { const r = await this.lane('play').call<{ playing: boolean; error: string }>('play.state'); return { playing: !!r.playing, error: r.error ?? '' }; }
  async playStop() { await this.lane('play').call('play.stop', {}, 10_000).catch(() => {}); }

  vnaFind() { return this.lane('vna').call<string | null>('vna.find', {}, 30_000); }
  async vnaRun(commands: { cmd: string; timeoutMs: number }[]) {
    const total = commands.reduce((a, c) => a + c.timeoutMs, 0) + 20_000;
    return asList<string>(await this.lane('vna').call('vna.run', { commands }, total));
  }
  async vnaClose() { await this.lane('vna').call('vna.close', {}, 30_000).catch(() => {}); }

  // the CI-V bus has a lane of its own: a slow radio never holds up a press or the NanoVNA
  async serialXfer(port: string, baud: number, data: Buffer, waitMs: number, until: Buffer) {
    const r = await this.lane('civ').call<string>('serial.xfer', { port, baud, data: data.toString('hex'), waitMs, until: until.toString('hex') }, waitMs + 10_000);
    return Buffer.from(String(r ?? ''), 'hex');
  }
  async serialClose(port: string) { await this.lane('civ').call('serial.close', { port }, 10_000).catch(() => {}); }

  async power(on: boolean, rigPort: number, rigHost: string) { await this.lane('power').call('power', { on, port: rigPort, host: rigHost }, 10_000).catch(() => {}); }

  close(): void { for (const h of this.lanes.values()) h.close(); this.lanes.clear(); }
}
