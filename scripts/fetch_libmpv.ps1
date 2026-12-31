param(
    [switch]$Force,
    [string]$OutPath = "runtime\libmpv-2.dll"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TargetPath = if ([System.IO.Path]::IsPathRooted($OutPath)) {
    $OutPath
} else {
    Join-Path $RepoRoot $OutPath
}

if ((Test-Path $TargetPath) -and (-not $Force)) {
    $existing = Get-Item $TargetPath
    Write-Host "libmpv-2.dll already exists: $($existing.FullName) ($($existing.Length) bytes)"
    exit 0
}

$TargetDir = Split-Path -Parent $TargetPath
if (-not (Test-Path $TargetDir)) {
    New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
}

$Headers = @{
    "User-Agent" = "Beaver-CI"
    "Accept"     = "application/vnd.github+json"
}
if (-not [string]::IsNullOrWhiteSpace($env:GITHUB_TOKEN)) {
    $Headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
}

$Sources = @(
    @{
        Repo    = "zhongfly/mpv-winbuild"
        Pattern = "^mpv-dev-lgpl-x86_64-\d+.*\.7z$"
    },
    @{
        Repo    = "shinchiro/mpv-winbuild-cmake"
        Pattern = "^mpv-dev-x86_64-\d+.*\.7z$"
    }
)

$SelectedAsset = $null
$SelectedRepo = $null
$Errors = @()

foreach ($src in $Sources) {
    $apiUrl = "https://api.github.com/repos/$($src.Repo)/releases/latest"
    try {
        Write-Host "Checking latest release from $($src.Repo) ..."
        $release = Invoke-RestMethod -Uri $apiUrl -Headers $Headers -TimeoutSec 30
        $asset = $release.assets |
            Where-Object { $_.name -match $src.Pattern -and $_.name -notmatch "-v3-" } |
            Select-Object -First 1
        if ($null -ne $asset) {
            $SelectedAsset = $asset
            $SelectedRepo = $src.Repo
            break
        }
        $Errors += "$($src.Repo): no matching asset found for pattern $($src.Pattern)"
    } catch {
        $Errors += "$($src.Repo): $($_.Exception.Message)"
    }
}

if ($null -eq $SelectedAsset) {
    $detail = $Errors -join "; "
    throw "Failed to resolve libmpv-2.dll release asset. Details: $detail"
}

$SevenZip = $null
$cmd7z = Get-Command "7z" -ErrorAction SilentlyContinue
if ($null -ne $cmd7z) {
    $SevenZip = $cmd7z.Source
} elseif (Test-Path "C:\Program Files\7-Zip\7z.exe") {
    $SevenZip = "C:\Program Files\7-Zip\7z.exe"
} else {
    throw "7z executable not found in PATH or C:\Program Files\7-Zip\7z.exe"
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("beaver_libmpv_" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $ArchivePath = Join-Path $TempDir $SelectedAsset.name
    $ExtractDir = Join-Path $TempDir "extract"
    New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null

    Write-Host "Downloading $($SelectedAsset.name) from $SelectedRepo ..."
    $dlHeaders = @{ "User-Agent" = "Beaver-CI" }
    if (-not [string]::IsNullOrWhiteSpace($env:GITHUB_TOKEN)) {
        $dlHeaders["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
    }
    Invoke-WebRequest -Uri $SelectedAsset.browser_download_url -Headers $dlHeaders -OutFile $ArchivePath -UseBasicParsing -TimeoutSec 300

    Write-Host "Extracting archive with $SevenZip ..."
    & $SevenZip x -y "-o$ExtractDir" $ArchivePath | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "7z extraction failed (exit=$LASTEXITCODE)"
    }

    $DllFile = Get-ChildItem -Path $ExtractDir -Recurse -File -Filter "libmpv-2.dll" | Select-Object -First 1
    if ($null -eq $DllFile) {
        throw "libmpv-2.dll not found inside $($SelectedAsset.name)"
    }
    if ($DllFile.Length -le 5MB) {
        throw "Extracted libmpv-2.dll is unexpectedly small ($($DllFile.Length) bytes)"
    }

    Copy-Item -Path $DllFile.FullName -Destination $TargetPath -Force
    $finalItem = Get-Item $TargetPath
    Write-Host "LIBMPV_READY=$($finalItem.FullName)"
    Write-Host "LIBMPV_SIZE_BYTES=$($finalItem.Length)"
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
