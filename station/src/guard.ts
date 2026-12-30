// The guard in front of rigctld. rigctld skips what it does not know, so a web page open in a browser on this computer
// could POST a body holding "T 1" to it and key the radio (no firewall filters loopback). So the real rigctld listens
// only on a loopback address and port nobody can guess, and the app relays the station's port to it, line by line:
// anything a web browser sends closes the connection, and so does the little of rigctld that reads past its own line or
// runs raw commands. Parsed as Hamlib 4.7.1 does (tests/rigctl_parse.c). (The Rust app's twin: guard.rs.)
import { randomInt } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { connect, createServer, type Server, type Socket } from 'node:net';
import { join } from 'node:path';
import { log } from './log.js';

export interface RigAddr { host: string; port: number }

/** A new address for rigctld: somewhere in 127.0.0.0/8, never 127.0.0.x. (macOS has only 127.0.0.1.) */
export function pickAddr(platform: string = process.platform): RigAddr {
  const port = randomInt(20_000, 48_000);
  if (platform === 'darwin') return { host: '127.0.0.1', port };
  for (;;) {
    const a = randomInt(0, 256), b = randomInt(0, 256), c = randomInt(1, 255);
    if (a || b) return { host: `127.${a}.${b}.${c}`, port };
  }
}

/** Where the rigctld with this command line listens, when it is one behind the guard (the last -t counts). */
export function addrInCmd(cmd: string): RigAddr | null {
  if (typeof cmd !== 'string') return null;
  const host = /(?:^|\s)-T\s*"?(127(?:\.\d{1,3}){3})"?(?=\s|$)/.exec(cmd)?.[1];
  const port = Number([...cmd.matchAll(/(?:^|\s)-t\s*(\d+)/g)].at(-1)?.[1]);
  return host && port > 0 && port < 65536 ? { host, port } : null;
}

/** In the app's folder: where the guarded rigctld listens, for an app or a supervisor started after it. */
export const HIDDEN = 'rigctld.json';

export function readHidden(home: string): RigAddr | null {
  try {
    const a = JSON.parse(readFileSync(join(home, HIDDEN), 'utf8')) as RigAddr;
    return /^127(\.\d{1,3}){3}$/.test(a.host) && Number.isInteger(a.port) && a.port > 0 && a.port < 65536 ? { host: a.host, port: a.port } : null;
  } catch { return null; }
}

export const MAX_LINE = 1000;
/** Commands of one client that may wait for rigctld's answer. A rig client sends one and waits. */
export const MAX_WAITING = 64;
/** Replies a client has not taken: this long, or this much, and it is dropped. */
export const BACKLOG_FOR = 2000;
const MAX_BACKLOG = 1 << 20;

/** A line only a web browser (or something that is not a rig client) sends. */
export function looksWeb(line: string): boolean {
  return /^(GET|HEAD|POST|PUT|DELETE|CONNECT|OPTIONS|TRACE|PATCH) /.test(line) || /^[A-Za-z][A-Za-z0-9-]*:/.test(line)
    || line.startsWith('/') || line.includes(' HTTP/');
}

