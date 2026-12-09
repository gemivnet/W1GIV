# w1giv TX audio helper, for the Windows computer running WSJT-X. Every second while WSJT-X may transmit (every 5 s
# otherwise) it tells the w1giv server the Windows playback level of the radio's USB audio device and sets the level
# the server answers with. The server decides from the radio's ALC and forward power (src/features/txaudio.ts), so
# FT8 drive stays clean without anyone moving a slider.
#   powershell -WindowStyle Hidden -File w1giv-tx-audio.ps1 -Server https://<w1giv host> [-Device 'Speakers (USB Audio CODEC )']
# Run it at logon (a scheduled task). It only ever changes that one device's volume. With -RestartTask it also watches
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
function Test-Rigctld {
  try {
    $c = New-Object Net.Sockets.TcpClient; $t = $c.ConnectAsync('127.0.0.1', $RigPort)
    if (-not $t.Wait(3000)) { $c.Close(); return $false }
    $s = $c.GetStream(); $s.ReadTimeout = 3000; $w = New-Object IO.StreamWriter($s); $w.AutoFlush = $true; $w.Write("f`n")
    $r = New-Object IO.StreamReader($s); $line = $r.ReadLine(); $c.Close()
    return ($line -match '^\d+$')
  } catch { return $false }
}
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
        if ($t.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { $b.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }
        return
      }
    }
  } catch { }
}
$rigFails = 0; $rigGone = $false; $nextRig = [DateTime]::Now.AddSeconds(30)

$headers = @{ 'X-W1GIV' = '1' }
$wait = 5000
while ($true) {
  if ($RestartTask -and [DateTime]::Now -ge $nextRig -and -not (Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue)) {
    # Gone entirely (its window was closed, which ends the restart loop too): start its task, then WSJT-X again
    $nextRig = [DateTime]::Now.AddSeconds(30)
    if ($rigGone) {
      "$(Get-Date -Format s) rigctld not running: started it and restarted WSJT-X" | Add-Content (Join-Path $PSScriptRoot 'w1giv-rigctld-exits.log')
      Start-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue; Start-Sleep 6
      Start-ScheduledTask -TaskName $RestartTask -ErrorAction SilentlyContinue
      $rigGone = $false; $nextRig = [DateTime]::Now.AddSeconds(60)
    } else { $rigGone = $true }
  } elseif ([DateTime]::Now -ge $nextRig -and (Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue)) {
    $rigGone = $false
    $nextRig = [DateTime]::Now.AddSeconds(30)
    if (Test-Rigctld) { $rigFails = 0 } else { $rigFails++ }
    if ($rigFails -ge 2) {
      "$(Get-Date -Format s) rigctld alive but not answering: restarted it and WSJT-X" | Add-Content (Join-Path $PSScriptRoot 'w1giv-rigctld-exits.log')
      Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
      Start-Sleep 6
      if ($RestartTask) { Start-ScheduledTask -TaskName $RestartTask -ErrorAction SilentlyContinue }
      $rigFails = 0; $nextRig = [DateTime]::Now.AddSeconds(60)
    }
  }
  try {
    $vol = [W1Vol]::Get($Device)
    if ($vol -ge 0) {
      $r = Invoke-RestMethod -Method Post -Uri "$Server/api/wsjtx/audio" -Headers $headers -ContentType 'application/json' -Body (@{ volume = [math]::Round($vol, 3) } | ConvertTo-Json) -TimeoutSec 5
      if ($null -ne $r.volume) { [void][W1Vol]::Set($Device, [float]$r.volume) }
      if ($r.pollMs) { $wait = [int]$r.pollMs }
      if ($r.enableTx) { Enable-WsjtxTx }
    } else { $wait = 30000 }
  } catch { $wait = 10000 }
  Start-Sleep -Milliseconds $wait
}
