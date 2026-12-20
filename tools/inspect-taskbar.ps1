#Requires -Version 5.1
# Taskbaar - etapa 0: diagnostico SOMENTE LEITURA da taskbar do Windows 11.
# Nao altera janelas, registro ou arquivos (exceto o relatorio de saida).
param(
    [string]$Out = (Join-Path $PSScriptRoot 'out\inspect.txt')
)

$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$lines = New-Object 'System.Collections.Generic.List[string]'
function Add-Line { param($s) $lines.Add([string]$s) }
function Add-Title { param($s) Add-Line ''; Add-Line ('=== ' + $s + ' ===') }

$cs = @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Automation;

public static class TbInspect {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int c);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int c);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll", EntryPoint="GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtrW(IntPtr h, int i);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int cb);

  static string Cls(IntPtr h) { StringBuilder sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
  static string Txt(IntPtr h) { StringBuilder sb = new StringBuilder(512); GetWindowText(h, sb, 512); return sb.ToString(); }
  static string Trunc(string s, int n) { if (s == null) return ""; return s.Length > n ? s.Substring(0, n) : s; }
  static string RectStr(RECT r) { return "(" + r.L + "," + r.T + ")-(" + r.R + "," + r.B + ") " + (r.R - r.L) + "x" + (r.B - r.T); }
  static string UiaRectStr(System.Windows.Rect rc) {
    if (rc.IsEmpty) return "EMPTY";
    return "(" + (int)Math.Round(rc.X) + "," + (int)Math.Round(rc.Y) + ")-(" + (int)Math.Round(rc.Right) + "," + (int)Math.Round(rc.Bottom) + ") " + (int)Math.Round(rc.Width) + "x" + (int)Math.Round(rc.Height);
  }
  static string Proc(uint pid) { try { using (Process p = Process.GetProcessById((int)pid)) { return p.ProcessName; } } catch { return "<gone>"; } }

  public static List<string> ShellWindows() {
    List<string> res = new List<string>();
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      string cls = Cls(h);
      if (cls.StartsWith("Shell_") || cls == "Progman" || cls == "WorkerW") {
        uint pid = 0; uint tid = GetWindowThreadProcessId(h, out pid);
        RECT r; GetWindowRect(h, out r);
        int cloak = -1; DwmGetWindowAttribute(h, 14, out cloak, 4);
        res.Add("hwnd=0x" + h.ToInt64().ToString("X") + " class=" + cls + " title='" + Txt(h) + "' visible=" + IsWindowVisible(h)
          + " rect=" + RectStr(r) + " dpi=" + GetDpiForWindow(h) + " tid=" + tid + " pid=" + pid + " proc=" + Proc(pid)
          + " style=0x" + GetWindowLongPtrW(h, -16).ToInt64().ToString("X") + " exstyle=0x" + GetWindowLongPtrW(h, -20).ToInt64().ToString("X")
          + " cloaked=" + cloak);
      }
      return true;
    }, IntPtr.Zero);
    return res;
  }

  public static IntPtr FindByClass(string cls) {
    IntPtr found = IntPtr.Zero;
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      if (found == IntPtr.Zero && Cls(h) == cls) found = h;
      return true;
    }, IntPtr.Zero);
    return found;
  }

  static List<string> cl; static int capLeft;
  static void Walk(IntPtr parent, int depth, int maxDepth) {
    if (depth >= maxDepth || capLeft <= 0) return;
    EnumChildWindows(parent, delegate(IntPtr h, IntPtr l) {
      if (GetParent(h) != parent) return true;
      if (capLeft <= 0) return false;
      uint pid = 0; GetWindowThreadProcessId(h, out pid);
      RECT r; GetWindowRect(h, out r);
      cl.Add(new string(' ', depth * 2) + "hwnd=0x" + h.ToInt64().ToString("X") + " class=" + Cls(h) + " visible=" + IsWindowVisible(h) + " rect=" + RectStr(r) + " pid=" + pid + " title='" + Trunc(Txt(h), 40) + "'");
      capLeft--;
      Walk(h, depth + 1, maxDepth);
      return true;
    }, IntPtr.Zero);
  }
  public static List<string> ChildTree(IntPtr root, int maxDepth, int cap) {
    cl = new List<string>(); capLeft = cap; Walk(root, 0, maxDepth); return cl;
  }

  static string Patterns(AutomationElement el) {
    try { List<string> n = new List<string>(); foreach (AutomationPattern p in el.GetSupportedPatterns()) n.Add(p.ProgrammaticName.Replace("PatternIdentifiers.Pattern", "")); return string.Join(",", n.ToArray()); }
    catch { return "ERR"; }
  }
  static string ElLine(AutomationElement el, int depth, bool full) {
    try {
      var c = el.Current;
      string ct = c.ControlType == null ? "?" : c.ControlType.ProgrammaticName.Replace("ControlType.", "");
      string s = new string(' ', depth * 2) + "[" + ct + "] class='" + c.ClassName + "' name='" + Trunc(c.Name, 90) + "' aid='" + c.AutomationId + "' off=" + c.IsOffscreen + " rect=" + UiaRectStr(c.BoundingRectangle) + " pat=[" + Patterns(el) + "]";
      if (full) s += " help='" + Trunc(c.HelpText, 60) + "'";
      return s;
    } catch (Exception e) { return new string(' ', depth * 2) + "ERR " + e.Message; }
  }

  static List<string> outLines; static int nodes; static int cap; static int maxD; static bool fullInfo;
  static void UiaWalk(AutomationElement el, int depth) {
    if (nodes >= cap) return;
    outLines.Add(ElLine(el, depth, fullInfo)); nodes++;
    if (depth >= maxD) return;
    try {
      AutomationElementCollection kids = el.FindAll(TreeScope.Children, Condition.TrueCondition);
      foreach (AutomationElement ch in kids) { UiaWalk(ch, depth + 1); if (nodes >= cap) return; }
    } catch (Exception e) { outLines.Add("ERR children: " + e.Message); }
  }
  public static List<string> UiaDump(IntPtr hwnd, int maxDepth, int maxNodes, bool full) {
    outLines = new List<string>(); nodes = 0; cap = maxNodes; maxD = maxDepth; fullInfo = full;
    AutomationElement root = AutomationElement.FromHandle(hwnd);
    outLines.Add("ROOT " + ElLine(root, 0, full));
    int gi = 0;
    foreach (AutomationElement ch in root.FindAll(TreeScope.Children, Condition.TrueCondition)) {
      gi++; outLines.Add("--- top-level child #" + gi + " ---"); UiaWalk(ch, 1); if (nodes >= cap) break;
    }
    return outLines;
  }

  public static List<string> UiaButtons(IntPtr hwnd) {
    List<string> res = new List<string>();
    AutomationElement root = AutomationElement.FromHandle(hwnd);
    System.Windows.Rect tray = root.Current.BoundingRectangle;
    int n = 0;
    List<string> btns = new List<string>();
    Dictionary<string, int> sizes = new Dictionary<string, int>();
    int outside = 0, offscreen = 0;
    try {
      foreach (AutomationElement el in root.FindAll(TreeScope.Descendants, Condition.TrueCondition)) {
        n++;
        try {
          string cn = el.Current.ClassName ?? "";
          if (cn.Contains("TaskListButton") || cn.Contains("Overflow") || cn.Contains("TaskList")) {
            string line = ElLine(el, 0, true);
            if (cn == "Taskbar.TaskListButton") {
              System.Windows.Rect r = el.Current.BoundingRectangle;
              string sz = (int)Math.Round(r.Width) + "x" + (int)Math.Round(r.Height);
              if (!sizes.ContainsKey(sz)) sizes[sz] = 0; sizes[sz]++;
              bool out1 = r.IsEmpty || r.X < tray.X - 1 || r.Y < tray.Y - 1 || r.Right > tray.Right + 1 || r.Bottom > tray.Bottom + 1;
              if (out1) outside++;
              if (el.Current.IsOffscreen) offscreen++;
              line += (out1 ? " [OUTSIDE-TRAY]" : "") + (el.Current.IsOffscreen ? " [OFFSCREEN]" : "");
            }
            btns.Add(line);
          }
        } catch { }
        if (n >= 20000) break;
      }
    } catch (Exception e) { res.Add("ERR scan " + e.Message); }
    res.Add("tray rect=" + UiaRectStr(tray) + " descendants scanned=" + n);
    string summary = "Taskbar.TaskListButton sizes: ";
    foreach (KeyValuePair<string, int> kv in sizes) summary += kv.Key + "x" + kv.Value + " ";
    res.Add(summary + "| outsideTray=" + outside + " offscreen=" + offscreen);
    res.AddRange(btns);
    return res;
  }

  // PE debug directory -> "<GUID_N><age> <pdb name>" (symsrv key), plus timestamp/size.
  public static string PdbId(string path) {
    try {
      byte[] b = File.ReadAllBytes(path);
      int pe = BitConverter.ToInt32(b, 0x3C);
      int nsec = BitConverter.ToUInt16(b, pe + 6);
      int sizeOpt = BitConverter.ToUInt16(b, pe + 20);
      int opt = pe + 24;
      int magic = BitConverter.ToUInt16(b, opt);
      int dd = (magic == 0x20b) ? opt + 112 : opt + 96;
      uint ts = BitConverter.ToUInt32(b, pe + 8);
      int dbgRva = BitConverter.ToInt32(b, dd + 6 * 8), dbgSize = BitConverter.ToInt32(b, dd + 6 * 8 + 4);
      int st = opt + sizeOpt;
      Func<int, int> rva2off = delegate(int rva) {
        for (int i = 0; i < nsec; i++) {
          int s = st + i * 40; int va = BitConverter.ToInt32(b, s + 12); int vs = BitConverter.ToInt32(b, s + 8); int rawSz = BitConverter.ToInt32(b, s + 16); int raw = BitConverter.ToInt32(b, s + 20);
          if (rva >= va && rva < va + Math.Max(vs, rawSz)) return raw + (rva - va);
        }
        return -1;
      };
      int dof = rva2off(dbgRva);
      if (dof < 0) return "no debug dir";
      for (int i = 0; i < dbgSize / 28; i++) {
        int e = dof + i * 28; int type = BitConverter.ToInt32(b, e + 12); int rva = BitConverter.ToInt32(b, e + 20); int ptr = BitConverter.ToInt32(b, e + 24);
        if (type != 2) continue;
        int off = ptr != 0 ? ptr : rva2off(rva);
        if (b[off] != 'R' || b[off + 1] != 'S' || b[off + 2] != 'D' || b[off + 3] != 'S') return "not RSDS";
        byte[] g = new byte[16]; Array.Copy(b, off + 4, g, 0, 16);
        Guid guid = new Guid(g); int age = BitConverter.ToInt32(b, off + 20);
        int end = off + 24; while (end < b.Length && b[end] != 0) end++;
        return guid.ToString("N").ToUpperInvariant() + age.ToString() + " " + Encoding.ASCII.GetString(b, off + 24, end - (off + 24)) + " ts=0x" + ts.ToString("X8");
      }
      return "no codeview entry";
    } catch (Exception e) { return "ERR " + e.Message; }
  }
}
'@
Add-Type -TypeDefinition $cs -ReferencedAssemblies UIAutomationClient, UIAutomationTypes, WindowsBase, System.Xml

