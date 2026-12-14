# w1giv TX audio helper, for the Windows computer running WSJT-X. Every second while WSJT-X may transmit (every 5 s
# otherwise) it tells the w1giv server the Windows playback level of the radio's USB audio device and sets the level
# the server answers with. The server decides from the radio's ALC and forward power (src/features/txaudio.ts), so
# FT8 drive stays clean without anyone moving a slider.
#   powershell -WindowStyle Hidden -File w1giv-tx-audio.ps1 -Server https://<w1giv host> [-Device 'Speakers (USB Audio CODEC )']
# A scheduled task under "conhost.exe --headless", started by w1giv-radio-watch.ps1 when the radio connects. It only ever changes that one device's volume. With -RestartTask it also watches
# rigctld on -RigPort and restarts it (and WSJT-X, through that task) when it stops answering.
param([Parameter(Mandatory = $true)][string]$Server, [string]$Device = 'USB Audio CODEC', [int]$RigPort = 4532, [string]$RestartTask = '', [string]$RigTask = 'w1giv rigctld')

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
}
"@

# rigctld health: it has been seen alive but refusing every connection (WSJT-X then shows rig control errors). Every
# 30 s ask it for the frequency; after two failures in a row stop it (its .cmd loop starts it again) and restart
# WSJT-X so it reconnects. Each recovery goes to w1giv-rigctld-exits.log.
# 'ok': rigctld answered with the frequency. 'radio': rigctld took the connection but the radio did not answer (off,
# rebooting, USB unplugged): restarting rigctld cannot help, so we wait. 'dead': no connection at all (rigctld hung or gone).
function Test-Rigctld {
  $c = New-Object Net.Sockets.TcpClient
  try {
    $t = $c.ConnectAsync('127.0.0.1', $RigPort)
    if (-not $t.Wait(3000) -or -not $c.Connected) { return 'dead' }
  } catch { $c.Close(); return 'dead' }
  try {
    $s = $c.GetStream(); $s.ReadTimeout = 8000; $w = New-Object IO.StreamWriter($s); $w.AutoFlush = $true; $w.Write("f`n")
    $line = (New-Object IO.StreamReader($s)).ReadLine()
    if ($line -match '^\d+$') { return 'ok' } else { return 'radio' }
  } catch { return 'radio' } finally { $c.Close() }
}
# The radio's clock (the IC-7100 loses it when its backup battery runs down; it read 2000-02-18 on 2026-12-09): once
# an hour, and when the radio answers again, read it through rigctld and set it to this PC's local time and UTC
# offset when it is more than 2 minutes off. The radio keeps whole minutes only.
function Sync-RadioClock {
  $c = New-Object Net.Sockets.TcpClient
  try {
    $t = $c.ConnectAsync('127.0.0.1', $RigPort); if (-not $t.Wait(3000) -or -not $c.Connected) { return }
    $s = $c.GetStream(); $s.ReadTimeout = 8000; $w = New-Object IO.StreamWriter($s); $w.AutoFlush = $true; $r = New-Object IO.StreamReader($s)
    $w.Write("+\get_clock`n")
    $txt = ''; for ($i = 0; $i -lt 4; $i++) { $l = $r.ReadLine(); if ($null -eq $l) { break }; $txt += "$l`n"; if ($l -like 'RPRT*') { break } }
    if ($txt -notmatch '(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})') { return }
    $radio = [DateTime]::ParseExact($Matches[1], 'yyyy-MM-ddTHH:mm:ss', $null)
    if ([math]::Abs(([DateTime]::Now - $radio).TotalSeconds) -lt 120) { return }
    $off = [TimeZoneInfo]::Local.GetUtcOffset([DateTime]::Now)
    $z = '{0}{1:00}' -f ($(if ($off.TotalMinutes -lt 0) { '-' } else { '+' })), [math]::Abs($off.Hours)
    $now = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ss') + $z
    $w.Write("+\set_clock $now`n"); for ($i = 0; $i -lt 3; $i++) { $l = $r.ReadLine(); if ($null -eq $l -or $l -like 'RPRT*') { break } }
    Write-RigLog "radio clock was $($Matches[1]): set to $now"
  } catch { } finally { $c.Close() }
}
function Write-RigLog([string]$m) { "$(Get-Date -Format s) $m" | Add-Content (Join-Path $PSScriptRoot 'w1giv-rigctld-exits.log') }
function Restart-Wsjtx([string]$why) {
  if (-not $RestartTask -or ([DateTime]::Now - $script:lastWsjtx).TotalSeconds -lt 120) { return }
  Write-RigLog "restarting WSJT-X: $why"; $script:lastWsjtx = [DateTime]::Now
  Start-ScheduledTask -TaskName $RestartTask -ErrorAction SilentlyContinue
}
# "Restart radio" from the site (the radio dropped): rigctld fresh, a CAT power-on (harmless when the radio is on;
# wakes an Icom that is off but still on USB), then WSJT-X fresh. Runs at once, past the watchdog's limits.
function Restart-RadioLink {
  Write-RigLog 'restart asked from the site: rigctld, power on, WSJT-X'
  Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
  Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" | ? CommandLine -like '*rigctld*' | % { Stop-Process -Id $_.ProcessId -Force }
  Stop-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue; Start-Sleep 1
  Start-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue; Start-Sleep 5
  try {
    $c = New-Object Net.Sockets.TcpClient('127.0.0.1', $RigPort); $st = $c.GetStream(); $st.ReadTimeout = 10000
    $w = New-Object IO.StreamWriter($st); $w.AutoFlush = $true; $w.Write("\set_powerstat 1`n")
    $ans = (New-Object IO.StreamReader($st)).ReadLine(); $c.Close(); Write-RigLog "power on: $ans"
  } catch { Write-RigLog "power on: no answer" }
  Start-Sleep 3
  $script:lastWsjtx = [DateTime]::MinValue; Restart-Wsjtx 'restart asked from the site'
  $script:rigBad = 0; $script:radioDown = $false; $script:needWsjtx = $false; $script:rigBackoff = 30
  $script:nextRig = [DateTime]::Now.AddSeconds(40)
}
$lastWsjtx = [DateTime]::MinValue; $rigBad = 0; $radioDown = $false; $needWsjtx = $false; $rigBackoff = 30

