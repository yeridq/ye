param([string]$OldBinary)
$ErrorActionPreference = 'Stop'
function Invoke-YeReleaseCheck([string]$Program,[string[]]$Arguments) {
    Write-Output "$Program $($Arguments -join ' ')"
    & $Program @Arguments
    if ($LASTEXITCODE) { throw "$Program failed with exit code $LASTEXITCODE" }
}
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    Invoke-YeReleaseCheck cargo @('fmt','--all','--','--check')
    Invoke-YeReleaseCheck cargo @('clippy','--locked','--all-targets','--','-D','warnings')
    Invoke-YeReleaseCheck cargo @('build','--release','--locked','--bins')
    Invoke-YeReleaseCheck cargo @('test','--release','--locked','--all-targets','--','--test-threads=2')
    Invoke-YeReleaseCheck cargo @('test','--release','--locked','--test','cli','--','--ignored','--test-threads=1')
    $binary = (Resolve-Path -LiteralPath 'target/release/ye.exe').Path
    Invoke-YeReleaseCheck python @('-B','scripts/test_regressions.py')
    foreach ($test in 'check_tools','check_routing_compat','check_switches') {
        Invoke-YeReleaseCheck python @('-B',"scripts/$test.py",$binary)
    }
    if (!$OldBinary) {
        Invoke-YeReleaseCheck cargo @('build','--locked','--bin','ye')
        $OldBinary = (Resolve-Path -LiteralPath 'target/debug/ye.exe').Path
    }
    foreach ($shell in 'powershell.exe','pwsh.exe') {
        Invoke-YeReleaseCheck $shell @('-NoProfile','-File','tests/windows.ps1','-Exe',$binary)
    }
    Invoke-YeReleaseCheck powershell.exe @('-NoProfile','-File','tests/cancel.ps1','-Exe',$binary)
    Invoke-YeReleaseCheck powershell.exe @('-NoProfile','-File','tests/release.ps1','-OldBinary',$OldBinary,'-NewBinary',$binary)
} finally {
    Pop-Location
}
