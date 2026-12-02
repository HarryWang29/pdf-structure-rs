$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Repo = if ($env:PDF_STRUCTURE_REPO) { $env:PDF_STRUCTURE_REPO } else { 'HarryWang29/pdf-structure-rs' }
$InstallDir = if ($env:INSTALL_DIR) { $env:INSTALL_DIR } else { Join-Path $HOME '.local/bin' }

$Architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($Architecture -ne 'AMD64') { throw "Unsupported Windows architecture: $Architecture" }
$Latest = Invoke-RestMethod -UseBasicParsing "https://api.github.com/repos/$Repo/releases/latest"
$Tag = $Latest.tag_name
if ($Tag -notmatch '\Av[0-9][a-zA-Z0-9._-]*\z') { throw "Invalid release tag: $Tag" }
$Asset = "pdf-structure-${Tag}-x86_64-pc-windows-msvc.zip"
$Release = "https://github.com/$Repo/releases/download/$Tag"
$Stage = Join-Path ([IO.Path]::GetTempPath()) ('pdf-structure-' + [Guid]::NewGuid().ToString('N'))
New-Item -Path $Stage -ItemType Directory | Out-Null
try {
    $Archive = Join-Path $Stage $Asset
    $Manifest = Join-Path $Stage 'SHA256SUMS'
    [Console]::Error.WriteLine("Downloading $Asset")
    Invoke-WebRequest -UseBasicParsing "$Release/SHA256SUMS" -OutFile $Manifest
    Invoke-WebRequest -UseBasicParsing "$Release/$Asset" -OutFile $Archive
    $Pattern = '^([a-fA-F0-9]{64})[ \t]+\*?' + [Regex]::Escape($Asset) + '$'
    $Hashes = @(Get-Content -LiteralPath $Manifest | ForEach-Object {
        $Digest = [Regex]::Match($_, $Pattern)
        if ($Digest.Success) { $Digest.Groups[1].Value }
    })
    if ($Hashes.Count -ne 1) { throw "Missing or invalid SHA-256 for $Asset" }
    if ((Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash -ine $Hashes[0]) {
        throw "SHA-256 mismatch for $Asset"
    }

    $Package = Join-Path $Stage 'package'
    Expand-Archive -LiteralPath $Archive -DestinationPath $Package
    $Binary = Join-Path $Package 'pdf-structure.exe'
    if (-not (Test-Path -LiteralPath $Binary -PathType Leaf)) { throw "Missing executable in $Asset" }
    New-Item -Path $InstallDir -ItemType Directory -Force | Out-Null
    Get-ChildItem -LiteralPath $Package | Where-Object { $_.Name -ne 'pdf-structure.exe' } | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $InstallDir -Force -Recurse
    }
    Copy-Item -LiteralPath $Binary -Destination $InstallDir -Force
    [Console]::Error.WriteLine("Installed $(Join-Path $InstallDir 'pdf-structure.exe')")
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
