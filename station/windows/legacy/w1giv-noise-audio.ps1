# w1giv noise audio helper, for the Windows computer running WSJT-X. It listens to the radio's receive audio (the same
# USB audio device WSJT-X listens to; Windows lets both share it) and every second posts, for each 50 ms, the median
# power of the spectrum between 300 and 2700 Hz, the RMS and the peak, all in dB of full scale, to the w1giv server
# (src/features/noiseaudio.ts). It never plays or changes anything: receive only.
#   powershell -WindowStyle Hidden -File w1giv-noise-audio.ps1 -Server https://<w1giv host> [-Device 'USB Audio CODEC']
# A scheduled task under "conhost.exe --headless", started by w1giv-radio-watch.ps1 like w1giv-tx-audio.ps1.
param([Parameter(Mandatory = $true)][string]$Server, [string]$Device = 'USB Audio CODEC')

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

function Log-Line([string]$m) { "$(Get-Date -Format s) $m" | Add-Content (Join-Path $PSScriptRoot 'w1giv-noise-audio.log') }
$headers = @{ 'X-W1GIV' = '1' }
$started = $false; $nextStart = [DateTime]::MinValue; $wait = 1000; $lastMsg = ''
while ($true) {
  # (re)open the device: at start, after an error, and when no audio has come for 10 s (unplugged, radio off)
  if ((-not $started -or [W1Noise]::Idle -gt 10000) -and [DateTime]::Now -ge $nextStart) {
    $e = [W1Noise]::Start($Device); $started = ($e -eq ''); $nextStart = [DateTime]::Now.AddSeconds(30)
    $m = $(if ($started) { "listening to $([W1Noise]::DeviceName)" } else { "could not listen: $e" })
    if ($m -ne $lastMsg) { Log-Line $m; $lastMsg = $m }
  }
  $sent = [long]([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
  $dev = ([W1Noise]::DeviceName -replace '[\\"]', '')
  $er = ([W1Noise]::Error -replace '[\\"]', '')
  $body = '{"sent":' + $sent + ',"device":"' + $dev + '","error":"' + $er + '","blocks":[' + [W1Noise]::Drain() + ']}'
  try {
    $r = Invoke-RestMethod -Method Post -Uri "$Server/api/noise/audio" -Headers $headers -ContentType 'application/json' -Body $body -TimeoutSec 5
    if ($r.pollMs) { $wait = [int]$r.pollMs }
  } catch { $wait = 5000 }
  Start-Sleep -Milliseconds $wait
}