# Every UI Automation call that changes WSJT-X (a press, or setting the Tx frequency box, by any pattern) makes it take
# the foreground about 20 ms later, so a click on the site pulled WSJT-X in front of the browser (tested on the PC
# 2026-12-14; finding or reading a control does not, and the helper may not lock the foreground). [W1Focus]::Keep(pid)
# before such a call: a background thread checks every millisecond for 2 s and, each time WSJT-X takes the foreground
# from another window, gives it back. Polled at 20 ms it still flashed on screen; at 1 ms WSJT-X is in front for 1 to 2
# ms, under one screen refresh. It never waits on the press, and does nothing when WSJT-X already had the foreground.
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

# Call CQ from the site while Enable Tx is off: press WSJT-X's Enable Tx button through UI Automation (WSJT-X's UDP
# interface has no message for it). Only ever turns it on, and only when the server asks right after a Call CQ.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
function Enable-WsjtxTx {
  try {
    $p = Get-Process wsjtx -ErrorAction Stop | Select-Object -First 1
    $root = [Windows.Automation.AutomationElement]::RootElement
    $pc = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
    $ac = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'MainWindow.centralWidget.lower_panel_widget.autoButton')
    foreach ($w in $root.FindAll([Windows.Automation.TreeScope]::Children, $pc)) {
      $b = $w.FindFirst([Windows.Automation.TreeScope]::Descendants, $ac)
      if ($b) {
        # Invoke is a real press (WSJT-X's click handler arms transmit); Toggle only ticks the box and leaves Tx off
        $t = $b.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if ($t.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { [W1Focus]::Keep($p.Id); $b.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }
        return
      }
    }
  } catch { }
}
# Call CQ from the site on a clear spot: set WSJT-X's Tx frequency box (audio Hz). Its UDP interface cannot.
function Set-WsjtxTxDf([int]$hz) {
  try {
    if ($hz -lt 200 -or $hz -gt 3000) { return }
    $p = Get-Process wsjtx -ErrorAction Stop | Select-Object -First 1
    $pc = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
    $ac = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.TxFreqSpinBox')
    foreach ($w in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $pc)) {
      $b = $w.FindFirst([Windows.Automation.TreeScope]::Descendants, $ac)
      if ($b) { [W1Focus]::Keep($p.Id); $b.GetCurrentPattern([Windows.Automation.RangeValuePattern]::Pattern).SetValue($hz); return }
    }
  } catch { }
}
# WSJT-X's Hold Tx Freq box, so that answering a station leaves our signal on its own spot. True, False, or null when
# WSJT-X is not there. -Tick presses it when it is off: a real press, because WSJT-X forgets a mere toggle on a mode change.
function Get-WsjtxHold([switch]$Tick) {
  try {
    $p = Get-Process wsjtx -ErrorAction Stop | Select-Object -First 1
    $pc = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
    $ac = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.cbHoldTxFreq')
    foreach ($w in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $pc)) {
      $b = $w.FindFirst([Windows.Automation.TreeScope]::Descendants, $ac)
      if ($b) {
        $t = $b.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if ($Tick -and $t.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { [W1Focus]::Keep($p.Id); $b.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep -Milliseconds 200 }
        return ($t.Current.ToggleState -eq [Windows.Automation.ToggleState]::On)
      }
    }
  } catch { }
  return $null
}
$hold = $null; $nextHold = [DateTime]::MinValue
$nextRig = [DateTime]::Now.AddSeconds(30)
$nextClock = [DateTime]::MinValue

