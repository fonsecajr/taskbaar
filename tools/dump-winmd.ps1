param([string]$Winmd, [string]$Out)
$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$asm = [Reflection.Assembly]::LoadFile($Winmd)
$lines = New-Object 'System.Collections.Generic.List[string]'
foreach ($t in $asm.GetTypes()) {
  if (-not $t.IsInterface) { continue }
  $n = $t.FullName
  if ($n -notmatch 'Microsoft\.UI\.Xaml\.Controls\.(IVirtualizingLayout|ILayout|IItemsRepeater|IItemsRepeaterStatic|IItemsRepeater2|ILayoutContext|IVirtualizingLayoutContext|INotifyCollectionChangedEventArgs|IElementFactory|IRecyclingElementFactory|IStackLayout|IUniformGridLayout|IAnimatedVisual|IRepeaterScrollInstructor|ILayoutFactory)') { continue }
  $guid = ''
  foreach ($a in $t.GetCustomAttributes($false)) { if ($a -is [System.Runtime.InteropServices.GuidAttribute]) { $guid = $a.Value } }
  $lines.Add("interface $n {$guid}")
  foreach ($m in $t.GetMethods()) {
    if ($m.IsSpecialName) { $acc = if ($m.GetGetMethod()) { 'get ' } else { 'set ' } } else { $acc = '' }
    $ps = ($m.GetParameters() | ForEach-Object { $_.ParameterType.Name + ' ' + $_.Name }) -join ', '
    $lines.Add("   $($acc)$($m.ReturnType.Name) $($m.Name)($ps)")
  }
}
[IO.File]::WriteAllLines($Out, $lines, (New-Object Text.UTF8Encoding $false))
Write-Host "written $Out ($($lines.Count) lines)"