// rigctld's commands: letter ('' for none), long name, words it takes, and whether it takes no VFO word in VFO mode
const COMMANDS = `F set_freq 1,f get_freq 0,M set_mode 2,m get_mode 0,I set_split_freq 1,i get_split_freq 0,X set_split_mode 2,
x get_split_mode 0,K set_split_freq_mode 3,k get_split_freq_mode 0,S set_split_vfo 2,s get_split_vfo 0,N set_ts 1,n get_ts 0,
L set_level 2,l get_level 1,U set_func 2,u get_func 1,P set_parm 2 n,p get_parm 1 n,G vfo_op 1,g scan 2,A set_trn 1 n,
a get_trn 0 n,R set_rptr_shift 1,r get_rptr_shift 0,O set_rptr_offs 1,o get_rptr_offs 0,C set_ctcss_tone 1,c get_ctcss_tone 0,
D set_dcs_code 1,d get_dcs_code 0,- set_ctcss_sql 1,- get_ctcss_sql 0,- set_dcs_sql 1,- get_dcs_sql 0,V set_vfo 1 n,v get_vfo 0 n,
T set_ptt 1,t get_ptt 0,E set_mem 1,e get_mem 0,h get_channel 2 n,B set_bank 1,_ get_info 0 n,J set_rit 1,j get_rit 0,
Z set_xit 1,z get_xit 0,Y set_ant 2,y get_ant 1,- set_powerstat 1 n,- get_powerstat 0 n,- send_dtmf 1 n,- recv_dtmf 0 n,
- reset 1 n,b send_morse line n,- stop_morse 0 n,- wait_morse 0 n,- send_voice_mem 1 n,- stop_voice_mem 0 n,- get_dcd 0 n,
- uplink 1 n,- set_twiddle 1 n,- get_twiddle 0 n,- set_cache 1 n,- get_cache 0 n,2 power2mW 3 n,4 mW2power 3 n,1 dump_caps 0 n,
3 dump_conf 0 n,- dump_state 0 n,- chk_vfo 0 n,- set_vfo_opt 1 n,- get_vfo_info 1 n,- get_rig_info 0 n,- get_vfo_list 0 n,
- get_modes 0 n,- get_clock 0 n,- set_clock 1 n,- halt 0 n,- pause 1 n,- password 1 n,- set_separator 1 n,- get_separator 0 n,
- set_lock_mode 1 n,- get_lock_mode 0 n,- get_mode_bandwidths 1 n,- send_raw raw n,- client_version 1 n,- hamlib_version 0 n,
- set_gpio 2 n,- get_gpio 1 n,- set_conf 2 n,- get_conf 1 n,- test 1 n`;
// Not here, so refused: w / send_cmd and W / send_cmd_rx (raw bytes to the radio, which W1GIV does not use) and
// H / set_channel (it reads its fields from the lines after it).
interface Command { name: string; words: number | 'line' | 'raw'; noVfo: boolean }
const byName = new Map<string, Command>(), byLetter = new Map<string, Command>();
for (const entry of COMMANDS.split(',')) {
  const [letter, name, words, n] = entry.trim().split(' ') as [string, string, string, string?];
  const c: Command = { name, words: words === 'line' || words === 'raw' ? words : Number(words), noVfo: n === 'n' };
  byName.set(name, c);
  if (letter !== '-') byLetter.set(letter, c);
}

/** The one form of send_raw W1GIV sends (a bank selected by CI-V). Hamlib 4.7.1 overflows its stack on others. */
const SEND_RAW = /^\+?\\send_raw ([0-9]{1,2}) x[0-9A-Fa-f]{2}(;x[0-9A-Fa-f]{2}){0,63}\r?$/;

