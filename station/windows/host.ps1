# W1GIV station app: the Windows host. The station app (w1giv-station.exe) starts one of these per job and talks to it
# in JSON lines over stdin/stdout: {"id":1,"cmd":"volume.get","args":{...}} -> {"id":1,"ok":true,"result":...}.
# It holds the Windows-only parts, each kept as it was proven on the air in the scripts it replaces (legacy/):
#   volume.get/set      the radio sound card's playback level (Core Audio, W1Vol)
#   uia.haltTx          press Halt Tx (when the app has lost the server for over a minute)
#   uia.enableTx        press WSJT-X's Enable Tx (UI Automation Invoke; Toggle only ticks the box and leaves Tx off)
#   uia.hold            read, and with tick press, Hold Tx Freq
#   uia.txdf            set the Tx frequency box (audio Hz)
#   every press first starts W1Focus: WSJT-X takes the foreground ~20 ms after a UI Automation change; a 1 ms watcher
#   hands it back to the window that had it (WSJT-X is in front 1 to 2 ms, under one screen refresh)
#   wsjtx.close         WM_CLOSE to the main "WSJT-X  v..." window (CloseMainWindow can pick the Wide Graph), kill after 20 s
#   noise.start/drain   receive audio meter: 50 ms blocks, median 300-2700 Hz power, RMS, peak (winmm waveIn, W1Noise)
#   noise.pcm           the same receive audio at 12 kHz (each 4 samples averaged), base64 s16le, for SSTV pictures
#   play.check/start/state/stop  a WAV file to the radio's sound card (winmm waveOut, W1Play): an SSTV picture; keying is the app's
#   vna.find/run/close  the NanoVNA's USB serial shell (STM32 VCP 0483:5740)
#   serial.xfer/close   the CI-V bus: write bytes, read until the radio's answer is in (framing in civ.ts)
#   devices             serial ports with USB ids, playback and capture device names
#   processes           running processes by name, with command lines
#   radio.present       the radio's serial port and sound card both present
# Nothing here transmits by itself: Enable Tx is pressed only when the server asks, right after a Call CQ.
param([switch]$SelfTest)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
[Console]::InputEncoding = New-Object Text.UTF8Encoding $false

Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
  int RegisterControlChangeNotify(IntPtr p); int UnregisterControlChangeNotify(IntPtr p);
  int GetChannelCount(out uint n); int SetMasterVolumeLevel(float db, Guid ctx); int SetMasterVolumeLevelScalar(float v, Guid ctx);
  int GetMasterVolumeLevel(out float db); int GetMasterVolumeLevelScalar(out float v);
}
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice { int Activate(ref Guid iid, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); int OpenPropertyStore(int a, out IPropertyStore s); int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id); int GetState(out int s); }
[Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollection { int GetCount(out uint n); int Item(uint i, out IMMDevice d); }
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator { int EnumAudioEndpoints(int flow, int mask, out IMMDeviceCollection c); }
[Guid("886d8eeb-8cf2-4446-8d02-cdba1dbdcf99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPropertyStore { int GetCount(out int n); int GetAt(int i, out PROPERTYKEY k); int GetValue(ref PROPERTYKEY k, out PROPVARIANT v); }
[StructLayout(LayoutKind.Sequential)] struct PROPERTYKEY { public Guid fmtid; public int pid; }
[StructLayout(LayoutKind.Explicit)] struct PROPVARIANT { [FieldOffset(0)] public short vt; [FieldOffset(8)] public IntPtr p; }
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator {}
public static class W1Vol {
  static IAudioEndpointVolume Find(string name) {
    var e = (IMMDeviceEnumerator)new MMDeviceEnumerator(); IMMDeviceCollection c; e.EnumAudioEndpoints(0, 1, out c);
    uint n; c.GetCount(out n);
    var key = new PROPERTYKEY { fmtid = new Guid("a45c254e-df1c-4efd-8020-67d146a850e0"), pid = 14 };
    for (uint i = 0; i < n; i++) {
      IMMDevice d; c.Item(i, out d); IPropertyStore s; d.OpenPropertyStore(0, out s); PROPVARIANT v; s.GetValue(ref key, out v);
      string fn = Marshal.PtrToStringUni(v.p) ?? "";
      if (fn.IndexOf(name, StringComparison.OrdinalIgnoreCase) >= 0) {
        var iid = typeof(IAudioEndpointVolume).GUID; object o; d.Activate(ref iid, 23, IntPtr.Zero, out o); return (IAudioEndpointVolume)o;
      }
    }
    return null;
  }
  public static float Get(string name) { var v = Find(name); if (v == null) return -1; float x; v.GetMasterVolumeLevelScalar(out x); return x; }
  public static bool Set(string name, float x) { var v = Find(name); if (v == null) return false; v.SetMasterVolumeLevelScalar(x, Guid.Empty); return true; }
  /** Friendly names of the active endpoints: flow 0 = playback, 1 = capture. */
  public static string[] Names(int flow) {
    var e = (IMMDeviceEnumerator)new MMDeviceEnumerator(); IMMDeviceCollection c; e.EnumAudioEndpoints(flow, 1, out c);
    uint n; c.GetCount(out n); var key = new PROPERTYKEY { fmtid = new Guid("a45c254e-df1c-4efd-8020-67d146a850e0"), pid = 14 };
    var list = new System.Collections.Generic.List<string>();
    for (uint i = 0; i < n; i++) { IMMDevice d; c.Item(i, out d); IPropertyStore s; d.OpenPropertyStore(0, out s); PROPVARIANT v; s.GetValue(ref key, out v); list.Add(Marshal.PtrToStringUni(v.p) ?? ""); }
    return list.ToArray();
  }
}
"@

Add-Type -TypeDefinition @"
using System; using System.Threading; using System.Runtime.InteropServices;
public static class W1Focus {
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool f);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint p);
  [DllImport("winmm.dll")] static extern uint timeEndPeriod(uint p);
  static uint Pid(IntPtr h, out uint thread) { uint p; thread = GetWindowThreadProcessId(h, out p); return p; }
  public static void Keep(int wsjtxPid) {
    IntPtr prev = GetForegroundWindow(); uint t0;
    if (prev == IntPtr.Zero || Pid(prev, out t0) == (uint)wsjtxPid) return;
    var th = new Thread(() => {
      timeBeginPeriod(1); // Sleep(1) is otherwise 15.6 ms
      try {
        var end = DateTime.UtcNow.AddMilliseconds(2000);
        while (DateTime.UtcNow < end) {
          Thread.Sleep(1);
          IntPtr fg = GetForegroundWindow(); uint t;
          if (fg == prev || fg == IntPtr.Zero || Pid(fg, out t) != (uint)wsjtxPid) continue;
          if (!IsWindow(prev)) return;
          // a background process may only set the foreground while attached to the thread that holds it
          uint me = GetCurrentThreadId(); bool a = t != 0 && t != me && AttachThreadInput(me, t, true);
          SetForegroundWindow(prev); if (a) AttachThreadInput(me, t, false);
        }
      } finally { timeEndPeriod(1); }
    });
    th.IsBackground = true; th.Start();
  }
}
"@

Add-Type -TypeDefinition @"
using System; using System.Collections.Generic; using System.Globalization; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class W1Noise {
  [StructLayout(LayoutKind.Sequential)] struct WAVEFORMATEX { public ushort wFormatTag, nChannels; public uint nSamplesPerSec, nAvgBytesPerSec; public ushort nBlockAlign, wBitsPerSample, cbSize; }
  [StructLayout(LayoutKind.Sequential)] struct WAVEHDR { public IntPtr lpData; public uint dwBufferLength, dwBytesRecorded; public IntPtr dwUser; public uint dwFlags, dwLoops; public IntPtr lpNext, reserved; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct WAVEINCAPS { public ushort wMid, wPid; public uint vDriverVersion; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string szPname; public uint dwFormats; public ushort wChannels, wReserved1; }
  [DllImport("winmm.dll")] static extern uint waveInGetNumDevs();
  [DllImport("winmm.dll", CharSet = CharSet.Unicode, EntryPoint = "waveInGetDevCapsW")] static extern uint waveInGetDevCaps(UIntPtr id, ref WAVEINCAPS c, uint size);
  [DllImport("winmm.dll")] static extern uint waveInOpen(out IntPtr h, uint id, ref WAVEFORMATEX f, IntPtr cb, IntPtr inst, uint flags);
  [DllImport("winmm.dll")] static extern uint waveInPrepareHeader(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveInUnprepareHeader(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveInAddBuffer(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveInStart(IntPtr h);
  [DllImport("winmm.dll")] static extern uint waveInReset(IntPtr h);
  [DllImport("winmm.dll")] static extern uint waveInClose(IntPtr h);

  const int RATE = 48000, BLOCK = 2400, NFFT = 2048, NBUF = 16;
  static readonly object gate = new object();
  static List<string> outq = new List<string>();
  static Thread worker; static volatile bool running; static volatile string err = "";
  static long lastBlock;
  public static string DeviceName = "";
  // the receive audio at 12 kHz for SSTV: up to 10 s kept until taken
  static List<short> pcm12 = new List<short>();
  static int decAcc = 0, decN = 0;

  public static string Error { get { return err; } }
  /** Milliseconds since the last block came in (a stalled device stops sending them). */
  public static long Idle { get { return Environment.TickCount - Interlocked.Read(ref lastBlock); } }

  public static string Start(string name) {
    Stop();
    uint n = waveInGetNumDevs(); int found = -1; var names = new List<string>();
    for (uint i = 0; i < n; i++) {
      var c = new WAVEINCAPS(); waveInGetDevCaps((UIntPtr)i, ref c, (uint)Marshal.SizeOf(typeof(WAVEINCAPS)));
      names.Add(c.szPname);
      if (found < 0 && c.szPname.IndexOf(name, StringComparison.OrdinalIgnoreCase) >= 0) { found = (int)i; DeviceName = c.szPname; }
    }
    if (found < 0) { err = "no recording device named like '" + name + "' (have: " + string.Join(", ", names) + ")"; return err; }
    err = ""; running = true; Interlocked.Exchange(ref lastBlock, Environment.TickCount);
    worker = new Thread(() => Run((uint)found)) { IsBackground = true }; worker.Start();
    return "";
  }
  public static void Stop() { running = false; if (worker != null) { worker.Join(2000); worker = null; } }

  /** The 12 kHz audio since the last call, base64 s16le. */
  public static string Pcm() {
    short[] a; lock (gate) { a = pcm12.ToArray(); pcm12.Clear(); }
    var b = new byte[a.Length * 2]; Buffer.BlockCopy(a, 0, b, 0, b.Length);
    return Convert.ToBase64String(b);
  }

  /** The blocks since the last call, as JSON arrays [t, med, rms, peak], joined by commas. */
  public static string Drain() { lock (gate) { var s = string.Join(",", outq); outq.Clear(); return s; } }

  static void Run(uint id) {
    var f = new WAVEFORMATEX { wFormatTag = 1, nChannels = 1, nSamplesPerSec = RATE, wBitsPerSample = 16, nBlockAlign = 2, nAvgBytesPerSec = RATE * 2, cbSize = 0 };
    IntPtr h; uint r = waveInOpen(out h, id, ref f, IntPtr.Zero, IntPtr.Zero, 0);
    if (r != 0) { err = "waveInOpen failed: " + r; running = false; return; }
    int hs = Marshal.SizeOf(typeof(WAVEHDR)); int flagsAt = (int)Marshal.OffsetOf(typeof(WAVEHDR), "dwFlags"); int recAt = (int)Marshal.OffsetOf(typeof(WAVEHDR), "dwBytesRecorded");
    var hdrs = new IntPtr[NBUF];
    for (int i = 0; i < NBUF; i++) {
      var w = new WAVEHDR { lpData = Marshal.AllocHGlobal(BLOCK * 2), dwBufferLength = BLOCK * 2 };
      hdrs[i] = Marshal.AllocHGlobal(hs); Marshal.StructureToPtr(w, hdrs[i], false);
      waveInPrepareHeader(h, hdrs[i], (uint)hs); waveInAddBuffer(h, hdrs[i], (uint)hs);
    }
    waveInStart(h);
    var pcm = new short[BLOCK]; var re = new double[NFFT]; var im = new double[NFFT]; var pw = new List<double>();
    var win = new double[NFFT]; double wsum = 0; for (int i = 0; i < NFFT; i++) { win[i] = 0.5 - 0.5 * Math.Cos(2 * Math.PI * i / (NFFT - 1)); wsum += win[i] * win[i]; }
    int lo = (int)Math.Ceiling(300.0 * NFFT / RATE), hi = (int)Math.Floor(2700.0 * NFFT / RATE);
    int k = 0;
    try {
      while (running) {
        IntPtr hd = hdrs[k];
        if ((Marshal.ReadInt32(hd, flagsAt) & 1) == 0) { Thread.Sleep(5); continue; } // WHDR_DONE
        long end = (long)(DateTime.UtcNow - new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc)).TotalMilliseconds;
        int got = Marshal.ReadInt32(hd, recAt) / 2;
        IntPtr data = Marshal.ReadIntPtr(hd);
        if (got >= NFFT) {
          Marshal.Copy(data, pcm, 0, got);
          lock (gate) {
            for (int i = 0; i < got; i++) { decAcc += pcm[i]; if (++decN == 4) { pcm12.Add((short)(decAcc / 4)); decAcc = 0; decN = 0; } }
            if (pcm12.Count > 120000) pcm12.RemoveRange(0, pcm12.Count - 120000);
          }
          double sq = 0, pk = 0;
          for (int i = 0; i < got; i++) { double v = pcm[i] / 32768.0; sq += v * v; if (Math.Abs(v) > pk) pk = Math.Abs(v); }
          for (int i = 0; i < NFFT; i++) { re[i] = pcm[got - NFFT + i] / 32768.0 * win[i]; im[i] = 0; }
          Fft(re, im);
          pw.Clear(); for (int b = lo; b <= hi; b++) pw.Add(re[b] * re[b] + im[b] * im[b]);
          pw.Sort(); double med = pw[pw.Count / 2] / (NFFT * wsum);
          Func<double, string> fmt = x => x.ToString("0.0", CultureInfo.InvariantCulture);
          string line = "[" + (end - got * 1000L / RATE) + "," + fmt(10 * Math.Log10(Math.Max(med, 1e-20))) + "," + fmt(10 * Math.Log10(Math.Max(sq / got, 1e-20))) + "," + fmt(20 * Math.Log10(Math.Max(pk, 1e-10))) + "]";
          lock (gate) { outq.Add(line); if (outq.Count > 1200) outq.RemoveRange(0, outq.Count - 1200); }
          Interlocked.Exchange(ref lastBlock, Environment.TickCount);
        }
        Marshal.WriteInt32(hd, flagsAt, Marshal.ReadInt32(hd, flagsAt) & ~1);
        waveInAddBuffer(h, hd, (uint)hs);
        k = (k + 1) % NBUF;
      }
    } catch (Exception e) { err = e.Message; }
    finally {
      waveInReset(h);
      foreach (var hd in hdrs) { waveInUnprepareHeader(h, hd, (uint)hs); Marshal.FreeHGlobal(Marshal.ReadIntPtr(hd)); Marshal.FreeHGlobal(hd); }
      waveInClose(h); running = false;
    }
  }

  static void Fft(double[] re, double[] im) {
    int n = re.Length;
    for (int i = 1, j = 0; i < n; i++) {
      int bit = n >> 1; for (; (j & bit) != 0; bit >>= 1) j ^= bit; j ^= bit;
      if (i < j) { double t = re[i]; re[i] = re[j]; re[j] = t; t = im[i]; im[i] = im[j]; im[j] = t; }
    }
    for (int len = 2; len <= n; len <<= 1) {
      double a = -2 * Math.PI / len, wr = Math.Cos(a), wi = Math.Sin(a);
      for (int i = 0; i < n; i += len) {
        double cr = 1, ci = 0;
        for (int j = 0; j < len / 2; j++) {
          int u = i + j, v = i + j + len / 2;
          double xr = re[v] * cr - im[v] * ci, xi = re[v] * ci + im[v] * cr;
          re[v] = re[u] - xr; im[v] = im[u] - xi; re[u] += xr; im[u] += xi;
          double t = cr * wr - ci * wi; ci = cr * wi + ci * wr; cr = t;
        }
      }
    }
  }
}
"@

Add-Type -TypeDefinition @"
using System; using System.Collections.Generic; using System.IO; using System.Runtime.InteropServices;
public static class W1Play {
  [StructLayout(LayoutKind.Sequential)] struct WAVEFORMATEX { public ushort wFormatTag, nChannels; public uint nSamplesPerSec, nAvgBytesPerSec; public ushort nBlockAlign, wBitsPerSample, cbSize; }
  [StructLayout(LayoutKind.Sequential)] struct WAVEHDR { public IntPtr lpData; public uint dwBufferLength, dwBytesRecorded; public IntPtr dwUser; public uint dwFlags, dwLoops; public IntPtr lpNext, reserved; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct WAVEOUTCAPS { public ushort wMid, wPid; public uint vDriverVersion; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string szPname; public uint dwFormats; public ushort wChannels, wReserved1; public uint dwSupport; }
  [DllImport("winmm.dll")] static extern uint waveOutGetNumDevs();
  [DllImport("winmm.dll", CharSet = CharSet.Unicode, EntryPoint = "waveOutGetDevCapsW")] static extern uint waveOutGetDevCaps(UIntPtr id, ref WAVEOUTCAPS c, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutOpen(out IntPtr h, uint id, ref WAVEFORMATEX f, IntPtr cb, IntPtr inst, uint flags);
  [DllImport("winmm.dll")] static extern uint waveOutPrepareHeader(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutUnprepareHeader(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutWrite(IntPtr h, IntPtr hdr, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutReset(IntPtr h);
  [DllImport("winmm.dll")] static extern uint waveOutClose(IntPtr h);

  static IntPtr dev = IntPtr.Zero, hdr = IntPtr.Zero, data = IntPtr.Zero;
  static string err = "";
  public static string Error { get { return err; } }

  /** The playback device and the samples of the WAV; "" when both are there. */
  static string Find(string name, string path, out int found, out byte[] f, out int rate, out int start, out int len) {
    f = null; rate = 0; start = -1; len = 0; found = -1;
    uint n = waveOutGetNumDevs(); var names = new List<string>();
    for (uint i = 0; i < n; i++) {
      var c = new WAVEOUTCAPS(); waveOutGetDevCaps((UIntPtr)i, ref c, (uint)Marshal.SizeOf(typeof(WAVEOUTCAPS)));
      names.Add(c.szPname);
      // winmm cuts names at 31 characters: either may hold the other
      if (found < 0 && (c.szPname.IndexOf(name, StringComparison.OrdinalIgnoreCase) >= 0 || name.IndexOf(c.szPname, StringComparison.OrdinalIgnoreCase) >= 0)) found = (int)i;
    }
    if (found < 0) return "no playback device named like '" + name + "' (have: " + string.Join(", ", names) + ")";
    f = File.ReadAllBytes(path);
    if (f.Length < 28 || f[0] != 'R' || f[1] != 'I' || f[2] != 'F' || f[3] != 'F' || f[8] != 'W' || f[9] != 'A' || f[10] != 'V' || f[11] != 'E') return "not a WAV file";
    rate = BitConverter.ToInt32(f, 24); int at = 12;
    while (at + 8 <= f.Length) { int sz = BitConverter.ToInt32(f, at + 4); if (f[at] == 'd' && f[at + 1] == 'a' && f[at + 2] == 't' && f[at + 3] == 'a') { start = at + 8; len = Math.Min(sz, f.Length - start); break; } if (sz < 0) break; at += 8 + sz; }
    if (start < 0 || rate <= 0 || len < 2) return "not a WAV file";
    return "";
  }
  public static string Check(string name, string path) {
    int found, rate, start, len; byte[] f;
    string why = Find(name, path, out found, out f, out rate, out start, out len);
    if (why != "") return why;
    // opened as Start will open it, and closed again with nothing written
    var fmt = new WAVEFORMATEX { wFormatTag = 1, nChannels = 1, nSamplesPerSec = (uint)rate, wBitsPerSample = 16, nBlockAlign = 2, nAvgBytesPerSec = (uint)rate * 2, cbSize = 0 };
    IntPtr h; uint r = waveOutOpen(out h, (uint)found, ref fmt, IntPtr.Zero, IntPtr.Zero, 0);
    if (r != 0) return "the playback device did not open (waveOutOpen " + r + ")";
    waveOutClose(h);
    return "";
  }
  /** Play a mono 16-bit WAV on the playback device whose name contains `name`; "" when it started. */
  public static string Start(string name, string path) {
    Stop();
    int found, rate, start, len; byte[] f;
    string why = Find(name, path, out found, out f, out rate, out start, out len);
    if (why != "") { err = why; return err; }
    var fmt = new WAVEFORMATEX { wFormatTag = 1, nChannels = 1, nSamplesPerSec = (uint)rate, wBitsPerSample = 16, nBlockAlign = 2, nAvgBytesPerSec = (uint)rate * 2, cbSize = 0 };
    uint r = waveOutOpen(out dev, (uint)found, ref fmt, IntPtr.Zero, IntPtr.Zero, 0);
    if (r != 0) { dev = IntPtr.Zero; err = "waveOutOpen failed: " + r; return err; }
    data = Marshal.AllocHGlobal(len); Marshal.Copy(f, start, data, len);
    var w = new WAVEHDR { lpData = data, dwBufferLength = (uint)len };
    int hs = Marshal.SizeOf(typeof(WAVEHDR));
    hdr = Marshal.AllocHGlobal(hs); Marshal.StructureToPtr(w, hdr, false);
    waveOutPrepareHeader(dev, hdr, (uint)hs);
    r = waveOutWrite(dev, hdr, (uint)hs);
    if (r != 0) { err = "waveOutWrite failed: " + r; Stop(); return err; }
    err = "";
    return "";
  }
  /** Still playing: the header is not marked done (WHDR_DONE). */
  public static bool Playing() {
    if (dev == IntPtr.Zero || hdr == IntPtr.Zero) return false;
    return (Marshal.ReadInt32(hdr, (int)Marshal.OffsetOf(typeof(WAVEHDR), "dwFlags")) & 1) == 0;
  }
  public static void Stop() {
    if (dev != IntPtr.Zero) {
      waveOutReset(dev);
      if (hdr != IntPtr.Zero) waveOutUnprepareHeader(dev, hdr, (uint)Marshal.SizeOf(typeof(WAVEHDR)));
      waveOutClose(dev); dev = IntPtr.Zero;
    }
    if (hdr != IntPtr.Zero) { Marshal.FreeHGlobal(hdr); hdr = IntPtr.Zero; }
    if (data != IntPtr.Zero) { Marshal.FreeHGlobal(data); data = IntPtr.Zero; }
  }
}
"@

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public class W1Win { public delegate bool P(IntPtr h, IntPtr l);
[DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
[DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }
"@

$Ids = @{
  enable = 'MainWindow.centralWidget.lower_panel_widget.autoButton'
  hold   = 'MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.cbHoldTxFreq'
  first  = 'MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.txFirstCheckBox'
  txdf   = 'MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.TxFreqSpinBox'
  halt   = 'MainWindow.centralWidget.lower_panel_widget.stopTxButton'
  tune   = 'MainWindow.centralWidget.lower_panel_widget.tuneButton'
}

function Find-Control([string]$automationId) {
  $p = Get-Process wsjtx -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $p) { return $null }
  $pc = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
  $ac = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, $automationId)
  foreach ($w in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $pc)) {
    $b = $w.FindFirst([Windows.Automation.TreeScope]::Descendants, $ac)
    if ($b) { return @{ el = $b; pid = $p.Id } }
  }
  return $null
}

# "Tx even/1st": ticked, WSJT-X transmits in the periods starting at :00 and :30.
function Set-TxFirst([bool]$on) {
  $c = Find-Control $Ids.first
  if (-not $c) { return 'no WSJT-X window' }
  $t = $c.el.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
  if (($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) -eq $on) { return 'already so' }
  [W1Focus]::Keep($c.pid); $t.Toggle()
  if (($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) -ne $on) { return 'did not change' }
  return 'set'
}

function Invoke-EnableTx {
  $c = Find-Control $Ids.enable
  if (-not $c) { return 'no WSJT-X window' }
  $t = $c.el.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
  if ($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { return 'already on' }
  [W1Focus]::Keep($c.pid); $c.el.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
  return 'pressed'
}

# WSJT-X's main windows, by their title: the Halt asks for no process list (one that fails or hangs would leave the
# radio transmitting). A list that cannot be made is an error, never "no window".
function Get-WsjtxWindows {
  $found = New-Object System.Collections.ArrayList
  $ok = [W1Win]::EnumWindows({ param($h, $l) $sb = New-Object Text.StringBuilder 256; [void][W1Win]::GetWindowText($h, $sb, 256)
    if ($sb.ToString() -cmatch '^WSJT-X\s+v') { [void]$found.Add($h) }
    $true }, [IntPtr]::Zero)
  if (-not $ok) { throw 'could not list the windows' }
  return ,$found
}

function Find-In($window, [string]$automationId) {
  $ac = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, $automationId)
  return $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $ac)
}

# Halt Tx (WSJT-X's stopTxButton): Enable Tx off, Tune off, the CQ dropped. Pressed when the app loses the server.
# Every main window is tried; Enable Tx is read back, and a failure is thrown after the others had their press.
function Invoke-HaltTx {
  $failed = $null; $pressed = $false
  foreach ($h in (Get-WsjtxWindows)) {
    try {
      $w = [Windows.Automation.AutomationElement]::FromHandle($h)
      $halt = Find-In $w $Ids.halt
      if (-not $halt) { continue }
      $enable = Find-In $w $Ids.enable
      $q = [uint32]0; [void][W1Win]::GetWindowThreadProcessId($h, [ref]$q)
      [W1Focus]::Keep([int]$q); $halt.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
      if (-not $enable) { throw 'Halt Tx pressed, but Enable Tx could not be read back' }
      $t = $enable.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
      for ($i = 0; $i -lt 30 -and $t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On; $i++) { Start-Sleep -Milliseconds 50 }
      if ($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { throw 'Enable Tx is still on after Halt Tx' }
      $tune = Find-In $w $Ids.tune
      if ($tune) {
        $u = $tune.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        for ($i = 0; $i -lt 30 -and $u.Current.ToggleState -eq [Windows.Automation.ToggleState]::On; $i++) { Start-Sleep -Milliseconds 50 }
        if ($u.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { throw 'Tune is still on after Halt Tx' }
      }
      $pressed = $true
    } catch { if (-not $failed) { $failed = $_.Exception.Message } }
  }
  if ($failed) { throw $failed }
  if ($pressed) { return 'pressed' }
  return 'no WSJT-X window'
}

function Get-Hold([bool]$tick) {
  $c = Find-Control $Ids.hold
  if (-not $c) { return $null }
  $t = $c.el.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
  if ($tick -and $t.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) {
    [W1Focus]::Keep($c.pid); $c.el.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep -Milliseconds 200
  }
  return ($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On)
}

function Set-TxDf([int]$hz) {
  if ($hz -lt 200 -or $hz -gt 3000) { return 'out of range' }
  $c = Find-Control $Ids.txdf
  if (-not $c) { return 'no WSJT-X window' }
  [W1Focus]::Keep($c.pid); $c.el.GetCurrentPattern([Windows.Automation.RangeValuePattern]::Pattern).SetValue($hz)
  return 'set'
}

function Close-Wsjtx([int]$waitMs) {
  $ps = @(Get-Process wsjtx -ErrorAction SilentlyContinue)
  if (-not $ps.Count) { return 'not running' }
  foreach ($p in $ps) {
    $id = $p.Id
    [W1Win]::EnumWindows({ param($h, $l) $q = 0; [void][W1Win]::GetWindowThreadProcessId($h, [ref]$q)
      if ($q -eq $id) { $sb = New-Object Text.StringBuilder 256; [void][W1Win]::GetWindowText($h, $sb, 256)
        if ($sb.ToString() -match '^WSJT-X\s+v') { [void][W1Win]::PostMessage($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) } }
      $true }, [IntPtr]::Zero) | Out-Null
  }
  foreach ($p in $ps) { [void]$p.WaitForExit($waitMs) }
  $left = @(Get-Process wsjtx -ErrorAction SilentlyContinue)
  if ($left.Count) { $left | Stop-Process -Force; return 'killed after waiting' }
  return 'closed'
}

function Get-Devices {
  $serial = @()
  foreach ($d in @(Get-CimInstance Win32_PnPEntity -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '\((COM\d+)\)' })) {
    $null = $d.Name -match '\((COM\d+)\)'; $com = $Matches[1]
    $vid = $null; $pid2 = $null
    if ($d.PNPDeviceID -match 'VID_([0-9A-F]{4})') { $vid = $Matches[1] }
    if ($d.PNPDeviceID -match 'PID_([0-9A-F]{4})') { $pid2 = $Matches[1] }
    $serial += @{ path = $com; name = $d.Name; vid = $vid; pid = $pid2 }
  }
  return @{ serial = $serial; playback = @([W1Vol]::Names(0)); capture = @([W1Vol]::Names(1)) }
}

function Test-Radio([string]$port, [string]$capture) {
  if ([IO.Ports.SerialPort]::GetPortNames() -notcontains $port) { return $false }
  if (-not $capture) { return $true }
  return (@([W1Vol]::Names(1)) -contains $capture)
}

# ── NanoVNA (same steps as legacy/w1giv-vna.ps1) ─────────────────────────────────────────────────────────────
$script:sp = $null; $script:buf = ''; $script:homeSweep = $null
function Find-NanoVna {
  $d = Get-CimInstance Win32_PnPEntity -ErrorAction SilentlyContinue | Where-Object { $_.PNPDeviceID -match 'VID_0483&PID_5740' -and $_.Name -match '\((COM\d+)\)' } | Select-Object -First 1
  if ($d -and $d.Name -match '\((COM\d+)\)') { return $Matches[1] }
  return $null
}
function Read-Until([string]$term, [int]$ms) {
  $deadline = [DateTime]::Now.AddMilliseconds($ms)
  while (($i = $script:buf.IndexOf($term)) -lt 0) {
    if ([DateTime]::Now -gt $deadline) { throw "no answer within $([math]::Round($ms / 1000)) s" }
    if ($script:sp.BytesToRead -gt 0) { $script:buf += $script:sp.ReadExisting() } else { Start-Sleep -Milliseconds 5 }
  }
  $out = $script:buf.Substring(0, $i); $script:buf = $script:buf.Substring($i + $term.Length)
  return $out
}
function Clear-Input { $script:sp.DiscardInBuffer(); $script:buf = '' }
function Invoke-Vna([string]$cmd, [int]$ms) { Clear-Input; $script:sp.Write("$cmd`r"); return Read-Until 'ch>' $ms }
function Open-Vna([string]$com) {
  $p = New-Object System.IO.Ports.SerialPort $com, 115200, 'None', 8, 'One'
  $p.Encoding = [System.Text.Encoding]::ASCII; $p.ReadTimeout = 50; $p.WriteTimeout = 3000; $p.DtrEnable = $true; $p.RtsEnable = $true
  $p.ReadBufferSize = 1048576
  try { $p.Open() } catch {
    $why = if ($_.Exception.InnerException) { $_.Exception.InnerException.Message } else { $_.Exception.Message }
    throw "can't open $com ($why). Is NanoVNA-Saver or another program using it?"
  }
  $script:sp = $p; $script:buf = ''
  $ok = $false
  for ($k = 0; $k -lt 3 -and -not $ok; $k++) { Clear-Input; $p.Write("`r"); try { [void](Read-Until 'ch>' 1500); $ok = $true } catch { } }
  if (-not $ok) { Close-Vna; throw "$com opened, but the NanoVNA shell did not answer" }
  Start-Sleep -Milliseconds 150
  try { $s = (Invoke-Vna 'sweep' 5000) -split "`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^\d' } | Select-Object -First 1; $script:homeSweep = $s } catch { $script:homeSweep = $null }
}
function Close-Vna {
  if (-not $script:sp) { return }
  try { if ($script:sp.IsOpen) { if ($script:homeSweep) { [void](Invoke-Vna "sweep $($script:homeSweep)" 5000) }; [void](Invoke-Vna 'resume' 5000) } } catch { }
  try { $script:sp.Close() } catch { }
  $script:sp = $null; $script:homeSweep = $null
}
function Invoke-VnaJob($commands) {
  $com = Find-NanoVna
  if (-not $script:sp -or -not $script:sp.IsOpen) { if (-not $com) { throw 'the NanoVNA was unplugged' }; Open-Vna $com }
  $outs = @()
  try { foreach ($c in @($commands)) { $outs += (Invoke-Vna ([string]$c.cmd) ([int]$c.timeoutMs)) } }
  catch { Close-Vna; throw }
  return ,$outs
}

# ── CI-V bus (the station app's civ.ts does the framing; this only moves bytes) ──────────────────────────────────
$script:SerialPorts = @{}
function Close-Serial([string]$port) {
  $p = $script:SerialPorts[$port]
  if ($p) { try { $p.Close(); $p.Dispose() } catch { } }
  $script:SerialPorts.Remove($port)
}
function Invoke-SerialXfer([string]$port, [int]$baud, [string]$data, [int]$waitMs, [string]$until) {
  $p = $script:SerialPorts[$port]
  if ($p -and (-not $p.IsOpen -or $p.BaudRate -ne $baud)) { Close-Serial $port; $p = $null }
  if (-not $p) {
    $p = New-Object System.IO.Ports.SerialPort $port, $baud, 'None', 8, 'One'
    $p.Handshake = 'None'; $p.ReadTimeout = 50; $p.WriteTimeout = 3000
    # the CT-17 draws nothing from these, but some CI-V cables power their level shifter from them
    $p.DtrEnable = $true; $p.RtsEnable = $true
    $p.Open()
    $script:SerialPorts[$port] = $p
  }
  try {
    $p.DiscardInBuffer()
    $out = New-Object byte[] ($data.Length / 2)
    for ($i = 0; $i -lt $out.Length; $i++) { $out[$i] = [Convert]::ToByte($data.Substring(2 * $i, 2), 16) }
    $p.Write($out, 0, $out.Length)
    $sb = New-Object System.Text.StringBuilder
    $done = '^(?:..)*?' + $until.ToLower() + '(?:..)*?fd'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $waitMs) {
      $n = $p.BytesToRead
      if ($n -gt 0) {
        $buf = New-Object byte[] $n
        $got = $p.Read($buf, 0, $n)
        for ($i = 0; $i -lt $got; $i++) { [void]$sb.Append($buf[$i].ToString('x2')) }
        if ($sb.ToString() -match $done) { break }
      } else { Start-Sleep -Milliseconds 5 }
    }
    return $sb.ToString()
  } catch { Close-Serial $port; throw }
}

# Sleep and logoff. A hidden window on a thread of its own hears the system's notices, and the same thread holds off
# sleep (the execution state belongs to the thread that set it). Going to sleep or logging off: 'T 0' to rigctld.
Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @"
using System; using System.Net.Sockets; using System.Text; using System.Threading; using System.Windows.Forms;
using System.Runtime.InteropServices;
public class W1Power : NativeWindow {
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("kernel32.dll")] static extern uint SetThreadExecutionState(uint flags);
  [DllImport("kernel32.dll")] static extern bool SetProcessShutdownParameters(uint level, uint flags);
  static int port = 4532; static string host = "127.0.0.1"; static IntPtr window = IntPtr.Zero; static ManualResetEvent ready = new ManualResetEvent(false);
  static void Unkey() {
    try {
      using (var c = new TcpClient()) {
        if (!c.ConnectAsync(host, port).Wait(1000)) return;
        var s = c.GetStream(); s.ReadTimeout = 1000; s.WriteTimeout = 1000;
        var t = Encoding.ASCII.GetBytes("T 0\n"); s.Write(t, 0, t.Length); s.Read(new byte[64], 0, 64);
      }
    } catch { }
  }
  protected override void WndProc(ref Message m) {
    if (m.Msg == 0x8000) { port = (int)m.LParam; SetThreadExecutionState(m.WParam != IntPtr.Zero ? 0x80000001u : 0x80000000u); return; }
    if (m.Msg == 0x11) { m.Result = (IntPtr)1; return; }
    if (m.Msg == 0x16 && m.WParam != IntPtr.Zero) { Unkey(); return; }
    if (m.Msg == 0x218 && (int)m.WParam == 4) { Unkey(); m.Result = (IntPtr)1; return; }
    base.WndProc(ref m);
  }
  public static void Set(bool on, int rigPort, string rigHost) {
    if (!String.IsNullOrEmpty(rigHost)) host = rigHost;
    if (window == IntPtr.Zero) {
      var thread = new Thread(() => {
        var w = new W1Power(); w.CreateHandle(new CreateParams()); window = w.Handle;
        SetProcessShutdownParameters(0x3FF, 0); ready.Set(); Application.Run();
      });
      thread.IsBackground = true; thread.SetApartmentState(ApartmentState.STA); thread.Start(); ready.WaitOne(5000);
    }
    PostMessage(window, 0x8000, (IntPtr)(on ? 1 : 0), (IntPtr)rigPort);
  }
}
"@

function Invoke-Command1($cmd, $a) {
  switch ($cmd) {
    'ping' { return 'pong' }
    'power' { [W1Power]::Set([bool]$a.on, [int]$a.port, [string]$a.host); return $true }
    'devices' { return (Get-Devices) }
    'processes' { return @(Get-CimInstance Win32_Process -Filter ("Name='{0}'" -f ([string]$a.name -replace "'", '')) -ErrorAction Stop | ForEach-Object { @{ pid = $_.ProcessId; cmd = $_.CommandLine } }) }
    'radio.present' { return (Test-Radio ([string]$a.port) ([string]$a.capture)) }
    'volume.get' { return [W1Vol]::Get([string]$a.device) }
    'volume.set' { return [W1Vol]::Set([string]$a.device, [float]$a.value) }
    'uia.enableTx' { return (Invoke-EnableTx) }
    'uia.txFirst' { return (Set-TxFirst ([bool]$a.on)) }
    'uia.haltTx' { return (Invoke-HaltTx) }
    'uia.hold' { return (Get-Hold ([bool]$a.tick)) }
    'uia.txdf' { return (Set-TxDf ([int]$a.hz)) }
    'wsjtx.close' { return (Close-Wsjtx ([int]$(if ($a.waitMs) { $a.waitMs } else { 20000 }))) }
    'noise.start' { return [W1Noise]::Start([string]$a.device) }
    'noise.drain' { return @{ blocks = [W1Noise]::Drain(); device = [W1Noise]::DeviceName; error = [W1Noise]::Error; idle = [W1Noise]::Idle } }
    'noise.stop' { [W1Noise]::Stop(); return $true }
    'noise.pcm' { return @{ pcm = [W1Noise]::Pcm(); rate = 12000 } }
    'play.check' { return [W1Play]::Check([string]$a.device, [string]$a.path) }
    'play.start' { return [W1Play]::Start([string]$a.device, [string]$a.path) }
    'play.state' { return @{ playing = [W1Play]::Playing(); error = [W1Play]::Error } }
    'play.stop' { [W1Play]::Stop(); return $true }
    'vna.find' { return (Find-NanoVna) }
    'vna.run' { return (Invoke-VnaJob $a.commands) }
    'vna.close' { Close-Vna; return $true }
    'serial.xfer' { return (Invoke-SerialXfer ([string]$a.port) ([int]$a.baud) ([string]$a.data) ([int]$a.waitMs) ([string]$a.until)) }
    'serial.close' { Close-Serial ([string]$a.port); return $true }
    default { throw "unknown command $cmd" }
  }
}

if ($SelfTest) {
  $d = Get-Devices
  [Console]::Out.WriteLine((ConvertTo-Json -Compress -Depth 6 -InputObject @{ ok = $true; serial = @($d.serial).Count; playback = @($d.playback).Count; capture = @($d.capture).Count }))
  exit 0
}

while ($true) {
  $line = [Console]::In.ReadLine()
  if ($null -eq $line) { break }
  if (-not $line.Trim()) { continue }
  $id = $null
  try {
    $m = ConvertFrom-Json $line
    $id = $m.id
    $r = Invoke-Command1 ([string]$m.cmd) $m.args
    $out = @{ id = $id; ok = $true; result = $r }
  } catch {
    $out = @{ id = $id; ok = $false; error = $_.Exception.Message }
  }
  [Console]::Out.WriteLine((ConvertTo-Json -Compress -Depth 8 -InputObject $out))
  [Console]::Out.Flush()
}
