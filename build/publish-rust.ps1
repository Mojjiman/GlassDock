# Builds the package of the Rust dock for other PCs: GlassDock.exe plus the Korean README, zipped as
# artifacts\GlassDock-<version>-win-x64.zip, the name that the updater of every earlier version looks for.
# Usage: powershell -File build\publish-rust.ps1
param([string]$RustRoot = "C:\GimojjiMan\Devs\rust")
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$rust = Join-Path $root "rust"
$found = Select-String -Path (Join-Path $rust "Cargo.toml") -Pattern '^version = "(.+)"' | Select-Object -First 1
if (-not $found) { throw "No version in rust\Cargo.toml" }
$version = $found.Matches[0].Groups[1].Value

$artifacts = Join-Path $root "artifacts"
$stage = Join-Path $artifacts "GlassDock-$version-win-x64"
$zip = "$stage.zip"
# Both live under artifacts\ (git-ignored build output) and are rebuilt every run.
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
if (Test-Path $zip) { Remove-Item $zip -Force }
New-Item -ItemType Directory $stage | Out-Null

$env:RUSTUP_HOME = Join-Path $RustRoot "rustup"
$env:CARGO_HOME = Join-Path $RustRoot "cargo"
$env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
# Only this build replaces itself with a newer one and starts with Windows.
$env:GLASSDOCK_PUBLISHED = "1"
Push-Location $rust
try { & cargo build --release --locked }
finally { Pop-Location; Remove-Item Env:GLASSDOCK_PUBLISHED }
if ($LASTEXITCODE -ne 0) { throw "Build failed ($LASTEXITCODE)" }

Copy-Item (Join-Path $rust "target\release\glassdock.exe") (Join-Path $stage "GlassDock.exe")
Copy-Item (Join-Path $PSScriptRoot "dist\README.txt") (Join-Path $stage "README.txt")
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Get-ChildItem $stage | ForEach-Object { "{0,-24} {1,8:N1} MB" -f $_.Name, ($_.Length / 1MB) }
"{0} ({1:N1} MB)" -f $zip, ((Get-Item $zip).Length / 1MB)
