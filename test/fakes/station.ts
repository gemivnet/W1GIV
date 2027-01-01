// The fake computer and server the station app's tests run against. Invented data only.
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after } from 'node:test';
import { Agent, type HelloAnswer } from '../../station/src/agent.js';
import { Client } from '../../station/src/client.js';
import type { Devices, Platform, Proc } from '../../station/src/platform/types.js';
import { wavData } from '../../station/src/platform/wav.js';

// Every home folder made here is removed when the test file's tests end (or by the test, sooner).
const homes: string[] = [];
after(() => {
  for (const d of homes) rmSync(d, { recursive: true, force: true });
});

export class FakePlatform implements Platform {
  readonly name = 'linux' as const;
  readonly wsjtxImage = 'wsjtx';
  readonly rigctldImages = ['rigctld'];
  calls: string[] = [];
  /** Every change of what was asked about sleep. */
  powers: [boolean, number][] = [];
  async power(on: boolean, rigPort: number) { const l = this.powers.at(-1); if (l?.[0] !== on || l[1] !== rigPort) this.powers.push([on, rigPort]); }
  present = false;
  wsjtxRunning = false;
  volume = 0.4;
  devs: Devices = { serial: [{ path: '/dev/ttyUSB0', vid: '10C4', pid: 'EA60' }], playback: ['radio-out'], capture: ['radio-in'] };
  async devices(): Promise<Devices> { return this.devs; }
  async radioPresent() { return this.present; }
  async processes(image: string): Promise<Proc[]> { return image === 'wsjtx' && this.wsjtxRunning ? [{ pid: 4242, cmd: 'wsjtx' }] : []; }
  kill(pid: number) { this.calls.push(`kill ${pid}`); }
  async findWsjtx() { return null; }
  async findRigctld() { return null; }
  startWsjtx() { this.calls.push('startWsjtx'); }
  async closeWsjtx() { this.calls.push('closeWsjtx'); return 'closed'; }
  wsjtxIni() { return '/nonexistent/WSJT-X.ini'; }
  async volumeGet() { return this.volume; }
  async volumeSet(_d: string, v: number) { this.calls.push(`volume ${v}`); this.volume = v; return true; }
  async pressEnableTx() { this.calls.push('enableTx'); return 'pressed'; }
  async setTxFirst(on: boolean) { this.calls.push(`txFirst ${on}`); return 'set'; }
  async pressHaltTx() { this.calls.push('haltTx'); return 'pressed'; }
  async hold(tick: boolean) { if (tick) this.calls.push('tickHold'); return true; }
  async setTxDf(hz: number) { this.calls.push(`txdf ${hz}`); return 'set'; }
  async noiseStart() { this.calls.push('noiseStart'); return ''; }
  async noiseDrain() { return { blocks: [], device: 'radio-in', error: '', idleMs: 0 }; }
  async noiseStop() { this.calls.push('noiseStop'); }
  pcm = Buffer.alloc(0);
  async pcmDrain() { const b = this.pcm; this.pcm = Buffer.alloc(0); return b; }
  playing = false;
  played: Buffer | null = null;
  async playStart(device: string, path: string) { this.calls.push(`play ${device}`); this.played = readFileSync(path); this.playing = true; return ''; }
  noSpeaker = false;
  async playCheck(_device: string, path: string) {
    if (this.noSpeaker) return 'no playback device named like that';
    try { wavData(readFileSync(path)); return ''; } catch (e) { return (e as Error).message; }
  }
  async playState() { return { playing: this.playing, error: '' }; }
  async playStop() { this.calls.push('playStop'); this.playing = false; }
  async vnaFind() { return null; }
  async vnaRun() { return []; }
  async vnaClose() {}
  /** A one-wire CI-V bus with one IC-R7100 (34h) on 162.55 MHz: the echo, then its answer to a frequency read. */
  civUp = true;
  async serialXfer(port: string, _baud: number, data: Buffer) {
    this.calls.push(`serial ${port} ${data.toString('hex')}`);
    if (!this.civUp) throw new Error(`could not open ${port}`);
    if (data[2] === 0x34 && data[4] === 0x03) return Buffer.concat([data, Buffer.from('fefee034030000551601fd', 'hex')]);
    return Buffer.from(data);
  }
  async serialClose(port: string) { this.calls.push(`serialClose ${port}`); }
  close() {}
}

export type Handler = (path: string, body: unknown) => unknown;
export function fakeServer(handle: Handler) {
  const seen: { path: string; body: unknown; headers: Record<string, string> }[] = [];
  const f = (async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname;
    const body = init.body ? JSON.parse(String(init.body)) : undefined;
    seen.push({ path, body, headers: init.headers as Record<string, string> });
    const out = handle(path, body);
    if (out instanceof Error) return new Response(JSON.stringify({ error: out.message }), { status: Number((out as { status?: number }).status ?? 500) });
    if (Buffer.isBuffer(out)) return new Response(out, { status: 200 });
    return new Response(JSON.stringify(out ?? {}), { status: 200 });
  }) as unknown as typeof fetch;
  return { f, seen };
}

export const HELLO = (over: Partial<HelloAnswer> = {}): HelloAnswer => ({
  id: 1, name: 'shack', server: { version: '1.2.0' }, update: null, idle: { idle: false, reason: 'transmitted 2 min ago' },
  // (rigctldPort 1: nothing listens there, so no test can reach a rigctld running on the computer that runs it)
  config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: 1 }, audio: { playback: 'radio-out', capture: 'radio-in' } }, ...over,
});

/** The usual hello with a rigctld at `port` (WSJT-X is only started once one says the radio is on receive). */
export const rigHello = (port: number, over: Partial<HelloAnswer> = {}) => HELLO({ config: { ...HELLO().config, radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: port } }, ...over });

export function agentWith(handle: Handler, version = '1.2.0') {
  const p = new FakePlatform();
  const srv = fakeServer(handle);
  let clock = 1_000_000;
  const home = mkdtempSync(join(tmpdir(), 'w1giv-station-'));
  homes.push(home);
  const a = new Agent(p, new Client('http://192.0.2.1:8080/', 'tok', srv.f), version, home, () => clock);
  return { a, p, srv, home, tick: (ms: number) => { clock += ms; } };
}

export function sstvWav(samples: number): Buffer {
  const b = Buffer.alloc(44 + samples * 2);
  b.write('RIFF', 0); b.writeUInt32LE(36 + samples * 2, 4); b.write('WAVEfmt ', 8); b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22);
  b.writeUInt32LE(12000, 24); b.writeUInt32LE(24000, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write('data', 36); b.writeUInt32LE(samples * 2, 40);
  for (let i = 0; i < samples; i++) b.writeInt16LE(20000, 44 + i * 2);
  return b;
}
