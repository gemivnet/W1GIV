// The receive-audio noise meter's numbers, for platforms that hand the app raw samples (Linux, through parec): the
// same as the Windows host's W1Noise. Every 50 ms block of 16-bit mono 48 kHz audio gives
// [start ms, median power 300-2700 Hz in dBFS, RMS dBFS, peak dBFS], one decimal, as the server expects.
export const RATE = 48_000, BLOCK = 2400, NFFT = 2048;

const WIN = Array.from({ length: NFFT }, (_, i) => 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / (NFFT - 1)));
const WSUM = WIN.reduce((a, w) => a + w * w, 0);
const LO = Math.ceil((300 * NFFT) / RATE), HI = Math.floor((2700 * NFFT) / RATE);

function fft(re: Float64Array, im: Float64Array): void {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) { [re[i], re[j]] = [re[j]!, re[i]!]; [im[i], im[j]] = [im[j]!, im[i]!]; }
  }
  for (let len = 2; len <= n; len <<= 1) {
    const a = (-2 * Math.PI) / len, wr = Math.cos(a), wi = Math.sin(a);
    for (let i = 0; i < n; i += len) {
      let cr = 1, ci = 0;
      for (let j = 0; j < len / 2; j++) {
        const u = i + j, v = i + j + len / 2;
        const xr = re[v]! * cr - im[v]! * ci, xi = re[v]! * ci + im[v]! * cr;
        re[v] = re[u]! - xr; im[v] = im[u]! - xi; re[u]! += xr; im[u]! += xi;
        const t = cr * wr - ci * wi; ci = cr * wi + ci * wr; cr = t;
      }
    }
  }
}

const f1 = (x: number) => Math.round(x * 10) / 10;

/** One block (BLOCK samples) that ended at `endMs`. */
export function analyse(pcm: Int16Array, endMs: number): [number, number, number, number] {
  let sq = 0, pk = 0;
  for (let i = 0; i < pcm.length; i++) { const v = pcm[i]! / 32768; sq += v * v; if (Math.abs(v) > pk) pk = Math.abs(v); }
  const re = new Float64Array(NFFT), im = new Float64Array(NFFT);
  for (let i = 0; i < NFFT; i++) re[i] = (pcm[pcm.length - NFFT + i]! / 32768) * WIN[i]!;
  fft(re, im);
  const pw: number[] = [];
  for (let b = LO; b <= HI; b++) pw.push(re[b]! * re[b]! + im[b]! * im[b]!);
  pw.sort((a, b) => a - b);
  const med = pw[Math.floor(pw.length / 2)]! / (NFFT * WSUM);
  return [Math.round(endMs - (pcm.length * 1000) / RATE), f1(10 * Math.log10(Math.max(med, 1e-20))), f1(10 * Math.log10(Math.max(sq / pcm.length, 1e-20))), f1(20 * Math.log10(Math.max(pk, 1e-10)))];
}

/** Cuts a byte stream of s16le samples into blocks and keeps the results until they are taken. */
export class NoiseMeter {
  private buf = Buffer.alloc(0);
  private out: [number, number, number, number][] = [];
  lastBlock = 0;
  // the same audio at 12 kHz for SSTV (each 4 samples averaged, as the Windows host does), up to 10 s
  private pcm12: number[] = [];
  private decAcc = 0;
  private decN = 0;
  private odd: number | null = null;
  push(chunk: Buffer, now = Date.now()): void {
    let i = 0;
    if (this.odd !== null && chunk.length) { this.decimate(Buffer.from([this.odd, chunk[0]!]).readInt16LE(0)); i = 1; this.odd = null; }
    for (; i + 1 < chunk.length; i += 2) this.decimate(chunk.readInt16LE(i));
    if (i < chunk.length) this.odd = chunk[i]!;
    if (this.pcm12.length > 120_000) this.pcm12.splice(0, this.pcm12.length - 120_000);
    this.buf = Buffer.concat([this.buf, chunk]);
    const bytes = BLOCK * 2;
    const blocks = Math.floor(this.buf.length / bytes);
    for (let k = 0; k < blocks; k++) {
      const slice = this.buf.subarray(k * bytes, (k + 1) * bytes);
      const pcm = new Int16Array(BLOCK);
      for (let i = 0; i < BLOCK; i++) pcm[i] = slice.readInt16LE(i * 2);
      // the last block ends now; earlier ones 50 ms apart before it
      this.out.push(analyse(pcm, now - (blocks - 1 - k) * 50));
      this.lastBlock = now;
    }
    this.buf = this.buf.subarray(blocks * bytes);
    if (this.out.length > 1200) this.out.splice(0, this.out.length - 1200);
  }
  drain(): [number, number, number, number][] { const o = this.out; this.out = []; return o; }
  private decimate(v: number): void { this.decAcc += v; if (++this.decN === 4) { this.pcm12.push(Math.trunc(this.decAcc / 4)); this.decAcc = 0; this.decN = 0; } }
  /** The 12 kHz audio since the last call, s16le. */
  drainPcm(): Buffer {
    const b = Buffer.alloc(this.pcm12.length * 2);
    this.pcm12.forEach((v, k) => b.writeInt16LE(v, k * 2));
    this.pcm12 = [];
    return b;
  }
}
