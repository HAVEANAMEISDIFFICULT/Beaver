param(
    [ValidateSet("release", "debug")]
    [string]$Profile = "release",
    [switch]$SkipBuild,
    [switch]$Locked,
    [string]$Version = "0.1.0",
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

if (-not $SkipBuild) {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    $BuildArgs = @("build", "--workspace")
    if ($Profile -eq "release") {
        $BuildArgs += "--release"
    }
    if ($Locked) {
        $BuildArgs += "--locked"
    }
    & cargo @BuildArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build 失败 (exit=$LASTEXITCODE)"
    }
}

$BinDir = Join-Path $RepoRoot "target\$Profile"
$OutPath = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RepoRoot $OutDir }
$StageDir = Join-Path $OutPath "Beaver-v$Version-win64-portable"
$ZipPath = Join-Path $OutPath "Beaver-v$Version-win64-portable.zip"

if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

# 1. 复制 5 个核心可执行文件
$Bins = @(
    "beaver-app.exe",
    "beaver-player.exe",
    "beaver-cache-cleaner.exe",
    "beaver-crash.exe",
    "beaver-updater.exe"
)
foreach ($b in $Bins) {
    $src = Join-Path $BinDir $b
    if (-not (Test-Path $src)) {
        throw "缺少可执行文件: $src"
    }
    Copy-Item $src -Destination (Join-Path $StageDir $b) -Force
}

# 2. 复制 libmpv-2.dll（LGPL 动态链接）
$MpvCandidates = @(
    (Join-Path $RepoRoot "runtime\libmpv-2.dll"),
    (Join-Path $BinDir "libmpv-2.dll")
)
$MpvSrc = $MpvCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $MpvSrc) {
    throw "未找到 libmpv-2.dll（已搜索 runtime\ 与 target\$Profile\）"
}
Copy-Item $MpvSrc -Destination (Join-Path $StageDir "libmpv-2.dll") -Force

# 3. 复制着色器与外调 Lua 脚本
$AssetsDst = Join-Path $StageDir "assets"
New-Item -ItemType Directory -Force -Path $AssetsDst | Out-Null
if (Test-Path (Join-Path $RepoRoot "assets\shaders")) {
    Copy-Item (Join-Path $RepoRoot "assets\shaders") -Destination (Join-Path $AssetsDst "shaders") -Recurse -Force
}
if (Test-Path (Join-Path $RepoRoot "assets\scripts")) {
    Copy-Item (Join-Path $RepoRoot "assets\scripts") -Destination (Join-Path $AssetsDst "scripts") -Recurse -Force
}
if (Test-Path (Join-Path $RepoRoot "assets\icons")) {
    Copy-Item (Join-Path $RepoRoot "assets\icons") -Destination (Join-Path $AssetsDst "icons") -Recurse -Force
}

# 4. 生成文档、LGPL 合规说明与默认空便携 data\ 目录
Copy-Item (Join-Path $RepoRoot "README.md") -Destination (Join-Path $StageDir "README.md") -Force
$LgplNote = @"
Beaver 使用 libmpv-2.dll 动态加载方式（LGPL v2.1+ 协议）。
您可以自由将本目录下的 libmpv-2.dll 替换为任意兼容 ABI 的新版构建。
Anime4K 着色器遵循 MIT 协议。
"@
Set-Content -Path (Join-Path $StageDir "LICENSE-LGPL-libmpv.txt") -Value $LgplNote -Encoding UTF8
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "data") | Out-Null

# 5. 压缩为便携 Zip 并输出无 BOM 的 SHA256SUMS.txt
Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -Force
$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLower()
$ZipName = [System.IO.Path]::GetFileName($ZipPath)
$ShaPath = Join-Path $OutPath "SHA256SUMS.txt"
$Utf8NoBom = New-Object System.Text.UTF8Encoding $false
[System.IO.File]::WriteAllText($ShaPath, "$Hash  $ZipName`n", $Utf8NoBom)
Write-Host "PACKAGED=$ZipPath"
Write-Host "SHA256=$Hash"
Write-Host "SHA256SUMS=$ShaPath"
Write-Host "SIZE_BYTES=$((Get-Item $ZipPath).Length)"
