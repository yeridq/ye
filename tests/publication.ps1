param([string]$SignedFixture,[string]$SignedScript)
$ErrorActionPreference = 'Stop'
$verify = Join-Path $PSScriptRoot '..\scripts\publish.ps1'
$sign = Join-Path $PSScriptRoot '..\scripts\sign-windows.ps1'
. (Join-Path $PSScriptRoot '..\scripts\release-target.ps1')
$stage = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("ye-publication-" + [guid]::NewGuid().ToString('N')))
$before = $env:YE_SIGNING_THUMBPRINT
$stem = 'ye-1.2.3-windows-x64'
$exe = Join-Path $stage.FullName "$stem.exe"
$zip = Join-Path $stage.FullName "$stem.zip"
$feed = Join-Path $stage.FullName 'latest.json'
$payload = Join-Path $stage.FullName 'package'
function Test-YePrivateRelease {
    $expected = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    $content = 'unsigned'
    $metadata = @{
        tag_name = 'v1.2.3'
        draft = $false
        prerelease = $false
        assets = @(@{
            name = 'Ye-Setup.exe'
            state = 'uploaded'
            size = 8
            digest = "sha256:$expected"
            browser_download_url = 'https://github.com/yeridq/ye/releases/download/v1.2.3/Ye-Setup.exe'
        })
    }
    $observed = [Collections.Generic.List[string]]::new()
    function gh {
        $global:LASTEXITCODE = 0
        $request = $args -join ' '
        $observed.Add($request)
        if ($request -eq 'api repos/yeridq/ye/releases/latest') { return $metadata | ConvertTo-Json -Depth 4 }
        if ($request -match '^api repos/([^/]+/[^/]+)$') {
            return @{full_name = $Matches[1]; private = $true; archived = $false} | ConvertTo-Json
        }
        if ($request -like 'release download v1.2.3 --repo yeridq/ye --pattern Ye-Setup.exe --output *') {
            [IO.File]::WriteAllText($args[-1], $content)
            return
        }
        throw "Unexpected GitHub request $request"
    }
    $target = Get-YeReleaseDestination 'yeridq/ye'
    Confirm-YeOfficialInstaller $target 'v1.2.3' $exe $expected
    if ($observed.Count -ne 3) { throw 'Expected repository, release and installer requests.' }
    try {
        Get-YeReleaseDestination 'another/ye'
        throw 'Accepted a private custom feed.'
    } catch {
        if ($_.Exception.Message -notlike '*require a public repository*') { throw }
    }
    $content = 'tampered'
    try {
        Confirm-YeOfficialInstaller $target 'v1.2.3' $exe $expected
        throw 'Accepted a changed private installer.'
    } catch {
        if ($_.Exception.Message -notlike '*download failed verification*') { throw }
    }
    $metadata.prerelease = $true
    try {
        Confirm-YeOfficialInstaller $target 'v1.2.3' $exe $expected
        throw 'Accepted prerelease metadata.'
    } catch {
        if ($_.Exception.Message -notlike '*asset metadata*') { throw }
    }
}
function Write-YeTestPackage {
    Copy-Item -LiteralPath $exe -Destination (Join-Path $payload 'ye.exe') -Force
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage.FullName 'Ye-Setup.exe') -Force
    Copy-Item -LiteralPath $exe -Destination (Join-Path $payload 'Ye-Setup.exe') -Force
    if ($SignedScript) { Copy-Item -LiteralPath $SignedScript -Destination (Join-Path $payload 'integrations\manage.ps1') -Force }
    Compress-Archive -Path (Join-Path $payload '*') -DestinationPath $zip -Force
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $stem.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
    $commit = if ($env:GITHUB_ACTIONS -eq 'true') { git rev-parse --verify HEAD } else { 'fixture' }
    @{
        version = '1.2.3'
        commit = $commit
        sha256 = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
        archive = $hash
    } | ConvertTo-Json | Set-Content -LiteralPath $feed -Encoding ascii
}
function Assert-YeReleaseFailure([string]$Message, [string]$Tag = 'v1.2.3', [switch]$Unsigned) {
    try { & $verify -Directory $stage.FullName -Tag $Tag -Unsigned:$Unsigned }
    catch {
        if ($_.Exception.Message -notlike "*$Message*") { throw }
        return
    }
    throw "Expected rejection for $Message"
}
function Assert-YeSigningFailure([string]$Thumbprint, [string]$Server, [string]$Message) {
    try { & $sign -PublicRelease -CheckOnly -CertificateThumbprint $Thumbprint -TimestampServer $Server }
    catch {
        if ($_.Exception.Message -notlike "*$Message*") { throw }
        return
    }
    throw "Expected signing preflight to reject $Message"
}
try {
    $null = New-Item -ItemType Directory -Path (Join-Path $payload 'integrations') -Force
    $env:YE_SIGNING_THUMBPRINT = '0' * 40
    Assert-YeSigningFailure '' '' 'YE_SIGNING_THUMBPRINT'
    Assert-YeSigningFailure $env:YE_SIGNING_THUMBPRINT 'file:///invalid' 'timestamp server URL'
    Assert-YeSigningFailure $env:YE_SIGNING_THUMBPRINT 'https://example.invalid' 'unavailable or expired'
    $testSigner = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
        $_.Subject -eq 'CN=Ye Local Code Signing' -and $_.Issuer -eq $_.Subject -and $_.HasPrivateKey -and
        $_.NotBefore -le (Get-Date) -and $_.NotAfter -gt (Get-Date)
    } | Select-Object -First 1
    if ($testSigner) { Assert-YeSigningFailure $testSigner.Thumbprint 'https://example.invalid' 'trusted publisher' }
    Assert-YeReleaseFailure 'stable' 'v1.2.3-rc'
    [IO.File]::WriteAllText($exe, 'unsigned')
    Test-YePrivateRelease
    Write-YeTestPackage
    Assert-YeReleaseFailure 'publisher signature'
    Assert-YeReleaseFailure 'official GitHub feed' -Unsigned
    $fixture = Get-Content -Raw -LiteralPath $feed | ConvertFrom-Json
    $fixture | Add-Member -NotePropertyName unsigned -NotePropertyValue $true
    $fixture | Add-Member -NotePropertyName feed -NotePropertyValue 'https://github.com/another/ye/releases/latest/download/latest.json'
    $fixture | ConvertTo-Json | Set-Content -LiteralPath $feed -Encoding ascii
    Assert-YeReleaseFailure 'official GitHub feed' -Unsigned
    Assert-YeReleaseFailure 'signed workflow'
    $fixture.feed = 'https://github.com/yeridq/ye/releases/latest/download/latest.json'
    $fixture | ConvertTo-Json | Set-Content -LiteralPath $feed -Encoding ascii
    [IO.File]::AppendAllText($zip, 'changed')
    Assert-YeReleaseFailure 'ZIP checksum' -Unsigned
    Write-YeTestPackage
    [IO.File]::AppendAllText($zip, 'changed')
    Assert-YeReleaseFailure 'ZIP checksum'
    [IO.File]::AppendAllText($exe, 'changed')
    Assert-YeReleaseFailure 'manifest'
    if ($SignedFixture) {
        Copy-Item -LiteralPath $SignedFixture -Destination $exe -Force
        Write-YeTestPackage
        Assert-YeReleaseFailure 'publisher signature'
        $env:YE_SIGNING_THUMBPRINT = (Get-AuthenticodeSignature -LiteralPath $exe).SignerCertificate.Thumbprint
        if ($SignedScript) {
            & $verify -Directory $stage.FullName -Tag 'v1.2.3'
        } else {
            Assert-YeReleaseFailure 'Invalid ZIP entry integrations/manage.ps1'
        }
    }
    Write-Output 'Publication checks passed without publishing.'
} finally {
    $env:YE_SIGNING_THUMBPRINT = $before
    if ($stage.Parent.FullName -eq [IO.Path]::GetTempPath().TrimEnd('\','/') -and $stage.Name -match '^ye-publication-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
}
