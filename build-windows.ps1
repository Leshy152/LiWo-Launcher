param([switch]$Store)
$ErrorActionPreference='Stop'
Push-Location $PSScriptRoot
$old=$env:LIWO_UPDATER_BUNDLE_FILE
$previous=$env:LIWO_MSIX_BUILD
try {
    $env:LIWO_UPDATER_BUNDLE_FILE=$null
    $env:LIWO_MSIX_BUILD=if($Store){'1'}else{$null}
    python prepare.py
    if ($LASTEXITCODE){throw 'Certificate check failed'}
    $meta=cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE){throw 'Metadata failed'}
    $bin=Join-Path $meta.target_directory 'release'
    cargo build --locked --release --bin liwo
    if ($LASTEXITCODE){throw 'Launcher build failed'}
    if (!$Store) {
        $env:LIWO_UPDATER_BUNDLE_FILE=Join-Path $bin 'liwo.exe'
        cargo build --locked --release --bin liwo-updater --bin liwo-delta
        if ($LASTEXITCODE){throw 'Updater build failed'}
    }
} finally {
    $env:LIWO_MSIX_BUILD=$previous
    $env:LIWO_UPDATER_BUNDLE_FILE=$old
    Pop-Location
}
