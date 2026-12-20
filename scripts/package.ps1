param([switch]$Local,[switch]$SignLocal,[switch]$Unsigned,[string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
if ($SignLocal -and !$Local) { throw 'Use -SignLocal only with -Local.' }
if ($Unsigned -and $SignLocal) { throw 'Choose either local signing or unsigned GitHub updates.' }
if ($Unsigned) {
    $feed = [uri]'https://github.com/yeridq/ye/releases/latest/download/latest.json'
    if ($env:YE_RELEASE_FEED -and $env:YE_RELEASE_FEED -cne $feed.AbsoluteUri) {
        throw 'Unsigned updates require the official yeridq/ye feed.'
    }
    if ($Local -and !$OutputDirectory) { throw 'Provide -OutputDirectory for a local unsigned release test.' }
} elseif (!$Local) {
    & (Join-Path $PSScriptRoot 'sign-windows.ps1') -PublicRelease -CheckOnly
    $feed = [uri]$env:YE_RELEASE_FEED
    if (!$feed.IsAbsoluteUri -or $feed.Scheme -ne 'https' -or $feed.UserInfo -or $feed.Query -or $feed.Fragment -or !$feed.AbsolutePath.EndsWith('/latest.json')) {
        throw 'Set YE_RELEASE_FEED to the public HTTPS URL of latest.json.'
    }
}
$project = Split-Path -Parent $PSScriptRoot
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
$triple = 'x86_64-pc-windows-msvc'
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $project 'target' }
$release = Join-Path $targetDir "$triple\release"
Push-Location -LiteralPath $project
try {
    if (!$Local) {
        $commit = git rev-parse --verify HEAD
        if ($LASTEXITCODE) { throw 'A committed release baseline is required.' }
        $changes = git status --porcelain
        if ($LASTEXITCODE -or $changes) { throw 'Build the public release from a clean checkout.' }
        & (Join-Path $PSScriptRoot 'release-checks.ps1')
    }
    $flags = @()
    if ($oldFlags) {
        $flags += $oldFlags.Split([char]31)
    } elseif ($env:RUSTFLAGS) {
        $flags += $env:RUSTFLAGS.Trim() -split '\s+'
    } elseif ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS) {
        $flags += $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS.Trim() -split '\s+'
    }
    $flags += '-Ctarget-feature=+crt-static'
    $paths = @($env:USERPROFILE, $env:RUSTUP_HOME, $env:CARGO_HOME, $project, $targetDir)
    foreach ($path in $paths) {
        if (!$path) { continue }
        $prefix = [IO.Path]::GetFullPath($path).TrimEnd('\','/')
        $flags += "--remap-path-prefix=$prefix=/build"
        $flags += "--remap-path-prefix=$($prefix.Replace('\','/'))=/build"
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --release --locked --target $triple --bins
    if ($LASTEXITCODE) { throw 'Release build failed' }
    $binary = Join-Path $release 'ye.exe'
    python -B scripts/check_release_paths.py $binary
    if ($LASTEXITCODE) { throw 'Release path check failed.' }
    $version = (& $binary --version).Split(' ')[1]
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Unexpected version' }
    $dir = New-Item -ItemType Directory -Force -Path (Join-Path $project ('target\package-' + [guid]::NewGuid().ToString('N')))
    if (!$OutputDirectory) { $OutputDirectory = Join-Path $project 'dist' }
    $dist = New-Item -ItemType Directory -Path $OutputDirectory -Force
    $label = "ye-$version-windows-x64"
    if ($Local -and !$Unsigned) { $label += '-local' }
    $zip = Join-Path $dist.FullName "$label.zip"
    Copy-Item -LiteralPath $binary,'README.md','LICENSE' -Destination $dir.FullName
    $files = git -c core.quotepath=false ls-files -- docs integrations assets
    if ($LASTEXITCODE -or !$files) { throw 'Cannot enumerate tracked package files.' }
    foreach ($name in $files) {
        $item = Get-Item -LiteralPath $name
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Package inputs must be regular files.'
        }
        $path = Join-Path $dir.FullName $name
        $null = New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path)
        Copy-Item -LiteralPath $item.FullName -Destination $path
    }
    $scripts = New-Item -ItemType Directory -Path (Join-Path $dir.FullName 'scripts')
    Copy-Item -LiteralPath 'scripts/replay-cleanup.ps1' -Destination $scripts.FullName
    $policies = New-Item -ItemType Directory -Path (Join-Path $dir.FullName '.github')
    Copy-Item -LiteralPath '.github/SECURITY.md','.github/CONTRIBUTING.md' -Destination $policies.FullName
    $program = Join-Path $dir.FullName 'ye.exe'
    if (!$Unsigned -and (!$Local -or $SignLocal)) {
        $sign = @{Path=@($program, (Join-Path $dir.FullName 'integrations\manage.ps1'))}
        if ($Local) {
            $sign.CertificateThumbprint = ''
        } else {
            $sign.PublicRelease = $true
        }
        & (Join-Path $PSScriptRoot 'sign-windows.ps1') @sign
    }
    Copy-Item -LiteralPath $program -Destination (Join-Path $dir.FullName 'Ye-Setup.exe')
    Copy-Item -LiteralPath $program -Destination (Join-Path $dist.FullName 'Ye-Setup.exe') -Force
    $lines = foreach ($file in 'ye.exe','Ye-Setup.exe','integrations/manage.ps1','LICENSE','docs/GUIDE.md','docs/RELEASE_NOTES.md','docs/THIRD_PARTY_NOTICES.md','docs/PRIVACY.md','.github/SECURITY.md') {
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $dir.FullName $file)).Hash.ToLowerInvariant()
        "$hash  $file"
    }
    Set-Content -Encoding Ascii -LiteralPath (Join-Path $dir.FullName 'SHA256SUMS') -Value $lines
    Compress-Archive -Path (Join-Path $dir.FullName '*') -DestinationPath $zip -Force
    $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    "$sum  $label.zip" | Set-Content -Encoding Ascii -LiteralPath "$zip.sha256"
    $extract = Join-Path $dir.FullName 'check'
    Expand-Archive -LiteralPath $zip -DestinationPath $extract
    foreach ($line in $lines) {
        $parts = $line -split '  '
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $extract $parts[1])).Hash -ne $parts[0]) { throw 'Extracted hash mismatch' }
    }
    & (Join-Path $extract 'ye.exe') --version
    if ($LASTEXITCODE) {throw 'Extracted program failed'}
    $result = & (Join-Path $extract 'ye.exe') --no-store --json slice (Join-Path $extract 'docs/GUIDE.md') 1 3 | ConvertFrom-Json
    if ($LASTEXITCODE -or $result.items.Count -ne 2 -or $result.items[0].text -notmatch '# Ye command guide$' -or $result.items[1].text -notmatch 'Windows-first') {
        throw 'Extracted range reader failed'
    }
    if (!$Local -or $Unsigned) {
        $executable = Join-Path $extract 'ye.exe'
        $asset = Join-Path $dist.FullName "$label.exe"
        $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $executable).Hash.ToLowerInvariant()
        Copy-Item -LiteralPath $executable -Destination $asset
        if ($Local) { $commit = 'local' }
        $notes = (Get-Content -Raw -Encoding UTF8 -LiteralPath 'docs/RELEASE_NOTES.md').Trim()
        if (!$notes) { throw 'Release notes are empty.' }
        $manifest = [ordered]@{version=$version;sha256=$digest;commit=$commit;archive=$sum;feed=$feed.AbsoluteUri;changelog=$notes}
        if ($Unsigned) { $manifest['unsigned'] = $true }
        $json = $manifest | ConvertTo-Json
        if ([Text.Encoding]::UTF8.GetByteCount($json) -gt 64KB) { throw 'Update manifest exceeds 64 KiB.' }
        [IO.File]::WriteAllText((Join-Path $dist.FullName 'latest.json'), $json, [Text.UTF8Encoding]::new($false))
    }
    Write-Output "$sum  $zip"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    Pop-Location
    if ($dir -and $dir.Parent.FullName -eq (Join-Path $project target) -and $dir.Name -match '^package-[a-f0-9]{32}$') {
        Remove-Item -Recurse -Force -LiteralPath $dir.FullName
    }
}
