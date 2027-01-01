$dist = Join-Path $PSScriptRoot 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null

if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = Join-Path $env:TEMP 'lol-accounts-build'
}
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"

cargo build --release --locked --manifest-path "$PSScriptRoot\app\Cargo.toml"
if ($LASTEXITCODE) {
    Write-Error "Build failed ($LASTEXITCODE)"
    exit 1
}

Copy-Item "$env:CARGO_TARGET_DIR\release\Accounts.exe" "$dist\Accounts.exe" -Force
"Accounts.exe is ready, $([math]::Round((Get-Item "$dist\Accounts.exe").Length / 1KB)) KB"
