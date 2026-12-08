param([switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$ProjectRoot = Split-Path -Parent $PSScriptRoot
$RustTarget = 'x86_64-pc-windows-msvc'
$Manifest = Get-Content -Raw (Join-Path $ProjectRoot 'Cargo.toml')
$Version = [regex]::Match($Manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
if (!$Version) { throw 'Workspace version was not found.' }
if (!$NoBuild) {
    & cargo build --manifest-path (Join-Path $ProjectRoot 'Cargo.toml') --release -p mystocks --locked --target $RustTarget
    if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed.' }
}
$Executable = Join-Path $ProjectRoot "target/$RustTarget/release/mystocks.exe"
if (!(Test-Path $Executable)) { throw "Executable is missing: $Executable" }
$PackageRoot = Join-Path $ProjectRoot 'target/package'
New-Item -ItemType Directory -Force -Path $PackageRoot | Out-Null
$Stage = Join-Path $PackageRoot ('windows-' + [guid]::NewGuid().ToString('N'))
$Bundle = Join-Path $Stage 'MyStocks'
New-Item -ItemType Directory -Path $Bundle | Out-Null
Copy-Item $Executable (Join-Path $Bundle 'MyStocks.exe')
Copy-Item (Join-Path $ProjectRoot 'LICENSE') (Join-Path $Bundle 'LICENSE')
Copy-Item (Join-Path $ProjectRoot 'crates/tdx/LICENSE') (Join-Path $Bundle 'gotdx-LICENSE.txt')
Copy-Item (Join-Path $ProjectRoot 'assets/icons/icon-runtime.png') (Join-Path $Bundle 'icon-runtime.png')
Copy-Item -Recurse (Join-Path $ProjectRoot 'assets/tray') (Join-Path $Bundle 'tray')
$Label = if ($env:MYSTOCKS_TAG) { $env:MYSTOCKS_TAG } else { 'v' + $Version.Replace('-beta.', '.beta') }
$Label = $Label -replace '[^A-Za-z0-9._-]', '-'
$Archive = Join-Path $PackageRoot "MyStocks-windows-release-$Label-x86_64.zip"
if (Test-Path $Archive) { throw "Archive already exists: $Archive" }
Compress-Archive -Path $Bundle -DestinationPath $Archive -CompressionLevel Optimal
Write-Output "Bundle: $Bundle"
Write-Output "Archive: $Archive"
