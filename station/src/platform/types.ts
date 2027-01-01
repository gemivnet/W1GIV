// What the station app needs from the computer it runs on. Windows (windows.ts) does it through its PowerShell host,
// Linux (linux.ts) through PulseAudio, AT-SPI and /proc. Jobs only ever talk to this.
export interface SerialDevice { path: string; name?: string; vid?: string; pid?: string }
export interface Devices { serial: SerialDevice[]; playback: string[]; capture: string[] }
export interface Proc { pid: number; cmd: string }
export interface NoiseDrain { blocks: [number, number, number, number][]; device: string; error: string; idleMs: number }

export interface Platform {
  readonly name: 'win32' | 'linux';
  devices(): Promise<Devices>;
  /** The radio's serial port is there and, when one is named, its sound card too. */
  radioPresent(port: string, capture?: string): Promise<boolean>;
  processes(image: string): Promise<Proc[]>;
  kill(pid: number): void;
  /** WSJT-X: where it is and the rigctld that comes with it (or hamlib's own). */
  findWsjtx(hint?: string): Promise<{ exe: string; version?: string } | null>;
  findRigctld(wsjtxExe?: string): Promise<string | null>;
  wsjtxImage: string;
  rigctldImages: string[];
  /** Start WSJT-X so it outlives this app (an update of the app must not close it). */
  startWsjtx(exe: string): void;
  /** Close WSJT-X so it saves its settings; force after waitMs. */
  closeWsjtx(waitMs: number): Promise<string>;
  wsjtxIni(): string;
  /** The radio sound card's playback level, 0 to 1, or -1 when the device is not there. */
  volumeGet(device: string): Promise<number>;
  volumeSet(device: string, v: number): Promise<boolean>;
  pressEnableTx(): Promise<string>;
  /** Tick or untick WSJT-X's "Tx even/1st". */
  setTxFirst(on: boolean): Promise<string>;
  /** WSJT-X's Halt Tx: Enable Tx off, Tune off. */
  pressHaltTx(): Promise<string>;
  hold(tick: boolean): Promise<boolean | null>;
  setTxDf(hz: number): Promise<string>;
  noiseStart(device: string): Promise<string>;
  noiseDrain(): Promise<NoiseDrain>;
  noiseStop(): Promise<void>;
  /** Restart the radio's USB sound card (it can stop sending audio while still listed as working): '' once asked,
   *  else why not. Windows only, through a task an administrator set up once (station/windows/allow-sound-card-restart.ps1). */
  restartSoundCard?(): Promise<string>;
  /** The receive audio noiseStart opened, at 12 kHz (each 4 samples averaged), s16le, since the last call. */
  pcmDrain(): Promise<Buffer>;
  /** Play a WAV file (an SSTV picture) on the playback device: '' when it started, else why not. Keying is the app's. */
  playStart(device: string, path: string): Promise<string>;
  /** Before anything keys: '' when the playback device is there and the player can read the file, else why not. */
  playCheck(device: string, path: string): Promise<string>;
  playState(): Promise<{ playing: boolean; error: string }>;
  playStop(): Promise<void>;
  vnaFind(): Promise<string | null>;
  vnaRun(commands: { cmd: string; timeoutMs: number }[]): Promise<string[]>;
  vnaClose(): Promise<void>;
  /** A serial port for the CI-V bus: write `data`, then read for up to waitMs or until the bytes read hold a frame
   * starting with `until` through its FD. The port stays open between calls; serialClose lets it go. */
  serialXfer(port: string, baud: number, data: Buffer, waitMs: number, until: Buffer): Promise<Buffer>;
  serialClose(port: string): Promise<void>;
  /** Hold off sleep while `on`. When the computer goes to sleep or the user logs off all the same, the radio behind the
   *  rigctld on `rigPort` is switched to receive. (Linux: install-station.sh's sleep hook does the second part.) */
  power?(on: boolean, rigPort: number, rigHost: string): Promise<void>;
  close(): void;
}