$headers = @{ 'X-W1GIV' = '1' }
$wait = 5000
while ($true) {
  # rigctld supervision, every 30 s. Only a missing or unreachable rigctld is restarted (twice in a row); a radio that
  # stops answering is waited out, and when it answers again WSJT-X is restarted once to clear its rig error dialogs.
  if ($RestartTask -and [DateTime]::Now -ge $nextRig) {
    $nextRig = [DateTime]::Now.AddSeconds(30)
    $state = if (Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue) { Test-Rigctld } else { 'gone' }
    if ($state -eq 'ok') {
      $rigBad = 0; $rigBackoff = 30
      if ($radioDown) { Write-RigLog 'radio answering again' }
      if ($radioDown -or $needWsjtx) { Restart-Wsjtx 'rig back' }
      if ($radioDown -or [DateTime]::Now -ge $nextClock) { $nextClock = [DateTime]::Now.AddHours(1); Sync-RadioClock }
      $radioDown = $false; $needWsjtx = $false
    } elseif ($state -eq 'radio') {
      $rigBad = 0
      if (-not $radioDown) { Write-RigLog 'radio not answering (off or unplugged?): waiting, nothing restarted' }
      $radioDown = $true
    } else {
      $rigBad++
      if ($rigBad -ge 2) {
        Write-RigLog "rigctld $state`: restarting it"
        Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
        Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" | ? CommandLine -like '*rigctld*' | % { Stop-Process -Id $_.ProcessId -Force }
        Stop-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue; Start-Sleep 1
        Start-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue
        # a rigctld that keeps failing waits longer each time (30 s doubling to 10 min) instead of a restart storm
        $rigBad = 0; $needWsjtx = $true; $nextRig = [DateTime]::Now.AddSeconds($rigBackoff); $rigBackoff = [math]::Min($rigBackoff * 2, 600)
      }
    }
  }
  try {
    $vol = [W1Vol]::Get($Device)
    if ($vol -ge 0) {
      if ([DateTime]::Now -ge $nextHold) { $nextHold = [DateTime]::Now.AddSeconds(5); $hold = Get-WsjtxHold }
      $r = Invoke-RestMethod -Method Post -Uri "$Server/api/wsjtx/audio" -Headers $headers -ContentType 'application/json' -Body (@{ volume = [math]::Round($vol, 3); hold = $hold } | ConvertTo-Json) -TimeoutSec 5
      if ($null -ne $r.volume) { [void][W1Vol]::Set($Device, [float]$r.volume) }
      if ($r.pollMs) { $wait = [int]$r.pollMs }
      if ($r.tickHold) { $hold = Get-WsjtxHold -Tick }
      if ($r.txDf) { Set-WsjtxTxDf ([int]$r.txDf) }
      if ($r.enableTx) { Enable-WsjtxTx }
      if ($r.restartRig -and $RestartTask) { Restart-RadioLink }
      if ($r.restartWsjtx) { Restart-Wsjtx 'keyed with 0 W out: no audio reaching the radio' }
    } else { $wait = 30000 }
  } catch { $wait = 10000 }
  Start-Sleep -Milliseconds $wait
}
