# Resolves offsets inside a module to function names and source lines, using
# the module's PDB (public Microsoft symbols for Windows binaries, or a local
# build's PDB for Taskbaar's own).
#
#   tools/symbolize.ps1 -Dll <module path> -Rva 0x1234[,0x5678...] [-Pdb <pdb path>] [-Download]
#
# -Download fetches the PDB from Microsoft's symbol server when the module is a
# Windows binary (needs network); it is kept next to tools/refs/symbols.
param(
    [Parameter(Mandatory = $true)][string]$Dll,
    [Parameter(Mandatory = $true)][string[]]$Rva,
    [string]$Pdb = "",
    [switch]$Download
)
$ErrorActionPreference = "Stop"

function Read-CodeView([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $optional = $pe + 24
    $optionalSize = [BitConverter]::ToUInt16($bytes, $pe + 20)
    $magic = [BitConverter]::ToUInt16($bytes, $optional)
    $directories = $optional + $(if ($magic -eq 0x20B) { 112 } else { 96 })
    $debugRva = [BitConverter]::ToUInt32($bytes, $directories + 6 * 8)
    $debugSize = [BitConverter]::ToUInt32($bytes, $directories + 6 * 8 + 4)
    $sectionStart = $optional + $optionalSize
    $sectionCount = [BitConverter]::ToUInt16($bytes, $pe + 6)
    function To-Offset([uint32]$rva) {
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $s = $sectionStart + 40 * $i
            $va = [BitConverter]::ToUInt32($bytes, $s + 12)
            $rawSize = [BitConverter]::ToUInt32($bytes, $s + 16)
            $raw = [BitConverter]::ToUInt32($bytes, $s + 20)
            if ($va -le $rva -and $rva -lt ($va + $rawSize)) { return $raw + ($rva - $va) }
        }
        throw "rva $rva is in no section"
    }
    $dir = To-Offset $debugRva
    for ($i = 0; $i -lt $debugSize / 28; $i++) {
        $entry = $dir + 28 * $i
        if ([BitConverter]::ToUInt32($bytes, $entry + 12) -ne 2) { continue }   # IMAGE_DEBUG_TYPE_CODEVIEW
        $cv = [BitConverter]::ToInt32($bytes, $entry + 24)
        if ([BitConverter]::ToUInt32($bytes, $cv) -ne 0x53445352) { continue }  # 'RSDS'
        $guid = [Guid]::new([byte[]]$bytes[($cv + 4)..($cv + 19)])
        $age = [BitConverter]::ToUInt32($bytes, $cv + 20)
        return "$($guid.ToString('N').ToUpper())$age"
    }
    throw "no CodeView debug directory in $path"
}

if (-not $Pdb) {
    $key = Read-CodeView $Dll
    $name = [System.IO.Path]::GetFileNameWithoutExtension($Dll)
    $symbols = Join-Path (Split-Path -Parent $PSScriptRoot) "tools\refs\symbols"
    $Pdb = Join-Path $symbols "$name.pdb"
    if (-not (Test-Path $Pdb)) {
        if (-not $Download) { throw "no PDB at $Pdb (pass -Download to fetch it)" }
        $url = "https://msdl.microsoft.com/download/symbols/$name.pdb/$key/$name.pdb"
        Write-Host "downloading $url"
        Invoke-WebRequest -Uri $url -OutFile $Pdb -UseBasicParsing
    }
}

Add-Type -Namespace Taskbaar -Name DbgHelp -MemberDefinition @'
[DllImport("dbghelp.dll", SetLastError = true)] public static extern uint SymSetOptions(uint options);
[DllImport("dbghelp.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern bool SymInitializeW(IntPtr process, string searchPath, bool invade);
[DllImport("dbghelp.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern ulong SymLoadModuleExW(IntPtr process, IntPtr file, string image, string moduleName, ulong baseAddress, uint size, IntPtr data, uint flags);
[DllImport("dbghelp.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern bool SymFromAddrW(IntPtr process, ulong address, out ulong displacement, IntPtr symbol);
[DllImport("dbghelp.dll", SetLastError = true)] public static extern bool SymGetLineFromAddrW64(IntPtr process, ulong address, out uint displacement, IntPtr line);
'@

$process = [System.Diagnostics.Process]::GetCurrentProcess().Handle
#Offsets come as "0x1234", possibly several in one argument.
$offsets = @($Rva | ForEach-Object { $_ -split "," } | ForEach-Object { $_.Trim().TrimStart("0x") } | Where-Object { $_ })
# SYMOPT_UNDNAME | SYMOPT_LOAD_LINES | SYMOPT_FAIL_CRITICAL_ERRORS
[void][Taskbaar.DbgHelp]::SymSetOptions(0x2 -bor 0x10 -bor 0x200)
if (-not [Taskbaar.DbgHelp]::SymInitializeW($process, (Split-Path -Parent $Pdb), $false)) { throw "SymInitialize failed" }
$base = [Taskbaar.DbgHelp]::SymLoadModuleExW($process, [IntPtr]::Zero, $Dll, "", 0x10000000, 0, [IntPtr]::Zero, 0)
if ($base -eq 0) { throw "SymLoadModuleEx failed for $Dll" }

$symbolSize = 88 + 1024 * 2
$symbol = [System.Runtime.InteropServices.Marshal]::AllocHGlobal($symbolSize)
$line = [System.Runtime.InteropServices.Marshal]::AllocHGlobal(40)
foreach ($r in $offsets) {
    $offset = [Convert]::ToUInt64($r, 16)
    [System.Runtime.InteropServices.Marshal]::Copy((New-Object byte[] $symbolSize), 0, $symbol, $symbolSize)
    [System.Runtime.InteropServices.Marshal]::WriteInt32($symbol, 0, 88)
    [System.Runtime.InteropServices.Marshal]::WriteInt32($symbol, 80, 1024)
    $displacement = [uint64]0
    $text = ""
    if ([Taskbaar.DbgHelp]::SymFromAddrW($process, $base + $offset, [ref]$displacement, $symbol)) {
        $nameLength = [System.Runtime.InteropServices.Marshal]::ReadInt32($symbol, 76)
        $name = [System.Runtime.InteropServices.Marshal]::PtrToStringUni([IntPtr]::Add($symbol, 84), $nameLength)
        $text = "$name + 0x$($displacement.ToString('x'))"
    } else {
        $text = "<no symbol> $([System.Runtime.InteropServices.Marshal]::GetLastWin32Error())"
    }
    $lineDisplacement = [uint32]0
    if ([Taskbaar.DbgHelp]::SymGetLineFromAddrW64($process, $base + $offset, [ref]$lineDisplacement, $line)) {
        $number = [System.Runtime.InteropServices.Marshal]::ReadInt32($line, 12)
        $file = [System.Runtime.InteropServices.Marshal]::PtrToStringUni([System.Runtime.InteropServices.Marshal]::ReadIntPtr($line, 24))
        $text += "  ($file`:$number)"
    }
    Write-Host ("0x{0:x6}  {1}" -f $offset, $text)
}
