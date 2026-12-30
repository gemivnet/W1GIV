// Talking to rigctld (hamlib's network rig daemon) the way the old helper did: is it there, does the radio answer,
// and the radio's clock. Plus reading the model list `rigctld -l` prints.
import { connect } from 'node:net';

/** Send lines to rigctld and read until `done` says the answer is complete (or the time runs out). */
export function rigQuery(port: number, lines: string[], done: (text: string) => boolean, timeoutMs = 8000, host = '127.0.0.1'): Promise<string> {
  return new Promise((resolve, reject) => {
    const s = connect({ host, port });
    let text = '';
    const t = setTimeout(() => { s.destroy(); if (text) resolve(text); else reject(new Error('no answer')); }, timeoutMs);
    s.once('connect', () => s.write(lines.map((l) => `${l}\n`).join('')));
    s.on('data', (d) => { text += d.toString('latin1'); if (done(text)) { clearTimeout(t); s.end(); resolve(text); } });
    s.once('error', (e) => { clearTimeout(t); reject(e); });
    // closed without the whole answer: what there is
    s.once('close', () => { clearTimeout(t); resolve(text); });
  });
}

/**
 * 'ok': rigctld answered with the frequency. 'radio': it took the connection but the radio did not answer (off,
 * rebooting, unplugged): restarting rigctld cannot help. 'dead': no connection at all (rigctld hung or gone).
 */
export async function rigHealth(port: number, host = '127.0.0.1'): Promise<'ok' | 'radio' | 'dead'> {
  let connected = false;
  try {
    const text = await new Promise<string>((resolve, reject) => {
      const s = connect({ host, port });
      let buf = '';
      // 3 s to connect, then 8 s for the radio to answer
      let t = setTimeout(() => { s.destroy(); reject(new Error('timeout')); }, 3000);
      s.once('connect', () => {
        connected = true; clearTimeout(t);
        t = setTimeout(() => { s.destroy(); resolve(buf); }, 8000);
        s.write('f\n');
      });
      s.on('data', (d) => { buf += d.toString('latin1'); if (buf.includes('\n')) { clearTimeout(t); s.end(); resolve(buf); } });
      s.once('error', (e) => { clearTimeout(t); reject(e); });
    });
    return /^\d+\s*$/m.test(text.split('\n')[0] ?? '') ? 'ok' : 'radio';
  } catch { return connected ? 'radio' : 'dead'; }
}

/** The radio's clock against this computer's, set when more than 2 minutes off (the IC-7100 loses it with a flat backup battery). */
export async function syncRadioClock(port: number, now = new Date(), host?: string): Promise<string | null> {
  const text = await rigQuery(port, ['+\\get_clock'], (t) => /RPRT/.test(t), 8000, host);
  const m = /(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})/.exec(text);
  if (!m) return null;
  const radio = new Date(m[1]!); // read as local time, as the radio keeps it
  if (Math.abs(now.getTime() - radio.getTime()) < 120_000) return null;
  const off = -now.getTimezoneOffset(), sign = off < 0 ? '-' : '+', hh = String(Math.floor(Math.abs(off) / 60)).padStart(2, '0');
  const p = (n: number) => String(n).padStart(2, '0');
  const local = `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}T${p(now.getHours())}:${p(now.getMinutes())}:${p(now.getSeconds())}${sign}${hh}`;
  await rigQuery(port, [`+\\set_clock ${local}`], (t) => /RPRT/.test(t), 8000, host);
  return `radio clock was ${m[1]}: set to ${local}`;
}

/** A CAT power-on: harmless when the radio is on, wakes an Icom that is off but still on USB. */
export const powerOn = (port: number, host?: string) => rigQuery(port, ['\\set_powerstat 1'], (t) => t.includes('\n'), 10_000, host);

export interface RigModel { model: number; maker: string; name: string }

/** `rigctld -l`: a header line, then one line per model in fixed columns. */
export function parseModels(text: string): RigModel[] {
  const lines = text.split(/\r?\n/);
  const head = lines.findIndex((l) => /Rig\s*#/.test(l) && /Mfg/.test(l) && /Model/.test(l));
  if (head < 0) return [];
  const h = lines[head]!, mfg = h.indexOf('Mfg'), model = h.indexOf('Model'), ver = h.indexOf('Version');
  const out: RigModel[] = [];
  for (const l of lines.slice(head + 1)) {
    const num = Number(l.slice(0, mfg).trim());
    if (!Number.isInteger(num) || num <= 0) continue;
    const maker = l.slice(mfg, model).trim(), name = l.slice(model, ver > 0 ? ver : undefined).trim();
    if (maker && name) out.push({ model: num, maker, name });
  }
  return out;
}
