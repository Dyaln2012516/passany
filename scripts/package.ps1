# PassAny - https://github.com/Dyaln2012516/passany
# Copyright 2026 猛码 (mengma)
# Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
# SPDX-License-Identifier: Apache-2.0

# Local Windows release: dist\windows\PassAny-Setup-<ver>.exe (installer) and
# dist\windows\PassAny-<ver>-portable.zip (no install, no registry; config in passany-data).
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path))
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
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
$env:RUSTFLAGS = if ($env:RUSTFLAGS) { "$env:RUSTFLAGS $remapFlags" } else { $remapFlags }
cargo build --release -p passany
if ($LASTEXITCODE) { exit 1 }
$env:PASSANY_PAYLOAD = (Resolve-Path "target\release\passany.exe").Path
cargo build --release -p passany-setup
if ($LASTEXITCODE) { exit 1 }
$out = "dist\windows"
New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item -Force "target\release\passany-setup.exe" "$out\PassAny-Setup-$ver.exe"
$stage = Join-Path $env:TEMP "passany-portable"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path "$stage\PassAny\passany-data" | Out-Null
Copy-Item "target\release\passany.exe" "$stage\PassAny\PassAny.exe"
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
Get-ChildItem $out -File | ForEach-Object { "{0}  {1:N1} MB" -f $_.FullName, ($_.Length / 1MB) }
