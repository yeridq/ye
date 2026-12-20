param([string]$OldBinary, [string]$NewBinary = "$PSScriptRoot\..\target\release\ye.exe")
$ErrorActionPreference = 'Stop'
$manager = "$PSScriptRoot\..\integrations\manage.ps1"
$agents = "$PSScriptRoot\..\integrations\agents.ps1"
$before = @{}
foreach ($key in 'YE_HOME','YE_NO_UPDATE_NOTICES','YE_SESSION_HOME','CODEX_HOME','CLAUDE_CONFIG_DIR','USERPROFILE','HOME') {
    $before[$key] = [Environment]::GetEnvironmentVariable($key)
}
$root = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("ye-release-" + [guid]::NewGuid().ToString('N')))
try {
    $dir = Join-Path $root.FullName 'managed app'
    $env:YE_HOME = Join-Path $root.FullName 'state'
    $env:YE_NO_UPDATE_NOTICES = '1'
    $env:YE_SESSION_HOME = $null
    $env:USERPROFILE = $root.FullName
    $env:HOME = $root.FullName
    $env:CODEX_HOME = Join-Path $root.FullName 'codex'
    $env:CLAUDE_CONFIG_DIR = Join-Path $root.FullName 'claude'
    & $manager install -Directory $dir -Source $OldBinary
    & $manager update -Directory $dir -Source $NewBinary
    if ((Get-FileHash -LiteralPath "$dir\ye.exe").Hash -ne (Get-FileHash -LiteralPath $NewBinary).Hash) { throw 'Update failed' }
    & $manager rollback -Directory $dir
    if ((Get-FileHash -LiteralPath "$dir\ye.exe").Hash -ne (Get-FileHash -LiteralPath $OldBinary).Hash) { throw 'Rollback failed' }
    foreach ($attempt in 1..2) {
        & $NewBinary --no-store install --directory $dir
        if ($LASTEXITCODE -or (Get-FileHash -LiteralPath "$dir\ye.exe").Hash -ne (Get-FileHash -LiteralPath $NewBinary).Hash) { throw 'Installer upgrade failed' }
        if ((Get-FileHash -LiteralPath "$dir\ye.previous.exe").Hash -ne (Get-FileHash -LiteralPath $OldBinary).Hash) { throw 'Installer lost rollback build' }
    }
    & "$dir\ye.exe" update --auto on --feed https://example.invalid/latest.json
    if ($LASTEXITCODE) { throw 'Cannot enable automatic updates' }
    & "$dir\ye.exe" setup both
    if ($LASTEXITCODE) { throw 'Pre-rollback hook installation failed' }
    & "$dir\ye.exe" mcp install
    if ($LASTEXITCODE) { throw 'Pre-rollback MCP installation failed' }
    & "$dir\ye.exe" update --rollback
    if ($LASTEXITCODE -or (Get-FileHash -LiteralPath "$dir\ye.exe").Hash -ne (Get-FileHash -LiteralPath $OldBinary).Hash) { throw 'CLI rollback failed' }
    if ((Get-Content -Raw -LiteralPath "$dir\ye.updates.json" | ConvertFrom-Json).automatic) { throw 'Rollback must pause automatic updates' }
    & $manager remove -Directory $dir
    foreach ($path in "$env:CODEX_HOME\hooks.json","$env:CODEX_HOME\config.toml","$env:CLAUDE_CONFIG_DIR\settings.json","$env:CLAUDE_CONFIG_DIR\.claude.json") {
        if ((Test-Path -LiteralPath $path) -and (Select-String -LiteralPath $path -SimpleMatch 'ye.exe')) { throw "Rollback left stale paths in $path" }
    }
    & $manager install -Directory $dir -Source $NewBinary
    & "$dir\ye.exe" setup both
    if ($LASTEXITCODE) { throw 'Setup failed' }
    & "$dir\ye.exe" mcp install
    if ($LASTEXITCODE) { throw 'MCP setup failed' }
    & "$dir\ye.exe" off
    if ($LASTEXITCODE) { throw 'Disable failed' }
    & $manager remove -Directory $dir
    if (Test-Path -LiteralPath "$dir\ye.exe") { throw 'Removal failed' }
    foreach ($path in "$env:CODEX_HOME\hooks.json","$env:CODEX_HOME\config.toml","$env:CLAUDE_CONFIG_DIR\settings.json","$env:CLAUDE_CONFIG_DIR\.claude.json") {
        if ((Test-Path -LiteralPath $path) -and (Select-String -LiteralPath $path -SimpleMatch 'ye.exe')) { throw "Removed executable still referenced by $path" }
    }
    foreach ($agent in 'codex','claude') {
        $name = if ($agent -eq 'codex') { 'AGENTS.md' } else { 'CLAUDE.md' }
        $path = Join-Path $dir $name
        [IO.File]::WriteAllText($path,"existing instructions `r`n$([char]0x2603)",[Text.UTF8Encoding]::new($true))
        $hash = (Get-FileHash -LiteralPath $path).Hash
        & $agents enable $agent -Directory $dir
        & $agents enable $agent -Directory $dir
        if ((Select-String -LiteralPath $path -Pattern 'Ye managed routing').Count -ne 1) { throw 'Instructions missing or repeated' }
        & $agents disable $agent -Directory $dir
        if ((Get-FileHash -LiteralPath $path).Hash -ne $hash) { throw 'Original instructions not restored' }
    }
    Write-Output 'Release management passed'
} finally {
    foreach ($key in $before.Keys) { [Environment]::SetEnvironmentVariable($key,$before[$key]) }
    if ($root.Parent.FullName -eq [IO.Path]::GetTempPath().TrimEnd('\') -and $root.Name -match '^ye-release-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $root.FullName -Recurse -Force
    }
}
