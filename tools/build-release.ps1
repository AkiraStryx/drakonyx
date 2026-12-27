# Builds drakonyx.exe for giving to others. A plain "cargo build --release" leaves the folders of this PC, and so your
# Windows user name, in the program's error messages; this replaces them.
#   powershell -ExecutionPolicy Bypass -File tools\build-release.ps1
$root = (Resolve-Path "$PSScriptRoot\..").Path
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$sep = [string][char]0x1f
# Where several match, the last one counts.
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=home$sep--remap-path-prefix=$cargo=cargo$sep--remap-path-prefix=$root=ember"
cargo build --release --locked --manifest-path "$root\Cargo.toml"
exit $LASTEXITCODE
