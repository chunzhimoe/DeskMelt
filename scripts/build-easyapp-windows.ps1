<#
.SYNOPSIS
    Native Windows x64 build and packaging script for EasyApp / DeskMelt
    (targets Windows 10 Enterprise LTSC 2021 Build 19044+ and Windows 11 x64).

.DESCRIPTION
    Performs preflight checks for Cargo, Rust, and x86_64-pc-windows-msvc,
    runs workspace unit tests, builds release executables for:
      - deskmelt-server-win   -> deskmelt-server.exe
      - deskmelt-client-win   -> deskmelt.exe
      - deskmelt-input-service -> deskmelt-input-service.exe
      - deskmelt-mcp          -> deskmelt-mcp.exe
    Packages portable .zip archives, and when NSIS (makensis) is installed,
    downloads & SHA-256 verifies WinSparkle.dll and builds NSIS installers
    using packaging/windows/deskmelt.nsi.

.EXAMPLE
    .\scripts\build-easyapp-windows.ps1
    .\scripts\build-easyapp-windows.ps1 -SkipHardwareVideoTests -OutputDir dist\easyapp-windows
    .\scripts\build-easyapp-windows.ps1 -SkipTests -SkipInstaller
#>

[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [ValidateSet("release", "debug")]
    [string]$Profile = "release",
    [switch]$SkipTests,
    [switch]$SkipHardwareVideoTests,
    [switch]$SkipInstaller,
    [switch]$Help
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ($Help) {
    Get-Help $MyInvocation.MyCommand.Path -Detailed
    exit 0
}

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path
$RustDir = Join-Path $RepoRoot "Apps\DeskMeltRust"
$CargoToml = Join-Path $RustDir "Cargo.toml"
$NsiScript = Join-Path $RepoRoot "packaging\windows\deskmelt.nsi"
$Target = "x86_64-pc-windows-msvc"

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $RepoRoot "dist\easyapp-windows"
} elseif (-not [System.IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir = Join-Path (Get-Location).Path $OutputDir
}

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [string]$WorkingDirectory = $RepoRoot
    )
    Push-Location $WorkingDirectory
    try {
        & $FilePath @Arguments
        if ($LASTEXITCODE -ne 0) {
            throw "Command failed with exit code ${LASTEXITCODE}: $FilePath $($Arguments -join ' ')"
        }
    } finally {
        Pop-Location
    }
}

function Find-Makensis {
    $cmd = Get-Command makensis -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    $candidates = @()
    if (-not [string]::IsNullOrWhiteSpace(${env:ProgramFiles(x86)})) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} "NSIS\makensis.exe")
    }
    if (-not [string]::IsNullOrWhiteSpace($env:ProgramFiles)) {
        $candidates += (Join-Path $env:ProgramFiles "NSIS\makensis.exe")
    }
    $candidates += @(
        "C:\Program Files (x86)\NSIS\makensis.exe",
        "C:\Program Files\NSIS\makensis.exe"
    )
    foreach ($candidate in $candidates) {
        if (-not [string]::IsNullOrWhiteSpace($candidate) -and (Test-Path $candidate)) {
            return $candidate
        }
    }
    return $null
}

Write-Host "==> [1/6] Preflight checks..."
foreach ($tool in @("cargo", "rustc")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "Required tool '$tool' not found in PATH. Install Rust via https://rustup.rs/ (MSVC toolchain)."
    }
}

$RustcVersion = (& rustc --version).Trim()
$CargoVersion = (& cargo --version).Trim()
Write-Host "    $RustcVersion"
Write-Host "    $CargoVersion"

if (Get-Command rustup -ErrorAction SilentlyContinue) {
    $installedTargets = (& rustup target list --installed) -join "`n"
    if ($installedTargets -notmatch [regex]::Escape($Target)) {
        Write-Host "    Adding Rust target $Target..."
        Invoke-Checked -FilePath "rustup" -Arguments @("target", "add", $Target)
    }
}

$VersionMatch = Select-String -Path $CargoToml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $VersionMatch) {
    throw "Could not read workspace version from $CargoToml"
}
$Version = $VersionMatch.Matches[0].Groups[1].Value
Write-Host "    Version: $Version | Target: $Target | Profile: $Profile"

$MakensisPath = Find-Makensis
if ($MakensisPath) {
    Write-Host "    NSIS: $MakensisPath"
} else {
    Write-Host "    NSIS: not installed (portable .zip archives will still be created; install via 'choco install nsis' or 'winget install NSIS.NSIS' for .exe installers)."
}

