param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][string]$Tag,
    [switch]$Unsigned,
    [switch]$Publish
)
$ErrorActionPreference = 'Stop'
if ($Tag -cnotmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
    throw 'Expected a stable vX.Y.Z tag.'
}
$version = $Tag.Substring(1)
$stem = "ye-$version-windows-x64"
$binary = Join-Path $Directory "$stem.exe"
$zip = Join-Path $Directory "$stem.zip"
$feed = Join-Path $Directory 'latest.json'
$installer = Join-Path $Directory 'Ye-Setup.exe'
$assets = @($binary, $zip, "$zip.sha256", $feed, $installer)
foreach ($path in $assets) {
    $item = Get-Item -LiteralPath $path
    if ($item.PSIsContainer -or !$item.Length -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular release asset at $path"
    }
}
if ((Get-Item -LiteralPath $binary).Length -gt 256MB -or (Get-Item -LiteralPath $feed).Length -gt 64KB) {
    throw 'Release exceeds the update client size limits.'
}
$manifest = Get-Content -LiteralPath $feed -Raw -Encoding UTF8 | ConvertFrom-Json
if ($Unsigned) {
    if ($manifest.unsigned -isnot [bool] -or !$manifest.unsigned -or
        $manifest.feed -cne 'https://github.com/yeridq/ye/releases/latest/download/latest.json') {
        throw 'Expected an unsigned package built for the official GitHub feed.'
    }
} elseif ($manifest.unsigned) {
    throw 'Unsigned package cannot be published by the signed workflow.'
}
$checksum = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash
if ($manifest.version -cne $version -or $manifest.sha256 -ne $checksum) {
    throw 'Update manifest does not match the tag and executable.'
}
$zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
if ($manifest.archive -ne $zipHash -or (Get-Content -LiteralPath "$zip.sha256" -Raw).Trim() -ne "$zipHash  $stem.zip") {
    throw 'ZIP checksum mismatch.'
}
if ($env:GITHUB_ACTIONS -eq 'true') {
    $commit = git rev-parse --verify HEAD
    if ($LASTEXITCODE -or $manifest.commit -cne $commit) { throw 'Package was built from a different commit.' }
}
function Confirm-YePublisher([string]$File) {
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    if ($Unsigned) {
        if ($signature.Status -ne 'NotSigned' -or $signature.SignerCertificate) {
            throw "Expected an unsigned file for GitHub verification at $File"
        }
        return
    }
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or
        !$env:YE_SIGNING_THUMBPRINT -or $signature.SignerCertificate.Thumbprint -ne $env:YE_SIGNING_THUMBPRINT -or
        $signature.SignerCertificate.Issuer -eq $signature.SignerCertificate.Subject) {
        throw "Expected a trusted, timestamped Ye publisher signature on $File"
    }
}
Confirm-YePublisher $binary
if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $checksum) { throw 'Installer differs from the verified Ye executable.' }
python -B (Join-Path $PSScriptRoot 'check_release_paths.py') $installer
if ($LASTEXITCODE) { throw 'Installer path check failed.' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead((Get-Item -LiteralPath $zip).FullName)
$temp = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("ye-verify-" + [guid]::NewGuid().ToString('N')))
try {
    if ($Publish -or $null -ne $manifest.changelog) {
        $notes = @($archive.Entries | Where-Object { $_.FullName.Replace('\','/') -ceq 'docs/RELEASE_NOTES.md' })
        if ($notes.Count -ne 1 -or $notes[0].Length -gt 64KB -or $manifest.changelog -isnot [string] -or !$manifest.changelog.Trim()) {
            throw 'Expected release notes in the ZIP and manifest.'
        }
        $reader = [IO.StreamReader]::new($notes[0].Open(), [Text.Encoding]::UTF8)
        try {
            if ($reader.ReadToEnd().Trim() -cne $manifest.changelog) { throw 'Release notes differ from the manifest.' }
        } finally { $reader.Dispose() }
    }
    foreach ($entryName in 'ye.exe','Ye-Setup.exe','integrations/manage.ps1') {
        $entries = @($archive.Entries | Where-Object { $_.FullName.Replace('\','/') -eq $entryName })
        if ($entries.Count -ne 1 -or $entries[0].Length -gt 256MB) { throw "Invalid ZIP entry $entryName" }
        $file = Join-Path $temp.FullName ([IO.Path]::GetFileName($entryName))
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], $file)
        if ($entryName -in 'ye.exe','Ye-Setup.exe') {
            if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $checksum) {
                throw 'Packaged Ye differs from the update executable.'
            }
        } else {
            Confirm-YePublisher $file
        }
    }
} finally {
    $archive.Dispose()
    if ($temp.Parent.FullName -eq [IO.Path]::GetTempPath().TrimEnd('\','/') -and $temp.Name -match '^ye-verify-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $temp.FullName -Recurse -Force
    }
}
if (!$Publish) {
    Write-Output "Verified $Tag for publication."
    return
}
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:GITHUB_REF -cne "refs/tags/$Tag" -or !$env:GITHUB_REPOSITORY -or !$env:GH_TOKEN) {
    throw 'Publishing requires the matching GitHub tag workflow.'
}
$repo = if ($env:YE_RELEASE_REPOSITORY) { $env:YE_RELEASE_REPOSITORY } else { $env:GITHUB_REPOSITORY }
if ($repo -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') { throw 'Expected owner/repository for Ye releases.' }
$base = "https://github.com/$repo/releases"
if ($manifest.feed -cne "$base/latest/download/latest.json") { throw 'Package targets a different update feed.' }
$official = $repo -ceq 'yeridq/ye'
. (Join-Path $PSScriptRoot 'release-target.ps1')
$destination = Get-YeReleaseDestination $repo
$liveTags = gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name'
if ($LASTEXITCODE) { throw 'Could not verify existing releases.' }
foreach ($live in $liveTags) {
    if ($live -match '^v?([0-9]+\.[0-9]+\.[0-9]+)$' -and [version]$Matches[1] -ge [version]$version) {
        throw "Refusing to replace or downgrade $live."
    }
}
$tagOptions = if ($repo -eq $env:GITHUB_REPOSITORY) {
    if ($official) {
        if (!$manifest.changelog) { throw 'Missing release notes.' }
        @('--verify-tag','--notes',$manifest.changelog)
    } else {
        @('--verify-tag','--generate-notes')
    }
} else {
    if (!$destination.default_branch) { throw 'Initialize the distribution repository first.' }
    $notes = "Ye $version for Windows x64. Run Ye-Setup.exe to install or upgrade."
    if ($destination.private) { $notes += ' Sign in to GitHub to download this private release. Install updates manually.' }
    if ($Unsigned) { $notes += ' This build is unsigned. Windows may show a warning.' }
    if ($manifest.changelog) { $notes += [Environment]::NewLine + [Environment]::NewLine + $manifest.changelog }
    @('--target',$destination.default_branch,'--notes',$notes)
}
$uploads = @(if ($official) { $installer } else { $assets })
gh release create $Tag @uploads --repo $repo @tagOptions --title "Ye $version" --latest
if ($LASTEXITCODE) { throw 'GitHub release creation failed.' }
for ($attempt = 1; $attempt -le 5; $attempt++) {
    try {
        if ($official) {
            Confirm-YeOfficialInstaller $destination $Tag $installer $checksum
        } else {
            $live = Invoke-RestMethod -Uri "$base/latest/download/latest.json" -TimeoutSec 30
            if ($live.version -cne $version -or $live.sha256 -ne $checksum -or $live.archive -ne $zipHash -or $live.feed -cne $manifest.feed -or $live.changelog -cne $manifest.changelog) { throw 'Public update feed does not match the verified package.' }
        }
        if (!$destination.private) {
            foreach ($path in $uploads) {
                $file = [IO.Path]::GetFileName($path)
                $null = Invoke-WebRequest -Method Head -Uri "$base/download/$Tag/$file" -TimeoutSec 30
            }
        }
        Write-Output "Verified downloads at $base/latest/download/Ye-Setup.exe"
        break
    } catch {
        if ($attempt -eq 5) { throw }
        Start-Sleep -Seconds 5
    }
}
