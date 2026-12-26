# Builds the Windows installer with the Rust station app: station\dist\W1GIV-Station-Rust-Setup-<version>.exe (Inno
# Setup 6). Run from the repository root. CI and release.yml run it on windows-latest; W1GIV_VERSION overrides the
# version from package.json.
$ErrorActionPreference = 'Stop'
$version = if ($env:W1GIV_VERSION) { $env:W1GIV_VERSION } else { (Get-Content package.json -Raw | ConvertFrom-Json).version }

$env:W1GIV_STATION_VERSION = $version
# the C runtime linked in: a station computer needs no Visual C++ redistributable
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --manifest-path rust/Cargo.toml -p w1giv-station --release --locked
if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" }
$out = & rust\target\release\w1giv-station.exe version
if ("$out" -ne $version) { throw "the binary reports version $out, not $version" }
node scripts/rust-notices.mjs --out rust-notices.txt
if ($LASTEXITCODE) { throw "notices failed ($LASTEXITCODE)" }

$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
  choco install innosetup -y --no-progress | Out-Null
  $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
}
& $iscc "/DVersion=$version" "/DNotices=..\..\rust-notices.txt" station\windows\installer-rust.iss
if ($LASTEXITCODE) { throw "ISCC failed ($LASTEXITCODE)" }
Get-Item "station\dist\W1GIV-Station-Rust-Setup-$version.exe" | Format-List Name, Length