if (-not $SkipTests) {
    Write-Host "==> [2/6] Running Rust workspace tests (cargo test --workspace --locked)..."
    $testArgs = @("test", "--workspace", "--locked", "--no-fail-fast")
    if ($SkipHardwareVideoTests) {
        # Hosted CI VMs lack a hardware video processor and HEVC decoder (matches automated-tests.yml).
        $testArgs += @(
            "--",
            "--skip", "native_decoder_shows_each_windows_encoder_fixture_at_its_size",
            "--skip", "native_video_processor_uses_content_crop_and_top_left_destination_at_each_dpi"
        )
    }
    Invoke-Checked -FilePath "cargo" -Arguments $testArgs -WorkingDirectory $RustDir
} else {
    Write-Host "==> [2/6] Skipping tests (-SkipTests)."
}

Write-Host "==> [3/6] Building Windows x64 binaries ($Target, $Profile)..."
$Products = @(
    @{ Package = "deskmelt-server-win";    Bin = "deskmelt-server" },
    @{ Package = "deskmelt-client-win";    Bin = "deskmelt" },
    @{ Package = "deskmelt-input-service"; Bin = "deskmelt-input-service" },
    @{ Package = "deskmelt-mcp";           Bin = "deskmelt-mcp" }
)

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$BinStage = Join-Path $OutputDir "executables"
New-Item -ItemType Directory -Force -Path $BinStage | Out-Null

foreach ($item in $Products) {
    $buildArgs = @("build", "--locked", "--target", $Target, "-p", $item.Package, "--bin", $item.Bin)
    if ($Profile -eq "release") {
        $buildArgs += "--release"
    }
    Write-Host "    Building $($item.Package) -> $($item.Bin).exe..."
    Invoke-Checked -FilePath "cargo" -Arguments $buildArgs -WorkingDirectory $RustDir

    $builtExe = Join-Path $RustDir "target\$Target\$Profile\$($item.Bin).exe"
    if (-not (Test-Path $builtExe)) {
        throw "Expected binary not found: $builtExe"
    }
    Copy-Item -Force $builtExe (Join-Path $BinStage "$($item.Bin).exe")
}

Write-Host "==> [4/6] Packaging portable .zip archives..."
function New-PortableZip {
    param(
        [string]$ArchiveName,
        [string[]]$ExeNames
    )
    $stage = Join-Path $env:TEMP ("easyapp-portable-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    try {
        foreach ($exe in $ExeNames) {
            Copy-Item -Force (Join-Path $BinStage $exe) (Join-Path $stage $exe)
        }
        Copy-Item -Force (Join-Path $RepoRoot "LICENSE") (Join-Path $stage "LICENSE.txt")
        Copy-Item -Force (Join-Path $RepoRoot "THIRD_PARTY_NOTICES.md") (Join-Path $stage "THIRD_PARTY_NOTICES.md")

        $zipPath = Join-Path $OutputDir $ArchiveName
        if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
        Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zipPath -CompressionLevel Optimal
        Write-Host "    Created $zipPath"
    } finally {
        Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
    }
}

New-PortableZip -ArchiveName "EasyApp-DeskMelt-Server-$Version-windows-x64-portable.zip" `
    -ExeNames @("deskmelt-server.exe", "deskmelt-input-service.exe")
New-PortableZip -ArchiveName "EasyApp-DeskMelt-Client-$Version-windows-x64-portable.zip" `
    -ExeNames @("deskmelt.exe", "deskmelt-mcp.exe")