const space = (c: string | undefined) => c === ' ' || c === '\t' || c === '\r';
/** C's ispunct, without the four rigctld does not take as a separator. */
const separator = (c: string) => /^[!"$%&'*+,\-./:;<=>?@[\]^`{|}~]$/.test(c);

/** Why this line may not reach rigctld, or null. `vfo` is the connection's VFO mode, which the line may switch. */
export function checkLine(line: string, state: { vfo: boolean }): string | null {
  if (looksWeb(line)) return 'it is what a web browser sends';
  const n = line.length;
  let i = 0;
  /** The next word, which must be on this line: rigctld would otherwise take it from the next one. */
  const word = (): string | null => {
    if (!space(line[i])) return null;
    while (space(line[i])) i++;
    const from = i;
    while (i < n && !space(line[i])) i++;
    return i > from && i - from <= 500 ? line.slice(from, i) : null;
  };
  while (i < n) {
    if (space(line[i])) { i++; continue; }
    // the reply's form: '+', then one punctuation character
    if (line[i] === '+') i++;
    if (i < n && separator(line[i]!)) i++;
    if (i >= n || space(line[i])) continue;
    const c = line[i]!;
    // a comment, to the end of the line or a carriage return
    if (c === '#') { while (i < n && line[i] !== '\r') i++; continue; }
    if (c === 'q' || c === 'Q') return null;
    let cmd: Command | undefined;
    if (c === '\\') {
      const name = /^[^ \t\r]*/.exec(line.slice(i + 1))![0];
      cmd = byName.get(name);
      i += 1 + name.length;
    } else {
      cmd = byLetter.get(c);
      i++;
    }
    if (!cmd) return 'it holds a command that is not passed on';
    if (cmd.words === 'raw') return SEND_RAW.test(line) && Number(SEND_RAW.exec(line)![1]) <= 64 ? null : 'send_raw in a form that is not passed on';
    // the rest of the line is the text (rigctld reads at most 510 characters and would run what follows)
    if (cmd.words === 'line') return n - i > 0 && n - i <= 500 ? null : 'send_morse without its text on the line';
    if (state.vfo && !cmd.noVfo && word() === null) return 'a command without its VFO on the line';
    let first = '';
    for (let k = 0; k < cmd.words; k++) {
      const w = word();
      if (w === null) return 'a command without all it takes on the line';
      // ("M ?" lists the modes and takes no second word)
      if (k === 0) { first = w; if (w.startsWith('?')) break; }
    }
    if (cmd.name === 'set_vfo_opt') {
      if (first !== '0' && first !== '1') return 'set_vfo_opt takes 0 or 1';
      state.vfo = first === '1';
    }
  }
  return null;
}

/** Blank and comment lines: rigctld does nothing for them and answers nothing, so they are not passed on. */
// (part by part: one pattern over the whole line can be made to backtrack without end)
const isNothing = (line: string) => line.split('\r').every((part) => /^[ \t]*(?:#|$)/.test(part));
// No rig client sends them. A connection pumping them would keep the app too busy to beat to its watch
const MAX_NOTHING = 100;

/** Connections served at once. */
export const MAX_CLIENTS = 32;
// Past those, a connection is taken only for unkeying: it may say these and nothing else, so that a Halt gets through
// however many connections sit there. None of the 32 is ever closed for a newer one.
const UNKEY = /^\+?(?:T 0|\\set_ptt 0|t|\\get_ptt)\r?$/;
const UNKEY_OFF = /^\+?(?:T 0|\\set_ptt 0)\r?$/m;
// Extra ones waiting for no answer give way, the oldest first. There is room for many: one that has just come must not
// be gone before its line is read, however fast others come. Extra ones waiting for an answer are never given up for
// a newer one; past MAX_BUSY of them an unkey is still passed on, only its answer is not waited for.
const MAX_IDLE = 512, MAX_BUSY = 64, UNKEYER_FOR = 10_000;

/** What a connection's place among the others depends on: a line about to be passed on (false: the connection is done
 *  with), and everything it asked answered. */
interface Seat { accepted(pass: string): boolean; answered(): void }

/** A connection's bytes, cut into lines; only whole lines that pass are handed on. */
export class LineGate {
  private line = '';
  private nothing = 0;
  constructor(private check: (line: string) => string | null) {}
  /** `pass`: the lines (with their newlines) that may go on. `refused`: why the connection ends now. */
  feed(data: Buffer): { pass: string; refused: string | null } {
    let pass = '';
    for (const b of data) {
      if (b === 0x0a) {
        const why = this.check(this.line);
        if (why) return { pass, refused: why };
        if (!isNothing(this.line)) { pass += `${this.line}\n`; this.nothing = 0; }
        else if (++this.nothing > MAX_NOTHING) return { pass, refused: 'too many empty lines' };
        this.line = '';
        continue;
      }
      if ((b < 0x20 && b !== 0x09 && b !== 0x0d) || b >= 0x7f) return { pass, refused: 'it holds bytes no rig client sends' };
      this.line += String.fromCharCode(b);
      if (this.line.length > MAX_LINE) return { pass, refused: 'a line is too long' };
    }
    return { pass, refused: null };
  }
}

/** The station's rigctld port, on all addresses as rigctld was, relayed to the real one. */
export class Guard {
  private server: Server | null = null;
  private port = 0;
  private open = new Set<Socket>();
  private saidAt = 0;
  private clients = 0;
  private idle = new Set<Socket>();
  private busy = 0;
  private unkeying = false;
  /** A connection that has sent no command by now is closed (rig clients send one as they connect). */
  silentFor = 30_000;
  private turn: Promise<unknown> = Promise.resolve();
  constructor(private target: () => RigAddr | null, private host = '0.0.0.0') {}

  get listening(): boolean { return !!this.server; }

  /** Listen on `port` (nothing to do when it already does). Throws when the port cannot be had. */
  listen(port: number): Promise<void> {
    const run = async () => {
      if (this.server && this.port === port) return;
      this.close();
      const server = createServer({ allowHalfOpen: true }, (c) => this.accept(c));
      await new Promise<void>((resolve, reject) => {
        server.once('error', reject);
        // (a long queue of connections not yet taken: a burst of them must not turn an unkey away)
        server.listen({ port, host: this.host, backlog: 4096 }, () => { server.off('error', reject); resolve(); });
      });
      server.on('error', (e) => log('guard', e.message));
      this.server = server; this.port = port;
    };
    const p = this.turn.then(run, run);
    this.turn = p.catch(() => {});
    return p;
  }

  close(): void {
    this.server?.close();
    this.server = null;
    for (const s of this.open) s.destroy();
    this.open.clear();
  }

  private refused(why: string): void {
    if (Date.now() - this.saidAt < 60_000) return;
    this.saidAt = Date.now();
    log('guard', `a connection to the rigctld port was closed: ${why}`);
  }

  private accept(client: Socket): void {
    // (one whose computer has gone is found out in the end)
    client.setKeepAlive(true, 30_000);
    if (this.clients < MAX_CLIENTS) {
      this.clients++;
      const silent = setTimeout(() => client.destroy(), this.silentFor);
      silent.unref();
      client.once('close', () => { clearTimeout(silent); this.clients--; });
      const state = { vfo: false };
      this.relay(client, (l) => checkLine(l, state), { accepted: () => { clearTimeout(silent); return true; }, answered: () => {} });
      return;
    }
    if (this.idle.size >= MAX_IDLE) {
      const oldest = this.idle.values().next().value!;
      this.idle.delete(oldest);
      oldest.destroy();
    }
    this.idle.add(client);
    let held = false, spoke = false;
    const late = setTimeout(() => client.destroy(), UNKEYER_FOR);
    late.unref();
    client.once('close', () => { clearTimeout(late); this.idle.delete(client); if (held) this.busy--; held = false; });
    this.relay(client, (l) => (isNothing(l) || UNKEY.test(l) ? null : 'too many connections'), {
      accepted: (pass) => {
        if (held) return true;
        if (this.busy < MAX_BUSY) { held = true; this.busy++; this.idle.delete(client); spoke = true; return true; }
        // (one that has its way to rigctld already costs nothing more)
        if (spoke) return true;
        if (UNKEY_OFF.test(pass)) this.unkeyUnanswered();
        client.destroy();
        return false;
      },
      answered: () => { if (!held) return; held = false; this.busy--; if (!client.destroyed) this.idle.add(client); },
    });
  }

  /** 'T 0' to rigctld with nobody waiting for the answer. One on its way, not yet written, does for all that ask. */
  private unkeyUnanswered(): void {
    const to = this.unkeying ? null : this.target();
    if (!to) return;
    this.unkeying = true;
    const r = connect({ host: to.host, port: to.port });
    const done = () => { this.unkeying = false; };
    r.once('connect', () => { done(); r.end('T 0\n'); });
    r.on('data', () => {});
    r.on('error', done);
    setTimeout(() => { done(); r.destroy(); }, 5000).unref();
  }

  /** One client and one connection to rigctld of its own, so that none waits for another. */
  private relay(client: Socket, check: (line: string) => string | null, seat: Seat): void {
    const gate = new LineGate(check);
    let rig: Socket | null = null, over = false, waiting = 0, late: NodeJS.Timeout | undefined;
    const keep = (s: Socket) => { s.setNoDelay(true); this.open.add(s); s.on('close', () => this.open.delete(s)); };
    keep(client);
    const drop = (why: string) => { over = true; this.refused(why); rig?.destroy(); client.destroy(); };
    // rigctld is connected to for the first line that passes, not before
    const upstream = (to: RigAddr): Socket => {
      const r = connect({ host: to.host, port: to.port, allowHalfOpen: true });
      keep(r);
      // rigctld is always read: it holds its one lock on the radio while it writes, so a client that does not take its
      // replies would hold up every other one, unkeying included. Such a client is dropped instead
      r.on('data', (d: Buffer) => {
        for (const b of d) if (b === 0x0a && waiting > 0) waiting--;
        if (client.destroyed || client.writableEnded) return;
        client.write(d);
        if (!waiting) seat.answered();
        if (client.writableLength > MAX_BACKLOG) drop('it does not take its replies');
        else if (client.writableNeedDrain) late ??= setTimeout(() => drop('it does not take its replies'), BACKLOG_FOR);
      });
      client.on('drain', () => { clearTimeout(late); late = undefined; });
      // rigctld closed or is not there: the client hears so at once
      const gone = () => { client.end(); setTimeout(() => client.destroy(), 1000).unref(); };
      r.on('end', gone);
      r.on('close', gone);
      r.on('error', () => client.destroy());
      return r;
    };
    client.on('data', (d: Buffer) => {
      if (over) return;
      const r = gate.feed(d);
      if (r.pass) {
        if (!seat.accepted(r.pass)) { over = true; return; }
        waiting += r.pass.split('\n').length - 1;
        if (waiting > MAX_WAITING) { drop('too many commands wait for an answer'); return; }
        if (!rig) {
          const to = this.target();
          if (!to) { client.destroy(); return; }
          rig = upstream(to);
        }
        if (!rig.write(r.pass, 'latin1')) { client.pause(); rig.once('drain', () => client.resume()); }
      }
      if (r.refused) { over = true; this.refused(r.refused); rig?.end(); client.destroy(); }
    });
    // the client is done sending: rigctld is told so, and its answers still come back
    client.on('end', () => { if (rig) rig.end(); else client.end(); });
    // and when the client is gone rigctld's side closes, after what was on its way to it
    client.on('close', () => { clearTimeout(late); rig?.end(); if (rig) setTimeout(() => rig?.destroy(), 5000).unref(); });
    client.on('error', () => {});
  }
}
