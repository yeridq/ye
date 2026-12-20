param(
    [ValidateSet('install','update','rollback','remove','status')]
    [string]$Action = 'status',
    [string]$Directory = (Join-Path $env:LOCALAPPDATA 'ye\bin'),
    [string]$Source = (Join-Path (Split-Path -Parent $PSScriptRoot) 'ye.exe'),
    [switch]$AddPath
)
$ErrorActionPreference = 'Stop'
$Directory = [IO.Path]::GetFullPath($Directory)
$active = Join-Path $Directory 'ye.exe'
$previous = Join-Path $Directory 'ye.previous.exe'
$receipt = Join-Path $Directory 'ye.install.json'
function Get-YeDigest([string]$Path) {
    if (Test-Path -LiteralPath $Path -PathType Leaf) {
        if ((Get-Item -LiteralPath $Path).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing linked file $Path" }
        return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    }
    return ''
}
$currentHash = Get-YeDigest $active
$previousHash = Get-YeDigest $previous
if ($AddPath -and $Action -ne 'install') { throw 'Use -AddPath with install only.' }
if (Test-Path -LiteralPath $receipt) {
    $null = Get-YeDigest $receipt
    $record = Get-Content -Raw -LiteralPath $receipt | ConvertFrom-Json
    if ($record.PSObject.Properties['active_sha256']) {
        $expected = $record.active_sha256
        $backup = $record.previous_sha256
    } else {
        $expected = $record.active
        $backup = $record.previous
    }
    if (!$currentHash -or $currentHash -ne $expected -or $previousHash -ne $backup) { throw 'Installed files changed. Run the installed ye.exe doctor before continuing.' }
} elseif ($Action -ne 'status' -and ($currentHash -or $previousHash -or $Action -ne 'install')) {
    throw 'Expected a managed installation. Choose an empty directory for install.'
}
if ($Action -eq 'status') {
    $onPath = (Get-Command ye.exe -ErrorAction SilentlyContinue).Source
    $state = if ($record) { 'Managed' } elseif ($currentHash) { 'Unmanaged' } else { 'Not installed' }
    [pscustomobject]@{State=$state; Binary=$active; OnPath=$onPath; SHA256=$currentHash; Previous=$previousHash}
    return
}
if ($Action -eq 'remove') {
    foreach ($candidate in $active,$previous,$Source) {
        if (!(Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
        $help = & $candidate --help
        if (!$LASTEXITCODE -and ($help -match '^\s+uninstall\s+')) {
            & $candidate --no-store uninstall --directory $Directory
            if ($LASTEXITCODE) { throw 'Ye removal stopped. Resolve the problem above and retry.' }
            return
        }
    }
    throw 'Use the latest verified Ye package or pass its ye.exe with -Source to disconnect agents safely.'
}
if ($Action -eq 'rollback') {
    if (!$previousHash) { throw 'No previous version available' }
    $help = & $active --help
    if ($help -match '^\s+update\s+') {
        & $active --no-store update --rollback
        if ($LASTEXITCODE) { throw 'Could not roll back the managed installation.' }
        & $active --version
        return
    }
    if (Test-Path -LiteralPath (Join-Path $Directory 'ye.updates.json')) {
        throw 'Restore the newer executable with update before rolling back a legacy installation with automatic updates.'
    }
    $Source = $previous
} elseif ($Action -eq 'install' -and $currentHash) {
    throw 'Already installed. Use update.'
}
$sourceHash = Get-YeDigest $Source
if (!$sourceHash) { throw 'Missing binary. Pass -Source with a built ye.exe.' }
if ($sourceHash -eq $currentHash) { Write-Output 'Already current'; return }
$manifest = Join-Path (Split-Path -Parent $Source) 'SHA256SUMS'
if ($Action -ne 'rollback' -and (Test-Path -LiteralPath $manifest)) {
    if (!(Get-Content -LiteralPath $manifest | Where-Object { $_ -eq "$sourceHash  ye.exe" })) { throw 'Package hash mismatch' }
}
if ($AddPath) {
    & $Source --no-store install --directory $Directory --add-path
    if ($LASTEXITCODE) { throw 'Could not configure the managed installation and user PATH.' }
    return
}
$null = [IO.Directory]::CreateDirectory($Directory)
$stage = Join-Path $Directory ("ye-" + [guid]::NewGuid().ToString('N') + '.exe')
try {
    [IO.File]::Copy($Source,$stage)
    if ((Get-YeDigest $stage) -ne $sourceHash) { throw 'Staging failed' }
    $version = & $stage --version
    if ($LASTEXITCODE -or $version -notmatch '^ye \d+\.\d+\.\d+') { throw 'Invalid Ye binary' }
    if ($currentHash) {
        if ($Action -eq 'update') {
            $currentVersion = & $active --version
            if ($LASTEXITCODE -or $currentVersion -notmatch '^ye \d+\.\d+\.\d+$') { throw 'Invalid installed version' }
            if ([version]$version.Substring(3) -lt [version]$currentVersion.Substring(3)) {
                throw "Refusing to downgrade $currentVersion to $version. Use rollback to restore a previous version."
            }
        }
        [IO.File]::Replace($stage,$active,$previous)
    } else {
        [IO.File]::Move($stage,$active)
    }
    @{active_sha256=$sourceHash;previous_sha256=$currentHash} | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding Ascii
    Write-Output "$version $active"
    if ($Action -eq 'install') {
        $resolved = (Get-Command ye.exe -ErrorAction SilentlyContinue).Source
        if ($resolved -ne $active) {
            if ($resolved) { Write-Warning "The ye command currently resolves to $resolved" }
            Write-Output ('To add Ye to your user PATH, run & ''' + $active.Replace("'","''") + ''' install --add-path')
        }
        Write-Output 'To remove this installation, run the installed ye.exe uninstall.'
    }
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
}