# ---------------------------------------------------------------- ENV
Add-Title 'ENV'
Add-Line ("PS " + $PSVersionTable.PSVersion.ToString() + " 64bit=" + [Environment]::Is64BitProcess + " | OS " + [Environment]::OSVersion.VersionString)
Add-Type -AssemblyName System.Windows.Forms
foreach ($s in [System.Windows.Forms.Screen]::AllScreens) {
  Add-Line ("SCREEN " + $s.DeviceName + " primary=" + $s.Primary + " bounds=" + $s.Bounds.ToString() + " work=" + $s.WorkingArea.ToString())
}
foreach ($k in 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion', 'HKCU:\Control Panel\Desktop') {
  try { Get-ItemProperty $k | Select-Object ProductName, DisplayVersion, CurrentBuild, UBR, EditionID, LogPixels, Win8DpiScaling | Format-List | Out-String | ForEach-Object { $_.Trim() -split "`r?`n" | ForEach-Object { if ($_.Trim()) { Add-Line ($k.Split('\')[-1] + ': ' + $_.Trim()) } } } } catch { Add-Line ("reg ERR " + $k + ": " + $_.Exception.Message) }
}
try { Get-ChildItem 'HKCU:\Control Panel\Desktop\PerMonitorSettings' | ForEach-Object { Add-Line ("PERMONITOR " + $_.PSChildName + " DpiValue=" + (Get-ItemProperty $_.PSPath).DpiValue) } } catch { Add-Line 'PERMONITOR none' }
foreach ($f in "$env:WINDIR\explorer.exe", "$env:WINDIR\System32\taskbar.dll", "$env:WINDIR\System32\Windows.UI.Xaml.dll", "$env:WINDIR\System32\twinui.pcshell.dll") {
  if (Test-Path $f) { Add-Line ("FILE " + $f + " ver=" + (Get-Item $f).VersionInfo.FileVersion + " mtime=" + (Get-Item $f).LastWriteTime.ToString('yyyy-MM-dd')) }
}
Get-ChildItem "$env:WINDIR\SystemApps" -Directory -Filter 'MicrosoftWindows.Client*' | ForEach-Object {
  Get-ChildItem $_.FullName -Recurse -Include 'Taskbar.View.dll', 'Taskbar.dll', 'Microsoft.UI.Xaml.dll', 'Windows.UI.Xaml.dll' -ErrorAction SilentlyContinue | ForEach-Object {
    Add-Line ("FILE " + $_.FullName + " ver=" + $_.VersionInfo.FileVersion + " mtime=" + $_.LastWriteTime.ToString('yyyy-MM-dd') + " size=" + $_.Length)
  }
}
Add-Line 'PROCESSES:'
Get-Process | Where-Object { $_.ProcessName -match '^(explorer|ShellHost|ShellExperienceHost|StartMenuExperienceHost|SearchHost|TextInputHost|Taskbar|Groupy\S*)$' } | ForEach-Object { Add-Line ("  " + $_.ProcessName + " pid=" + $_.Id + " path=" + $_.Path) }

# ---------------------------------------------------------------- REGISTRY: taskbar
Add-Title 'REGISTRY taskbar'
try {
  $adv = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
  $adv.PSObject.Properties | Where-Object { $_.Name -match 'Taskbar|Stuck' } | ForEach-Object { Add-Line ("Advanced\" + $_.Name + " = " + $_.Value) }
} catch { Add-Line ("reg ERR Advanced: " + $_.Exception.Message) }
try {
  $sr = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StuckRects3').Settings
  Add-Line ("StuckRects3 Settings: " + (($sr | ForEach-Object { $_.ToString('X2') }) -join ' '))
  Add-Line ("  byte[8]=" + $sr[8] + " (autohide flag)  byte[12]=" + $sr[12] + " (edge: 0=left 1=top 2=right 3=bottom)")
} catch { Add-Line ("reg ERR StuckRects3: " + $_.Exception.Message) }
try {
  if (-not (Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskbar')) { throw 'key not present on this build' }
  $tb = Get-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskbar'
  foreach ($n in $tb.GetValueNames()) {
    $v = $tb.GetValue($n, $null, 'DoNotExpandEnvironmentNames'); $k = $tb.GetValueKind($n)
    if ($k -eq 'Binary') {
      Add-Line ("Taskbar\" + $n + " (binary " + $v.Length + " bytes)")
      if ($n -like 'Favorites*') {
        $u = [Text.Encoding]::Unicode.GetString($v); $a = [Text.Encoding]::ASCII.GetString($v)
        Add-Line ("  UTF16 strings: " + (([regex]::Matches($u, '[\u0020-\u007E\u00A0-\uFFFF]{4,}') | ForEach-Object { $_.Value }) -join ' | '))
        Add-Line ("  ASCII strings: " + (([regex]::Matches($a, '[\x20-\x7E]{5,}') | ForEach-Object { $_.Value }) -join ' | '))
      }
    } else { Add-Line ("Taskbar\" + $n + " (" + $k + ") = " + $v) }
  }
} catch { Add-Line ("reg ERR Taskbar: " + $_.Exception.Message) }

# ---------------------------------------------------------------- A: shell windows
Add-Title 'A. Shell windows (top-level)'
[TbInspect]::ShellWindows() | ForEach-Object { Add-Line $_ }
$tray = [TbInspect]::FindByClass('Shell_TrayWnd')
Add-Line ("primary Shell_TrayWnd hwnd = 0x" + $tray.ToInt64().ToString('X'))
if ($tray -ne [IntPtr]::Zero) {
  Add-Line '--- Shell_TrayWnd child tree ---'
  [TbInspect]::ChildTree($tray, 10, 400) | ForEach-Object { Add-Line $_ }
}

# ---------------------------------------------------------------- B: UIA
if ($tray -ne [IntPtr]::Zero) {
  Add-Title 'B1. UIA tree of Shell_TrayWnd (depth<=8, cap 3000)'
  [TbInspect]::UiaDump($tray, 8, 3000, $false) | ForEach-Object { Add-Line $_ }
  Add-Title 'B2. Taskbar.TaskList* / Overflow elements with analysis'
  [TbInspect]::UiaButtons($tray) | ForEach-Object { Add-Line $_ }
}

# ---------------------------------------------------------------- PDB availability
Add-Title 'PDB availability on msdl.microsoft.com'
$bins = New-Object 'System.Collections.Generic.List[string]'
foreach ($f in "$env:WINDIR\explorer.exe", "$env:WINDIR\System32\taskbar.dll", "$env:WINDIR\System32\Windows.UI.Xaml.dll", "$env:WINDIR\System32\twinui.pcshell.dll") { if (Test-Path $f) { $bins.Add($f) } }
Get-ChildItem "$env:WINDIR\SystemApps" -Directory -Filter 'MicrosoftWindows.Client*' | ForEach-Object {
  Get-ChildItem $_.FullName -Recurse -Include 'Taskbar.View.dll', 'Taskbar.dll' -ErrorAction SilentlyContinue | ForEach-Object { $bins.Add($_.FullName) }
}
foreach ($f in $bins) {
  $id = [TbInspect]::PdbId($f)
  Add-Line ("BIN " + $f + " -> " + $id)
  $parts = $id.Split(' ')
  if ($parts.Length -ge 2 -and $parts[0] -notmatch '^(ERR|no|not)') {
    $key = $parts[0]; $pdb = $parts[1]; $url = "https://msdl.microsoft.com/download/symbols/$pdb/$key/$pdb"
    try { $r = Invoke-WebRequest -UseBasicParsing -Method Head -Uri $url -TimeoutSec 25 -UserAgent 'Microsoft-Symbol-Server/10.0.0.0'; Add-Line ("  HTTP " + [int]$r.StatusCode + " len=" + $r.Headers['Content-Length'] + " " + $url) }
    catch { Add-Line ("  HTTP FAIL " + $_.Exception.Message + " " + $url) }
  }
}

$outDir = Split-Path $Out
if ($outDir -and -not (Test-Path $outDir)) { New-Item -ItemType Directory -Force $outDir | Out-Null }
[IO.File]::WriteAllLines($Out, $lines, (New-Object Text.UTF8Encoding $false))
Write-Host ("written: " + $Out + " (" + $lines.Count + " lines)")
