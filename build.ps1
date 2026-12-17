param([switch]$Test)
$ErrorActionPreference = 'Stop'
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
        cargo test --release --locked -- --include-ignored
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
    Write-Host "Built Wordpad++ $($version.ToString(2))"
    Get-Item -LiteralPath $release
} finally {
    $env:Path = $oldPath
    $env:CARGO_HOME = $oldCargo
    $env:RUSTUP_HOME = $oldRustup
    Pop-Location
}