New-PortableZip -ArchiveName "EasyApp-DeskMelt-All-$Version-windows-x64-portable.zip" `
    -ExeNames @("deskmelt-server.exe", "deskmelt-input-service.exe", "deskmelt.exe", "deskmelt-mcp.exe")

if (-not $SkipInstaller -and $MakensisPath) {
    Write-Host "==> [5/6] Building NSIS installers using packaging/windows/deskmelt.nsi..."
    # Keep WinSparkle version & SHA-256 in sync with scripts/build-windows-installer.sh.
    $WinSparkleVersion = "0.9.4"
    $WinSparkleSha256 = "6037df37fc263bd1650a1c4949681a9d40ffe991d01f35892a406cb5d103c976"
    $CacheDir = Join-Path $env:LOCALAPPDATA "DeskMelt\build-cache\winsparkle"
    New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null
    $WinSparkleZip = Join-Path $CacheDir "WinSparkle-$WinSparkleVersion.zip"

    $needsDownload = $true
    if (Test-Path $WinSparkleZip) {
        $existingHash = (Get-FileHash -Algorithm SHA256 -Path $WinSparkleZip).Hash.ToLowerInvariant()
        if ($existingHash -eq $WinSparkleSha256) {
            $needsDownload = $false
        }
    }
    if ($needsDownload) {
        $url = "https://github.com/vslavik/winsparkle/releases/download/v$WinSparkleVersion/WinSparkle-$WinSparkleVersion.zip"
        Write-Host "    Downloading WinSparkle $WinSparkleVersion..."
        Invoke-WebRequest -Uri $url -OutFile $WinSparkleZip -UseBasicParsing
        $downloadedHash = (Get-FileHash -Algorithm SHA256 -Path $WinSparkleZip).Hash.ToLowerInvariant()
        if ($downloadedHash -ne $WinSparkleSha256) {
            Remove-Item -Force $WinSparkleZip -ErrorAction SilentlyContinue
            throw "WinSparkle-$WinSparkleVersion.zip SHA-256 mismatch: expected $WinSparkleSha256, got $downloadedHash"
        }
    }

    $nsisWork = Join-Path $env:TEMP ("easyapp-nsis-" + [System.Guid]::NewGuid().ToString("N"))
    $extractDir = Join-Path $nsisWork "winsparkle"
    $filesDir = Join-Path $nsisWork "files"
    New-Item -ItemType Directory -Force -Path $extractDir, $filesDir | Out-Null
    try {
        Expand-Archive -Path $WinSparkleZip -DestinationPath $extractDir -Force
        $winSparkleDll = Join-Path $extractDir "WinSparkle-$WinSparkleVersion\x64\Release\WinSparkle.dll"
        if (-not (Test-Path $winSparkleDll)) {
            throw "WinSparkle.dll not found in extracted archive: $winSparkleDll"
        }
        Copy-Item -Force $winSparkleDll (Join-Path $filesDir "WinSparkle.dll")
        foreach ($exe in @("deskmelt-server.exe", "deskmelt-input-service.exe", "deskmelt.exe", "deskmelt-mcp.exe")) {
            Copy-Item -Force (Join-Path $BinStage $exe) (Join-Path $filesDir $exe)
        }

        # packaging/windows/deskmelt.nsi uses POSIX '/' path separators inside "${ROOT}/..." and "${FILES}/..."
        # because upstream scripts/build-windows-installer.sh runs makensis on macOS/Linux. Native Windows
        # makensis.exe splits File paths on '\' only, so normalize those paths to '\' in a temporary UTF-8+BOM
        # copy (preserving SimpChinese/Japanese LangStrings without modifying the tracked .nsi file).
        $nsiRaw = [System.IO.File]::ReadAllText($NsiScript, [System.Text.UTF8Encoding]::new($false))
        $nsiWin = [regex]::Replace($nsiRaw, '"(\$\{(?:ROOT|FILES)\}/[^"]+)"', {
            param($m)
            '"' + ($m.Groups[1].Value -replace '/', '\') + '"'
        })
        $winNsiScript = Join-Path $nsisWork "deskmelt.nsi"
        [System.IO.File]::WriteAllText($winNsiScript, $nsiWin, [System.Text.UTF8Encoding]::new($true))

        $serverInstaller = Join-Path $OutputDir "DeskMelt-Server-$Version-windows-x64-setup.exe"
        $clientInstaller = Join-Path $OutputDir "DeskMelt-$Version-windows-x64-setup.exe"

        Write-Host "    Creating $serverInstaller..."
        Invoke-Checked -FilePath $MakensisPath -Arguments @(
            "-V2", "-WX",
            "-DNAME=DeskMelt Server",
            "-DEXE=deskmelt-server.exe",
            "-DSERVICE=deskmelt-input-service.exe",
            "-DVERSION=$Version",
            "-DFILES=$filesDir",
            "-DROOT=$RepoRoot",
            "-DOUTPUT=$serverInstaller",
            $winNsiScript
        )

        Write-Host "    Creating $clientInstaller..."
        Invoke-Checked -FilePath $MakensisPath -Arguments @(
            "-V2", "-WX",
            "-DNAME=DeskMelt",
            "-DEXE=deskmelt.exe",
            "-DMCP=deskmelt-mcp.exe",
            "-DVERSION=$Version",
            "-DFILES=$filesDir",
            "-DROOT=$RepoRoot",
            "-DOUTPUT=$clientInstaller",
            $winNsiScript
        )
    } finally {
        Remove-Item -Recurse -Force $nsisWork -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "==> [5/6] Skipping NSIS installer generation (NSIS unavailable or -SkipInstaller set)."
}

Write-Host "==> [6/6] Writing SHA256SUMS.txt..."
$checksumLines = @()
Get-ChildItem -Path $OutputDir -File | Where-Object { $_.Extension -in @(".zip", ".exe") } | Sort-Object Name | ForEach-Object {
    $hash = (Get-FileHash -Algorithm SHA256 -Path $_.FullName).Hash.ToLowerInvariant()
    $checksumLines += "$hash  $($_.Name)"
}
Set-Content -Path (Join-Path $OutputDir "SHA256SUMS.txt") -Value $checksumLines -Encoding UTF8

Write-Host "==> Windows build complete. Artifacts in ${OutputDir}:"
Get-ChildItem -Path $OutputDir -File | Format-Table Name, Length, LastWriteTime -AutoSize
