param(
    [string]$LibMpv = "Xlite-Player\libmpv-2.dll"
)

$ErrorActionPreference = "Stop"
$ExpectedLibMpvSha256 = "0cdea144d82472c0fa7b74e6184d30cbea123d2bcad9f4f8dec9bded4fccb62a"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$NativeDir = Join-Path $RepoRoot "native"
$DistDir = Join-Path $RepoRoot "dist"
$StageDir = Join-Path $DistDir "stage"

function Fail([string]$Message) {
    Write-Error $Message
    exit 1
}

# 1. Require a clean tree.
$dirty = & git -C $RepoRoot status --porcelain
if ($LASTEXITCODE -ne 0) { Fail "git status failed." }
if ($dirty) { Fail "Working tree is not clean. Commit or remove changes before releasing." }

# 2. Test and build the release binary.
Push-Location $NativeDir
try {
    & cargo test
    if ($LASTEXITCODE -ne 0) { Fail "cargo test failed." }
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { Fail "cargo build --release failed." }
} finally {
    Pop-Location
}

$ExeSource = Join-Path $NativeDir "target\release\xlite-player.exe"
if (-not (Test-Path $ExeSource -PathType Leaf)) { Fail "Release exe not found: $ExeSource" }

if (-not [System.IO.Path]::IsPathRooted($LibMpv)) {
    $LibMpvPath = Join-Path $RepoRoot $LibMpv
} else {
    $LibMpvPath = $LibMpv
}
if (-not (Test-Path $LibMpvPath -PathType Leaf)) { Fail "libmpv-2.dll not found: $LibMpvPath" }

# 4. Verify libmpv before staging.
$actualHash = (Get-FileHash -Algorithm SHA256 -Path $LibMpvPath).Hash.ToLowerInvariant()
if ($actualHash -ne $ExpectedLibMpvSha256) {
    Fail "libmpv-2.dll SHA-256 mismatch. Expected $ExpectedLibMpvSha256, got $actualHash"
}

# 3. Recreate dist\stage with the bundled files only.
if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
Copy-Item $ExeSource (Join-Path $StageDir "Xlite Player.exe")
Copy-Item $LibMpvPath (Join-Path $StageDir "libmpv-2.dll")
Copy-Item (Join-Path $RepoRoot "README.md") (Join-Path $StageDir "README.md")
Copy-Item (Join-Path $RepoRoot "LICENSE") (Join-Path $StageDir "LICENSE")
Copy-Item (Join-Path $RepoRoot "THIRD_PARTY_NOTICES.md") (Join-Path $StageDir "THIRD_PARTY_NOTICES.md")
Copy-Item (Join-Path $RepoRoot "LICENSES") (Join-Path $StageDir "LICENSES") -Recurse

# 5. Read version from Cargo.toml and compile the installer.
$cargoToml = Get-Content (Join-Path $NativeDir "Cargo.toml") -Raw
$match = [regex]::Match($cargoToml, '(?m)^\s*version\s*=\s*"([^"]+)"')
if (-not $match.Success) { Fail "Could not read version from native/Cargo.toml" }
$version = $match.Groups[1].Value

$isccCandidates = @()
$cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
if ($cmd) { $isccCandidates += $cmd.Source }
$isccCandidates += @(
    (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
    (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe")
)
$iscc = $isccCandidates | Where-Object { $_ -and (Test-Path $_ -PathType Leaf) } | Select-Object -First 1
if (-not $iscc) { Fail "ISCC.exe (Inno Setup 6) was not found." }

Push-Location $PSScriptRoot
try {
    & $iscc "/DMyAppVersion=$version" "xlite.iss"
    if ($LASTEXITCODE -ne 0) { Fail "ISCC failed." }
} finally {
    Pop-Location
}

# 6. Write checksums for staged files and generated installer(s).
$checksumLines = @()
$installerFiles = Get-ChildItem -Path $DistDir -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name
foreach ($file in $installerFiles) {
    $hash = (Get-FileHash -Algorithm SHA256 -Path $file.FullName).Hash.ToUpperInvariant()
    $checksumLines += "$hash  $($file.Name)"
}
$stageFiles = Get-ChildItem -Path $StageDir -Recurse -File | Sort-Object FullName
foreach ($file in $stageFiles) {
    $relative = $file.FullName.Substring($DistDir.Length + 1).Replace('\', '/')
    $hash = (Get-FileHash -Algorithm SHA256 -Path $file.FullName).Hash.ToUpperInvariant()
    $checksumLines += "$hash  $relative"
}
Set-Content -Path (Join-Path $DistDir "SHA256SUMS.txt") -Value $checksumLines -Encoding ASCII

Write-Host "Release $version built:"
foreach ($file in $installerFiles) {
    Write-Host ("  {0} ({1} bytes)" -f $file.FullName, $file.Length)
}
Write-Host ("Checksums: {0}" -f (Join-Path $DistDir "SHA256SUMS.txt"))
