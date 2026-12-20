# Run from a Windows host with Start-Process. The child allocates a private console.
param([string]$Exe = "$PSScriptRoot\..\target\release\ye.exe", [switch]$Child, [switch]$Verification, [switch]$Concurrent, [switch]$NativeBatch, [switch]$Optimized, [switch]$Session)
$ErrorActionPreference = 'Stop'
if (!$Child) {
    foreach ($mode in @("run","verify","parallel","native","optimized","session")) {
        $arguments = @('-NoLogo','-NonInteractive','-NoProfile','-ExecutionPolicy','Bypass',
            '-File',('"' + $PSCommandPath + '"'),'-Exe',('"' + (Resolve-Path $Exe).Path + '"'),'-Child')
        if ($mode -eq "session") { $arguments += '-Session' }
        if ($mode -notin @("run","session")) { $arguments += '-Verification' }
        if ($mode -in @("parallel","native","optimized")) { $arguments += '-Concurrent' }
        if ($mode -in @("native","optimized")) { $arguments += '-NativeBatch' }
        if ($mode -eq "optimized") { $arguments += '-Optimized' }
        $p = Start-Process -WindowStyle Hidden -FilePath powershell.exe -Wait -PassThru -ArgumentList $arguments
        if ($p.ExitCode) {throw "Isolated Ctrl+C check failed for $mode, exit $($p.ExitCode)"}
        "Isolated Ctrl+C returned 130 for $mode"
    }
    exit 0
}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PrivateConsole {
    [DllImport("kernel32")] public static extern bool FreeConsole();
    [DllImport("kernel32")] public static extern bool AllocConsole();
    [DllImport("kernel32")] public static extern IntPtr GetConsoleWindow();
    [DllImport("user32")] public static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport("kernel32")] public static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
    [DllImport("kernel32")] public static extern uint GetConsoleProcessList(uint[] list, uint count);
    [DllImport("kernel32")] public static extern bool GenerateConsoleCtrlEvent(uint kind, uint group);
}
'@
$null=[PrivateConsole]::FreeConsole()
if (![PrivateConsole]::AllocConsole()) {exit 2}
$null=[PrivateConsole]::ShowWindow([PrivateConsole]::GetConsoleWindow(),0)
$ids=New-Object 'UInt32[]' 8
if ([PrivateConsole]::GetConsoleProcessList($ids,8) -ne 1 -or $ids[0] -ne $PID) {exit 3}
$start=New-Object Diagnostics.ProcessStartInfo
$start.FileName=$Exe
$start.Arguments='run --no-store -- powershell.exe -NoProfile -Command "Start-Sleep 10"'
$start.UseShellExecute=$false
$start.RedirectStandardOutput=$true
$start.RedirectStandardError=$true
$spec = $null
$profileDirectory = $null
try {
if ($Verification) {
    $spec = [IO.Path]::GetTempFileName()
    [IO.File]::WriteAllText($spec, '[["powershell.exe","-NoProfile","-Command","Start-Sleep 10"],["powershell.exe","-NoProfile","-Command","exit 2"]]')
    $start.Arguments = 'verify --no-store --file "' + $spec + '"'
    if ($Concurrent) {
        [IO.File]::WriteAllText($spec, '[["powershell.exe","-NoProfile","-Command","Start-Sleep 10"],["powershell.exe","-NoProfile","-Command","Start-Sleep 10"],["powershell.exe","-NoProfile","-Command","exit 2"]]')
        $start.Arguments += ' --jobs 2'
        if ($NativeBatch) {
            [IO.File]::WriteAllText($spec, '[["powershell.exe","-NoProfile","-Command","Start-Sleep 10"],["powershell.exe","-NoProfile","-Command","Start-Sleep 10"],["powershell.exe","-NoProfile","-Command","Write-Output ShouldNotRun"]]')
            $start.Arguments = '--no-store native --batch "' + $spec + '" --jobs 2'
            if ($Optimized) {
                $profileDirectory = [IO.Path]::Combine([IO.Path]::GetTempPath(),[Guid]::NewGuid().ToString('N'))
                [void][IO.Directory]::CreateDirectory($profileDirectory)
                [IO.File]::WriteAllText([IO.Path]::Combine($profileDirectory,'optimized.json'), '{"enabled":true}')
                $start.EnvironmentVariables['YE_HOME'] = $profileDirectory
                $start.EnvironmentVariables['YE_OPTIMIZED'] = '1'
                [IO.File]::WriteAllText($spec, '{"independent":[["powershell.exe","-NoProfile","-Command","Start-Sleep","10"],["powershell.exe","-NoProfile","-Command","Start-Sleep","10"],["powershell.exe","-NoProfile","-Command","Write-Output","ShouldNotRun"]]}')
            }
        }
    }
}
if ($Session) {
    $start.Arguments = '--no-store tool --session'
    $start.RedirectStandardInput = $true
}
$test=[Diagnostics.Process]::Start($start)
if (![PrivateConsole]::SetConsoleCtrlHandler([IntPtr]::Zero,$true)) {exit 4}
if ($Session) {
    $test.StandardInput.WriteLine('{"args":["ye","run","--","powershell.exe","-NoProfile","-Command","Start-Sleep 10"]}')
}
$expected = if ($Concurrent) {4} else {3}
$timer = [Diagnostics.Stopwatch]::StartNew()
do {
    Start-Sleep -Milliseconds 50
    $attached = [PrivateConsole]::GetConsoleProcessList($ids,8)
} while ($attached -lt $expected -and !$test.HasExited -and $timer.ElapsedMilliseconds -lt 5000)
if ($attached -ne $expected -or $ids -notcontains $test.Id) {exit 5}
if (![PrivateConsole]::GenerateConsoleCtrlEvent(0,0)) {exit 6}
if ($Session) {
    $test.StandardInput.WriteLine('{"args":["ye","run","--","cmd.exe","/d","/c","echo recovered"]}')
    $test.StandardInput.WriteLine('{"args":["ye","native","--","cmd.exe","/d","/c","echo recovered"]}')
    $test.StandardInput.Close()
    if (!$test.WaitForExit(8000) -or $test.ExitCode) {exit 12}
    $rows = @($test.StandardOutput.ReadToEnd() -split "`n" | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json })
    if ($rows.Count -ne 3 -or $rows[0].code -ne 130) {exit 13}
    foreach ($row in $rows[1..2]) {
        if ($row.code -ne 0 -or $row.out -notmatch 'recovered') {exit 14}
    }
    exit 0
}
if (!$test.WaitForExit(5000)) {exit 7}
$text = $test.StandardOutput.ReadToEnd()
if ($NativeBatch) {
    if ($test.ExitCode -ne 130 -or !$test.StandardError.ReadToEnd().Contains('cancelled') -or $text.Contains('ShouldNotRun')) {exit 11}
    exit 0
}
if ($test.ExitCode -ne 130 -or !$text.Contains('cancelled')) {exit 8}
if ($Concurrent) {
    if (!$text.Contains('step 1/3') -or !$text.Contains('step 2/3') -or $text.Contains('step 3/3')) {exit 10}
} elseif ($Verification -and (!$text.Contains('step 1/2') -or $text.Contains('step 2/2'))) {exit 9}
} finally {
    if ($spec) {Remove-Item -LiteralPath $spec -Force}
    if ($profileDirectory) {
        [IO.File]::Delete([IO.Path]::Combine($profileDirectory,'optimized.json'))
        [IO.Directory]::Delete($profileDirectory)
    }
}
exit 0
