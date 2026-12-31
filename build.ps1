# Makes what is published: the setup and the package for updates, both in "dist".
#   powershell -ExecutionPolicy Bypass -File build.ps1
# Needs Rust and, next to this file, yt-dlp.exe (https://github.com/yt-dlp/yt-dlp/releases).
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }

# The compiler writes the places of the sources into the program, and with them the name of the
# user. This replaces the flags of .cargo/config.toml, so crt-static has to be here again.
$separator = [string][char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static',
    "--remap-path-prefix=$env:USERPROFILE=home",
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$PSScriptRoot=charonos"
) -join $separator
cargo build --release --locked --target-dir target/dist @args
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
Remove-Item Env:CARGO_ENCODED_RUSTFLAGS

$program = [IO.File]::ReadAllBytes("$PSScriptRoot\target\dist\release\charonos-prototype.exe")
$text = [Text.Encoding]::GetEncoding(28591).GetString($program)
foreach ($private in @($env:USERNAME, $env:USERPROFILE, $PSScriptRoot)) {
    if ($text.IndexOf($private, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw 'The program contains the name or a folder of the user.'
    }
}

New-Item -ItemType Directory -Force dist | Out-Null
Add-Type -AssemblyName System.IO.Compression
function New-Package([string]$Path, [bool]$WithProgram) {
    $stream = [IO.File]::Create($Path)
    $zip = New-Object IO.Compression.ZipArchive($stream, [IO.Compression.ZipArchiveMode]::Create)
    $files = @{}
    if ($WithProgram) { $files['Charonos-Player.exe'] = $program }
    foreach ($name in 'THIRD-PARTY-NOTICES.txt', 'yt-dlp.exe', 'yt-dlp-LICENSE.txt') {
        $files[$name] = [IO.File]::ReadAllBytes("$PSScriptRoot\$name")
    }
    foreach ($name in $files.Keys) {
        $entry = $zip.CreateEntry($name, [IO.Compression.CompressionLevel]::Optimal).Open()
        $entry.Write($files[$name], 0, $files[$name].Length)
        $entry.Dispose()
    }
    $zip.Dispose()
    $stream.Dispose()
}

$package = "$PSScriptRoot\dist\Charonos-Player-Windows-x64.zip"
New-Package $package $true

# The setup is the program with a package, a checksum, the length and a mark behind it.
$inner = "$PSScriptRoot\target\dist\setup.zip"
New-Package $inner $false
$zipped = [IO.File]::ReadAllBytes($inner)
$setup = "$PSScriptRoot\dist\CHARONOS-Setup.exe"
$body = New-Object IO.MemoryStream
$body.Write($program, 0, $program.Length)
$body.Write($zipped, 0, $zipped.Length)
$body.Position = 0
$sum = [Security.Cryptography.SHA256]::Create().ComputeHash($body)
$body.Position = $body.Length
$body.Write($sum, 0, 32)
$body.Write([BitConverter]::GetBytes([long]$zipped.Length), 0, 8)
$body.Write([Text.Encoding]::ASCII.GetBytes('CHSETUP1'), 0, 8)
[IO.File]::WriteAllBytes($setup, $body.ToArray())
Get-Item $setup, $package | Select-Object Name, Length
