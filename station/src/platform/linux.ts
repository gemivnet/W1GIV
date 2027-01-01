// Linux (the headless station image, or any Linux desktop): PulseAudio for the radio's sound card, the AT-SPI helper
// (station/linux/atspi.py) for the presses WSJT-X's UDP link cannot make, /dev/serial/by-id and sysfs for ports.
import { execFile, spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync, existsSync, openSync, closeSync, readFileSync, readdirSync, readlinkSync, realpathSync, writeSync, readSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { promisify } from 'node:util';
import { LineHost } from './host.js';
import { NoiseMeter, RATE } from '../noise.js';
import { civReplyIn } from '../civ.js';
import { silentWav, wavData } from './wav.js';
import type { Devices, NoiseDrain, Platform, Proc, SerialDevice } from './types.js';

const run = promisify(execFile);

/** USB ids of a tty, found by walking up its sysfs device path to the USB device. */
function usbIds(tty: string): { vid?: string; pid?: string; name?: string } {
  try {
    let d = realpathSync(`/sys/class/tty/${tty}/device`);
    for (let i = 0; i < 6 && d !== '/'; i++, d = dirname(d)) {
      if (existsSync(join(d, 'idVendor'))) {
        const r = (f: string) => { try { return readFileSync(join(d, f), 'utf8').trim(); } catch { return undefined; } };
        return { vid: r('idVendor')?.toUpperCase(), pid: r('idProduct')?.toUpperCase(), name: [r('manufacturer'), r('product')].filter(Boolean).join(' ') || undefined };
      }
    }
  } catch { /* not a USB tty */ }
  return {};
}

export function serialDevices(byId = '/dev/serial/by-id'): SerialDevice[] {
  if (!existsSync(byId)) return [];
  return readdirSync(byId).map((n) => {
    const path = join(byId, n);
    let tty = '';
    try { tty = basename(join(byId, readlinkSync(path))); } catch { /* broken link */ }
    return { path, ...usbIds(tty), name: n };
  });
}

/** atspi.py ships beside the bundle (station/dist, /app in the image); from the source tree it is station/linux. */
function atspiBeside(): string {
  const beside = process.argv[1] ? join(dirname(process.argv[1]), 'atspi.py') : '';
  return beside && existsSync(beside) ? beside : join(process.cwd(), 'station', 'linux', 'atspi.py');
}

interface PaNode { name: string; description: string; volume?: Record<string, { value_percent?: string }>; monitor_source?: string }

export class LinuxPlatform implements Platform {
  readonly name = 'linux' as const;
  readonly wsjtxImage = 'wsjtx';
  readonly rigctldImages = ['rigctld', 'rigctld-wsjtx'];
  private atspi: LineHost | null = null;
  private atspiHalt: LineHost | null = null;
  private parec: ChildProcess | null = null;
  private meter = new NoiseMeter();
  private noiseDevice = '';
  private noiseError = '';
  private vnaFd: number | null = null;

  constructor(private atspiScript = process.env.W1GIV_STATION_ATSPI ?? atspiBeside()) {}

  private async pa(kind: 'sinks' | 'sources'): Promise<PaNode[]> {
    try { return JSON.parse((await run('pactl', ['-f', 'json', 'list', kind], { timeout: 10_000 })).stdout) as PaNode[]; } catch { return []; }
  }
  private async sink(device: string) { const l = await this.pa('sinks'); return l.find((s) => s.name === device) ?? l.find((s) => s.description.toLowerCase().includes(device.toLowerCase())); }
  private async source(device: string) { const l = await this.pa('sources'); return l.find((s) => s.name === device) ?? l.find((s) => !s.name.endsWith('.monitor') && s.description.toLowerCase().includes(device.toLowerCase())); }

  async devices(): Promise<Devices> {
    const sinks = await this.pa('sinks'), sources = await this.pa('sources');
    // PulseAudio names, not descriptions: WSJT-X (Qt on PulseAudio) stores and matches the name
    return { serial: serialDevices(), playback: sinks.map((s) => s.name), capture: sources.filter((s) => !s.name.endsWith('.monitor')).map((s) => s.name) };
  }
  async radioPresent(port: string, capture?: string) {
    if (!port || !existsSync(port)) return false;
    return capture ? !!(await this.source(capture)) : true;
  }
  async processes(image: string): Promise<Proc[]> {
    const out: Proc[] = [];
    for (const d of readdirSync('/proc')) {
      if (!/^\d+$/.test(d)) continue;
      try {
        const argv = readFileSync(`/proc/${d}/cmdline`, 'utf8').split('\0').filter(Boolean);
        if (argv[0] && basename(argv[0]) === image) out.push({ pid: Number(d), cmd: argv.join(' ') });
      } catch { /* gone */ }
    }
    return out;
  }
  kill(pid: number): void { try { process.kill(pid, 'SIGTERM'); } catch { /* gone */ } }

  async findWsjtx(hint?: string) {
    const exe = [hint, '/usr/bin/wsjtx', '/usr/local/bin/wsjtx'].find((p): p is string => !!p && existsSync(p));
    if (!exe) return null;
    let version: string | undefined;
    try { version = (await run('dpkg-query', ['-W', '-f=${Version}', 'wsjtx'], { timeout: 5000 })).stdout.trim() || undefined; } catch { /* not a Debian package */ }
    return { exe, version };
  }
  async findRigctld() { return ['/usr/bin/rigctld', '/usr/local/bin/rigctld', '/usr/bin/rigctld-wsjtx'].find((p) => existsSync(p)) ?? null; }
  startWsjtx(exe: string): void {
    spawn(exe, [], { detached: true, stdio: 'ignore', env: { ...process.env, QT_LINUX_ACCESSIBILITY_ALWAYS_ON: '1' } }).unref();
  }
  async closeWsjtx(waitMs: number) {
    const ps = await this.processes('wsjtx');
    if (!ps.length) return 'not running';
    for (const p of ps) this.kill(p.pid);
    const until = Date.now() + waitMs;
    while (Date.now() < until && (await this.processes('wsjtx')).length) await new Promise((r) => setTimeout(r, 250));
    const left = await this.processes('wsjtx');
    for (const p of left) { try { process.kill(p.pid, 'SIGKILL'); } catch { /* gone */ } }
    return left.length ? 'killed after waiting' : 'closed';
  }
  wsjtxIni(): string { return join(process.env.HOME ?? homedir(), '.config', 'WSJT-X.ini'); }

  async volumeGet(device: string) {
    const s = await this.sink(device);
    if (!s) return -1;
    const pcts = Object.values(s.volume ?? {}).map((c) => Number.parseFloat(c.value_percent ?? '')).filter((x) => Number.isFinite(x));
    return pcts.length ? Math.round((pcts.reduce((a, b) => a + b, 0) / pcts.length / 100) * 1000) / 1000 : -1;
  }
  async volumeSet(device: string, v: number) {
    const s = await this.sink(device);
    if (!s) return false;
    await run('pactl', ['set-sink-volume', s.name, `${Math.round(Math.max(0, Math.min(1, v)) * 100)}%`], { timeout: 10_000 });
    return true;
  }

  private ui(): LineHost { return (this.atspi ??= new LineHost('atspi', 'python3', ['-I', this.atspiScript])); }
  pressEnableTx() { return this.ui().call<string>('uia.enableTx'); }
  setTxFirst(on: boolean) { return this.ui().call<string>('uia.txFirst', { on }, 2000); }
  // Halt has a helper of its own: it never waits behind another press
  pressHaltTx() { return (this.atspiHalt ??= new LineHost('atspi-halt', 'python3', ['-I', this.atspiScript])).call<string>('uia.haltTx', {}, 10_000); }
  hold(tick: boolean) { return this.ui().call<boolean | null>('uia.hold', { tick }).catch(() => null); }
  setTxDf(hz: number) { return this.ui().call<string>('uia.txdf', { hz }); }

  async noiseStart(device: string) {
    await this.noiseStop();
    const src = await this.source(device);
    if (!src) { this.noiseError = `no recording device named like '${device}'`; return this.noiseError; }
    this.noiseDevice = src.description; this.noiseError = ''; this.meter = new NoiseMeter(); this.meter.lastBlock = Date.now();
    const p = spawn('parec', [`--device=${src.name}`, '--format=s16le', `--rate=${RATE}`, '--channels=1', '--raw', '--latency-msec=50'], { stdio: ['ignore', 'pipe', 'pipe'] });
    p.stdout!.on('data', (d: Buffer) => this.meter.push(d));
    p.on('exit', (code) => { if (this.parec === p) { this.parec = null; this.noiseError = `parec stopped (${code})`; } });
    this.parec = p;
    return '';
  }
  async noiseDrain(): Promise<NoiseDrain> {
    return { blocks: this.meter.drain(), device: this.noiseDevice, error: this.noiseError, idleMs: Date.now() - this.meter.lastBlock };
  }
  async noiseStop() { const p = this.parec; this.parec = null; p?.kill(); }
  async pcmDrain() { return this.meter.drainPcm(); }

  private player: ChildProcess | null = null;
  private playError = '';
  async playCheck(device: string, path: string) {
    if (!(await this.sink(device))) return `no playback device named like '${device}'`;
    try { wavData(readFileSync(path)); } catch (e) { return (e as Error).message; }
    // the device is opened as for a picture, with a hundredth of a second of silence
    const dir = mkdtempSync(join(tmpdir(), 'w1giv-check-'));
    try {
      writeFileSync(join(dir, 'silence.wav'), silentWav());
      await run('paplay', [`--device=${(await this.sink(device))!.name}`, join(dir, 'silence.wav')], { timeout: 10_000 });
      return '';
    } catch (e) {
      return `the playback device did not open: ${((e as { stderr?: string }).stderr || (e as Error).message).trim().slice(-300)}`;
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
  async playStart(device: string, path: string) {
    await this.playStop();
    const s = await this.sink(device);
    if (!s) return (this.playError = `no playback device named like '${device}'`);
    const p = spawn('paplay', [`--device=${s.name}`, path], { stdio: ['ignore', 'ignore', 'pipe'] });
    let err = '';
    p.stderr!.on('data', (d: Buffer) => { err = (err + d.toString()).slice(-300); });
    p.on('exit', (code) => { if (this.player === p) { this.player = null; if (code) this.playError = `paplay stopped (${code}): ${err.trim()}`; } });
    this.player = p; this.playError = '';
    return '';
  }
  async playState() { return { playing: !!this.player && this.player.exitCode === null, error: this.playError }; }
  async playStop() { const p = this.player; this.player = null; p?.kill(); }

  async vnaFind() { return serialDevices().find((d) => d.vid === '0483' && d.pid === '5740')?.path ?? null; }
  async vnaRun(commands: { cmd: string; timeoutMs: number }[]): Promise<string[]> {
    let fresh = false;
    if (this.vnaFd === null) {
      const port = await this.vnaFind();
      if (!port) throw new Error('the NanoVNA was unplugged');
      await run('stty', ['-F', port, '115200', 'raw', '-echo', 'min', '0', 'time', '1'], { timeout: 5000 });
      this.vnaFd = openSync(port, 'r+');
      fresh = true;
    }
    const fd = this.vnaFd, buf = Buffer.alloc(65536), out: string[] = [];
    const until = async (term: string, ms: number) => {
      let text = '';
      const end = Date.now() + ms;
      while (!text.includes(term)) {
        if (Date.now() > end) throw new Error(`no answer within ${Math.round(ms / 1000)} s`);
        const n = readSync(fd, buf, 0, buf.length, null);
        if (n > 0) text += buf.toString('latin1', 0, n); else await new Promise((r) => setTimeout(r, 5));
      }
      return text.slice(0, text.indexOf(term));
    };
    try {
      // a port just opened: get to a clean prompt first, whatever state the shell was left in
      if (fresh) { let ok = false; for (let k = 0; k < 3 && !ok; k++) { writeSync(fd, '\r'); try { await until('ch>', 1500); ok = true; } catch { /* again */ } } if (!ok) throw new Error('the NanoVNA shell did not answer'); }
      for (const c of commands) { writeSync(fd, `${c.cmd}\r`); out.push(await until('ch>', c.timeoutMs)); }
    } catch (e) { await this.vnaClose(); throw e; }
    return out;
  }
  async vnaClose() { if (this.vnaFd !== null) { try { closeSync(this.vnaFd); } catch { /* gone */ } this.vnaFd = null; } }

  // the CI-V bus: `min 0 time 0` makes every read return at once (0 bytes when nothing is in), so waiting for a radio
  // never blocks the app's other jobs
  private serial = new Map<string, { fd: number; baud: number }>();
  async serialXfer(port: string, baud: number, data: Buffer, waitMs: number, until: Buffer): Promise<Buffer> {
    let s = this.serial.get(port);
    if (s && s.baud !== baud) { await this.serialClose(port); s = undefined; }
    if (!s) {
      await run('stty', ['-F', port, String(baud), 'raw', '-echo', 'cs8', '-cstopb', '-parenb', 'clocal', '-crtscts', 'min', '0', 'time', '0'], { timeout: 5000 });
      s = { fd: openSync(port, 'r+'), baud };
      this.serial.set(port, s);
    }
    const fd = s.fd, buf = Buffer.alloc(256), got: Buffer[] = [];
    try {
      while (readSync(fd, buf, 0, buf.length, null) > 0) { /* drop what came in before */ }
      writeSync(fd, data);
      const end = Date.now() + waitMs;
      while (Date.now() < end) {
        const n = readSync(fd, buf, 0, buf.length, null);
        if (n > 0) { got.push(Buffer.from(buf.subarray(0, n))); if (civReplyIn(Buffer.concat(got), until)) break; } else await new Promise((r) => setTimeout(r, 5));
      }
    } catch (e) { await this.serialClose(port); throw e; }
    return Buffer.concat(got);
  }
  async serialClose(port: string) {
    const s = this.serial.get(port);
    this.serial.delete(port);
    if (s) { try { closeSync(s.fd); } catch { /* gone */ } }
  }

  close(): void { this.atspi?.close(); this.atspiHalt?.close(); void this.noiseStop(); void this.playStop(); void this.vnaClose(); for (const p of [...this.serial.keys()]) void this.serialClose(p); }
}
