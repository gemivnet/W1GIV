# Builds the Windows station: station\dist\win\w1giv-station.exe (sea.mjs) and the installer
# station\dist\W1GIV-Station-Setup-<version>.exe (Inno Setup 6). Run from the repository root, after yarn install.
# CI runs it on windows-latest; W1GIV_VERSION overrides the version from package.json.
$ErrorActionPreference = 'Stop'
$version = if ($env:W1GIV_VERSION) { $env:W1GIV_VERSION } else { (Get-Content package.json -Raw | ConvertFrom-Json).version }

# signtool comes with the Windows SDK: the newest one installed
if (-not (Get-Command signtool -ErrorAction SilentlyContinue)) {
  $st = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
  if (-not $st) { throw 'signtool.exe not found (Windows SDK)' }
  $env:SIGNTOOL = $st.FullName
}
node station/windows/sea.mjs
if ($LASTEXITCODE) { throw "sea.mjs failed ($LASTEXITCODE)" }
node station/build.mjs | Out-Null
node scripts/notices.mjs --out THIRD_PARTY_NOTICES.txt --meta station/dist/meta.json --node
if ($LASTEXITCODE) { throw "notices failed ($LASTEXITCODE)" }

$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
  choco install innosetup -y --no-progress | Out-Null
  $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
}
& $iscc "/DVersion=$version" station\windows\installer.iss
if ($LASTEXITCODE) { throw "ISCC failed ($LASTEXITCODE)" }
Get-Item "station\dist\W1GIV-Station-Setup-$version.exe" | Format-List Name, Length
