param([switch]$Test, [switch]$Sign)
$ErrorActionPreference = 'Stop'

# Code signing (SHA-256 file digest, SHA-256 RFC 3161 timestamp). Set one of:
#   WPP_SIGN_THUMBPRINT   a code signing certificate in your certificate store
#   WPP_SIGN_PFX          a .pfx file, with WPP_SIGN_PFX_PASSWORD if it has one
#   WPP_SIGN_DLIB and WPP_SIGN_METADATA
#                         Azure Artifact Signing (formerly Trusted Signing): the
#                         Azure.CodeSigning.Dlib.dll path and its metadata .json
# WPP_SIGN_TIMESTAMP overrides the timestamp server. -Sign makes signing
# required; without it the build is signed whenever one of these is set.
function Find-SignTool {
    $onPath = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (Test-Path $kits) {
        $found = Get-ChildItem -Path $kits -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } |
            Sort-Object FullName -Descending | Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    throw "signtool.exe not found. Install the Windows SDK's signing tools, or put signtool.exe on PATH."
}
function Invoke-Sign([string]$File) {
    $with = @()
    $timestamp = 'http://timestamp.digicert.com'
    if ($env:WPP_SIGN_DLIB -and $env:WPP_SIGN_METADATA) {
        $with = @('/dlib', $env:WPP_SIGN_DLIB, '/dmdf', $env:WPP_SIGN_METADATA)
        $timestamp = 'http://timestamp.acs.microsoft.com'
    } elseif ($env:WPP_SIGN_PFX) {
        $with = @('/f', $env:WPP_SIGN_PFX)
        if ($env:WPP_SIGN_PFX_PASSWORD) { $with += @('/p', $env:WPP_SIGN_PFX_PASSWORD) }
    } elseif ($env:WPP_SIGN_THUMBPRINT) {
        $with = @('/sha1', $env:WPP_SIGN_THUMBPRINT)
    } else {
        return $false
    }
    if ($env:WPP_SIGN_TIMESTAMP) { $timestamp = $env:WPP_SIGN_TIMESTAMP }
    $tool = Find-SignTool
    & $tool sign /fd SHA256 /tr $timestamp /td SHA256 /d 'Wordpad++' `
        /du 'https://github.com/arcana42/Wordpad-plus-plus' @with $File | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Signing failed" }
    # Checks the signature against the Windows trust store and its timestamp.
    & $tool verify /pa /tw $File | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "The signature did not verify" }
    return $true
}
Push-Location $PSScriptRoot
$oldCargo = $env:CARGO_HOME
$oldRustup = $env:RUSTUP_HOME
$oldPath = $env:Path
try {
    $localTools = Join-Path (Split-Path -Parent $PSScriptRoot) '.build-rust'
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and
        (Test-Path (Join-Path $localTools 'cargo\bin\cargo.exe'))) {
        $env:CARGO_HOME = Join-Path $localTools 'cargo'
        $env:RUSTUP_HOME = Join-Path $localTools 'rustup'
        $env:Path = "$env:CARGO_HOME\bin;$env:Path"
    }
    if ($Test) {
        # The out-of-process Windows print host can require manual interaction.
        cargo test --release --locked -- --include-ignored --skip printer_cancel
        if ($LASTEXITCODE -ne 0) { throw "Tests failed" }
    }
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "Compilation failed" }
    $meta = cargo metadata --no-deps --format-version 1 --offline | ConvertFrom-Json
    $version = [version]$meta.packages[0].version
    $release = ".\Wordpad++.exe"
    Copy-Item -LiteralPath .\target\release\wordpad-plus-plus.exe -Destination $release -Force
    # Add Explorer details without requiring the Windows SDK.
    if (-not ('WordpadFileVersion' -as [type])) {
        Add-Type -Path (Join-Path $PSScriptRoot 'version.cs')
    }
    [WordpadFileVersion]::Stamp((Get-Item -LiteralPath $release).FullName, $version)
    # Signed last: any later change to the file would break the signature.
    $signed = Invoke-Sign (Get-Item -LiteralPath $release).FullName
    if ($Sign -and -not $signed) {
        throw "-Sign needs a certificate: set WPP_SIGN_THUMBPRINT, WPP_SIGN_PFX, or WPP_SIGN_DLIB and WPP_SIGN_METADATA."
    }
    Write-Host "Built Wordpad++ $($version.ToString(2))$(if ($signed) { ', signed (SHA-256)' } else { ', not signed' })"
    Get-Item -LiteralPath $release
} finally {
    $env:Path = $oldPath
    $env:CARGO_HOME = $oldCargo
    $env:RUSTUP_HOME = $oldRustup
    Pop-Location
}
