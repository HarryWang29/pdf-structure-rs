$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Version = '0.1.0'
$Repo = if ($env:PDF_STRUCTURE_REPO) { $env:PDF_STRUCTURE_REPO } else { 'HarryWang29/pdf-structure-rs' }

if ($env:PDF_STRUCTURE_BIN -and (Test-Path -LiteralPath $env:PDF_STRUCTURE_BIN -PathType Leaf)) {
    $Provided = (Get-Item -LiteralPath $env:PDF_STRUCTURE_BIN).FullName
    & $Provided @args
    exit $LASTEXITCODE
}
$Installed = Get-Command pdf-structure.exe -CommandType Application -ErrorAction SilentlyContinue
if ($Installed) {
    $InstalledVersion = & $Installed.Source --version 2>$null
    if ($LASTEXITCODE -eq 0 -and $InstalledVersion -ceq "pdf-structure $Version") {
        & $Installed.Source @args
        exit $LASTEXITCODE
    }
}

$Cache = if ($env:PDF_STRUCTURE_CACHE_DIR) { $env:PDF_STRUCTURE_CACHE_DIR } else { Join-Path $HOME '.cache/pdf-structure' }
$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath((Join-Path $Cache 'bin'))
$VersionDir = Join-Path $BinDir "v$Version"
$Binary = Join-Path $VersionDir 'pdf-structure.exe'
if (Test-Path -LiteralPath $Binary -PathType Leaf) {
    & $Binary @args
    exit $LASTEXITCODE
}

$Architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($Architecture -ne 'AMD64') { throw "Unsupported Windows architecture: $Architecture" }
$Asset = "pdf-structure-v${Version}-x86_64-pc-windows-msvc.zip"
$Release = "https://github.com/$Repo/releases/download/v$Version"
$Stage = Join-Path $BinDir ('.download-' + [Guid]::NewGuid().ToString('N'))
New-Item -Path $Stage -ItemType Directory -Force | Out-Null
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
    if (-not (Test-Path -LiteralPath (Join-Path $Package 'pdf-structure.exe') -PathType Leaf)) {
        throw "Missing executable in $Asset"
    }
    try {
        [IO.Directory]::Move($Package, $VersionDir)
    } catch [IO.IOException] {
        if (-not (Test-Path -LiteralPath $Binary -PathType Leaf)) { throw }
    }
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}

& $Binary @args
exit $LASTEXITCODE
