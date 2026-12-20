# PassAny - https://github.com/Dyaln2012516/passany
# Copyright 2026 猛码 (mengma)
# Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
# SPDX-License-Identifier: Apache-2.0

param(
  # Release packaging keeps the version reproducible by default. Pass this
  # switch when publishing the next patch release.
  [switch]$BumpPatch
)

# Local Windows release: dist\windows\PassAny-Setup-<ver>.exe (installer) and
# dist\windows\PassAny-<ver>-portable.zip (no install, no registry; config in passany-data).
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path))
$cargoPath = Join-Path (Get-Location) "Cargo.toml"
$versionMatch = Select-String -Path $cargoPath -Pattern '^version = "(.+)"' | Select-Object -First 1
if (-not $versionMatch) {
  throw "Could not find the workspace version in $cargoPath"
}
$ver = $versionMatch.Matches[0].Groups[1].Value
if ($BumpPatch) {
  if ($ver -notmatch '^(?<major>\d+)\.(?<minor>\d+)\.(?<patch>\d+)$') {
    throw "-BumpPatch requires a three-part version, found '$ver'"
  }
  $nextVer = "{0}.{1}.{2}" -f $Matches.major, $Matches.minor, ([int]$Matches.patch + 1)
  $cargoText = [IO.File]::ReadAllText($cargoPath)
  $pattern = '(?m)^version = "' + [regex]::Escape($ver) + '"$'
  $updated = [regex]::Replace($cargoText, $pattern, "version = `"$nextVer`"", 1)
  if ($updated -eq $cargoText) {
    throw "Could not update the workspace version in $cargoPath"
  }
  [IO.File]::WriteAllText($cargoPath, $updated, [Text.UTF8Encoding]::new($false))
  $ver = $nextVer
  Write-Host "Bumped workspace version to $ver"
}

# Windows 7 has no WinRT error API set or WaitOnAddress API set. Build with
# Rust's Win7 target so the standard library uses its compatibility fallbacks,
# and use a static MSVC CRT so a clean Windows 7 SP1 install does not need the
# Universal CRT update before the installer can start.
$win7Toolchain = "nightly-2026-07-06"
$win7Target = "x86_64-win7-windows-msvc"
$win7TargetDir = "target-win7"
$buildStd = "std,panic_abort"
if (-not ((rustup toolchain list) -match [regex]::Escape($win7Toolchain))) {
  throw "Rust toolchain $win7Toolchain is required for the Windows 7 package. Install it with rustup first."
}
if (-not ((rustup component list --toolchain $win7Toolchain) -match '^rust-src.*\(installed\)')) {
  throw "Rust component rust-src is required for the Windows 7 package. Install it with rustup first."
}

# Keep local build paths (cargo registry, rustup toolchain, this checkout) out of
# the binaries by mapping them to neutral prefixes.
$remapCargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$remapRustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
$remapRoot = (Get-Location).ProviderPath
$remapFlags = "--remap-path-prefix=$remapCargo=/cargo --remap-path-prefix=$remapRustup=/rustup --remap-path-prefix=$remapRoot=/build"
# rustc may record paths with forward slashes, so map that spelling as well.
if ($remapRoot -like "*\*") {
  $remapFlags += " --remap-path-prefix=$($remapCargo -replace '\\', '/')=/cargo --remap-path-prefix=$($remapRustup -replace '\\', '/')=/rustup --remap-path-prefix=$($remapRoot -replace '\\', '/')=/build"
}
$compatFlags = "--cfg=windows_slim_errors -C target-feature=+crt-static"
$env:RUSTFLAGS = if ($env:RUSTFLAGS) { "$env:RUSTFLAGS $compatFlags $remapFlags" } else { "$compatFlags $remapFlags" }
$env:CARGO_TARGET_DIR = $win7TargetDir
$cargoArgs = @("+$win7Toolchain", "build", "--release", "--target", $win7Target, "-Z", "build-std=$buildStd")
& cargo @cargoArgs -p passany
if ($LASTEXITCODE) { exit 1 }
$env:PASSANY_PAYLOAD = (Resolve-Path "$win7TargetDir\$win7Target\release\passany.exe").Path
& cargo @cargoArgs -p passany-setup
if ($LASTEXITCODE) { exit 1 }
$out = "dist\windows"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$packagedApp = Join-Path $win7TargetDir "$win7Target\release\passany.exe"
$packagedSetup = Join-Path $win7TargetDir "$win7Target\release\passany-setup.exe"
Copy-Item -Force $packagedSetup "$out\PassAny-Setup-$ver.exe"

# Keep the release gate local to the package script. These names are never
# valid imports for a Windows 7 binary, even when the code path is optional.
function Assert-Windows7Imports([string]$path) {
  $image = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($path))
  foreach ($name in @(
      "api-ms-win-core-winrt-error-l1-1-0.dll",
      "api-ms-win-core-synch-l1-2-0.dll",
      "api-ms-win-shcore-scaling-l1-1-1.dll",
      "api-ms-win-crt-",
      "VCRUNTIME140.dll"
    )) {
    if ($image.Contains($name)) {
      throw "Windows 7 compatibility check failed for ${path}: forbidden import $name"
    }
  }
}
Assert-Windows7Imports $packagedApp
Assert-Windows7Imports "$out\PassAny-Setup-$ver.exe"
$stage = Join-Path $env:TEMP "passany-portable"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path "$stage\PassAny\passany-data" | Out-Null
Copy-Item $packagedApp "$stage\PassAny\PassAny.exe"
@"
PassAny portable / 便携版

Settings and pairing are stored in this folder. Nothing is written to the
registry and no firewall rule is added; Windows may ask once to allow network
access the first time PassAny runs.

设置与配对信息保存在本文件夹中。不写注册表、不添加防火墙规则；首次运行时
Windows 可能询问一次是否允许网络访问。
"@ | Set-Content -Encoding utf8 "$stage\PassAny\passany-data\README.txt"
$zip = "$out\PassAny-$ver-portable.zip"
Remove-Item -Force $zip -ErrorAction SilentlyContinue
Compress-Archive -Path "$stage\PassAny" -DestinationPath $zip -CompressionLevel Optimal
Remove-Item -Recurse -Force $stage
Get-Item "$out\PassAny-Setup-$ver.exe", $zip | ForEach-Object {
  "{0}  {1:N1} MB" -f $_.FullName, ($_.Length / 1MB)
}
