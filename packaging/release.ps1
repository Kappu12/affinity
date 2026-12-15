# Run in PowerShell 7 from any directory. The Inno Setup compiler stays in target.
param([switch]$Check)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    # Use stable virtual source locations, including for dependency panic messages.
    $flags = @()
    if ($previousFlags) { $flags += $previousFlags }
    elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS -split '\s+' }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $roots = @($HOME, $cargoHome, $PWD.Path)
    foreach ($path in $roots) {
        $flags += "--remap-path-prefix=$path=/build"
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Could not load Cargo metadata.' }
    $version = $metadata.packages[0].version
    $base = "Affinity-$version-Windows-x64"
    $dir = Join-Path $PWD 'target\package'
    New-Item -ItemType Directory -Force $dir | Out-Null
    cargo build --locked --release
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    if ($Check) {
        # Use the same target, profile and remapped paths as the shipping build.
        cargo test --locked --release --all-targets
        if ($LASTEXITCODE) { throw 'Tests failed.' }
        cargo clippy --locked --release --all-targets --no-deps -- -D warnings
        if ($LASTEXITCODE) { throw 'Clippy failed.' }
    }
    # Fail closed if embedded UTF-8/UTF-16 strings still reveal a build path.
    foreach ($binary in 'affinity.exe','affinity-ui.exe') {
        $bytes = [IO.File]::ReadAllBytes((Join-Path $PWD "target\release\$binary"))
        $text = [Text.Encoding]::UTF8.GetString($bytes).Replace([string][char]0,'').Replace('\','/')
        foreach ($path in $roots) {
            if ($text.Contains($path.Replace('\','/'), [StringComparison]::OrdinalIgnoreCase)) {
                throw "A local build path remains in $binary. Refusing to package it."
            }
        }
    }
    $icon = Get-ChildItem 'target\release\build\affinity*\*\affinity.ico','target\release\build\affinity\*\out\affinity.ico' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (!$icon) {throw 'Build did not generate the application icon.'}
    Copy-Item -LiteralPath $icon.FullName -Destination "$dir\affinity.ico" -Force
    $pkg = Join-Path $PWD 'target\tools.innosetup.6.7.3.nupkg'
    if (!(Test-Path -LiteralPath $pkg)) {
        Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/tools.innosetup/6.7.3/tools.innosetup.6.7.3.nupkg' -OutFile $pkg
    }
    if ((Get-FileHash -LiteralPath $pkg).Hash -ne 'F780898E402FF80612CC8D9FCB8C6E02932BD1CB4C900FFDAA31F9341CFB49F4') {
        throw 'Inno Setup compiler package hash mismatch.'
    }
    $tools = Join-Path $PWD 'target\inno'
    [IO.Compression.ZipFile]::ExtractToDirectory($pkg, $tools, $true)
    & "$tools\tools\ISCC.exe" /Qp "/DAppVersion=$version" 'packaging\Affinity.iss'
    if ($LASTEXITCODE) { throw 'Installer build failed.' }
    $portable = "$dir\$base-Portable.zip"
    Compress-Archive -LiteralPath 'target\release\affinity.exe','target\release\affinity-ui.exe','README.md','CLI.md','LICENSE' -DestinationPath $portable -Force
    Get-FileHash -LiteralPath $portable,"$dir\$base-Setup.exe" | ForEach-Object {
        '{0}  {1}' -f $_.Hash.ToLowerInvariant(),(Split-Path -Leaf $_.Path)
    } | Set-Content -Encoding ascii "$dir\SHA256SUMS.txt"
    Get-Content "$dir\SHA256SUMS.txt"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    Pop-Location
}
