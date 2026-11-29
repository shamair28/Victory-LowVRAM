<#
.SYNOPSIS
    VIctory Low-VRAM Portable Launcher & Working Environment (AMD RDNA 2 / 8-12 GB VRAM Edition)
.DESCRIPTION
    Self-contained portable launcher with full feature parity to the multi-launcher:
    - Interactive menu + non-interactive CLI mode (-Action launch|build|warm|saves|backup-saves|import-ps5)
    - Fast (VICTORY_RELAY=2) and Sync/No-Relay (VICTORY_RELAY=0) launch modes
    - OFFICIAL TESTING PRESET ([M]) applying exact tuned settings in one keypress
    - Compiler dependency checker & guided installer (Rust 1.98.1 + MSVC Build Tools)
    - Build / Re-Build victory.exe from .\src\ with stale-source detection
    - Portable victory.toml generation & GTA VI game_dir linking
    - Offline shader pre-warming (victory shaders --jobs N shaders.rpf)
    - Full Portable Save Manager (snapshots, restore, PS5 save import via bundled ztrx-ps5-save-import
      with pure-PowerShell SLAYER1/ASAV fallback, and optional pull/sync with AppData installs)
    - All tuning toggles: Console (Series S / X), Display, Render Scale, Upscaler (FSR4/FSR3/OWN),
      FSR 3.1 Frame Generation 2x, Renderer Ports (CPU/FULL/OFF), Ambient (Dynamic 0.8+Air / Constant 0.2),
      HeapSyncIdle, SafeMode, IJKL Camera Controls, SaveMod Patch, and Save-Safe Trainer + F1 Status HUD
#>
[CmdletBinding()]
param(
    [ValidateSet('', 'menu', 'launch', 'build', 'warm', 'warm-psos', 'saves', 'backup-saves', 'import-ps5', 'import-appdata')]
    [string]$Action = 'menu',
    [string]$Source = '',
    [string]$Name = '',
    [switch]$AutoLaunch,
    [switch]$NoRelay,
    [switch]$Force,
    [ValidateSet('', 'series-x', 'series-s')]
    [string]$Console = '',
    [string]$Display = '',
    [string]$Scale = '',
    [ValidateSet('', 'own', 'fsr4', 'fsr3')]
    [string]$Upscaler = '',
    [ValidateSet('', 'off', 'cpu', 'full')]
    [string]$Ports = '',
    [switch]$SaveMod,
    [switch]$Ijkl,
    [switch]$NeutralAmbient,
    [switch]$HeapSyncIdle,
    [Alias('SafeXtx')]
    [switch]$SafeMode,
    [switch]$FrameGen,
    [switch]$MemoryStack,
    [switch]$Trainer,
    [int]$TrainerCash = 0,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$ScriptBound = @{} + $PSBoundParameters

$ScriptDir      = Split-Path -Parent $MyInvocation.MyCommand.Path
$ParentDir      = Split-Path -Parent $ScriptDir
if (Test-Path (Join-Path $ScriptDir 'src\Cargo.toml')) {
    # Self-contained portable folder layout
    $PortableRoot = $ScriptDir
    $SrcDir       = Join-Path $PortableRoot 'src'
    $RuntimeRoot  = $PortableRoot
} elseif (Test-Path (Join-Path $ParentDir 'Cargo.toml')) {
    # Source git checkout (scripts\Launch-VIctory.ps1): keep runtime cache/data outside .victory-root
    $PortableRoot = $ParentDir
    $SrcDir       = $ParentDir
    $RuntimeRoot  = Join-Path $env:LOCALAPPDATA 'Victory-LowVRAM'
} else {
    $PortableRoot = $ScriptDir
    $SrcDir       = $ScriptDir
    $RuntimeRoot  = Join-Path $env:LOCALAPPDATA 'Victory-LowVRAM'
}
$BinDir         = Join-Path $PortableRoot 'bin'
$SrcRelease     = Join-Path $SrcDir 'target\release\victory.exe'
$BinExe         = if (Test-Path (Join-Path $BinDir 'victory.exe')) { Join-Path $BinDir 'victory.exe' } else { $SrcRelease }
$FsrDir         = Join-Path $PortableRoot 'fsr'
$CacheDir       = Join-Path $RuntimeRoot 'cache'
$DataDir        = Join-Path $RuntimeRoot 'data'
$LogDir         = Join-Path $RuntimeRoot 'logs'
$BackupRoot     = Join-Path $RuntimeRoot 'save-backups'
$ConfigFile     = Join-Path $RuntimeRoot 'victory.toml'
$SettingsFile   = Join-Path $RuntimeRoot 'launcher-settings.json'

$TitleId           = '7952987A'
$PortableSaveDir   = Join-Path $DataDir $TitleId
$DefaultSavePatch  = '0x28d0d60=31c0c3:ffc9f7c1f7ffffff0f94c0c3'
$PinnedToolchain   = '1.98.1'
$BuildArgs         = @('build', '--release', '--locked', '-p', 'victory')

$ConsoleModes  = @('series-s', 'series-x')
$RenderScales  = @('0.67', '0.6', '0.5', '0.75', '1.0', '0.334')
$UpscalerModes = @('fsr4', 'fsr3', 'own')
$DisplayModes       = @('1920x1080', '1280x720', '2560x1440', '3840x2160')
$PortsModes         = @('cpu', 'full', 'off')
$TrainerCashChoices = @('250000', '500000', '1000000', '5000', '20000', '50000', '100000')

# Locate bundled ztrx-ps5-save-import (or sibling fallback if running beside parent folder)
$Ps5ImporterCandidates = @(
    (Join-Path $PortableRoot 'tools\ztrx-ps5-save-import\Import-PS5Save.ps1'),
    (Join-Path (Split-Path $PortableRoot -Parent) 'ztrx-ps5-save-import\Import-PS5Save.ps1')
)
$Ps5ImporterScript = ($Ps5ImporterCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1)

# Default settings: Official Testing Preset (Series S + FSR4 PC @ 0.67 + FG2x + CPU Ports + Trainer ON)
$State = [ordered]@{
    gameDir        = ''
    consoleMode    = 'series-s'
    displayMode    = '1920x1080'
    renderScale    = '0.67'
    upscalerMode   = 'fsr4'
    portsMode      = 'cpu'
    saveModOn      = $true
    ijklOn         = $true
    neutralAmbient = $false
    heapSyncIdle   = $false
    safeMode       = $false
    frameGenOn     = $true
    memoryStackOn  = $false
    trainerOn      = $true
    trainerCash    = '250000'
}

function Reset-OfficialTestingPreset {
    param([switch]$WithMemoryPatch)
    $State.consoleMode    = 'series-s'
    $State.displayMode    = '1920x1080'
    $State.renderScale    = '0.67'
    $State.upscalerMode   = 'fsr4'
    $State.portsMode      = 'cpu'
    $State.saveModOn      = $true
    $State.ijklOn         = $true
    $State.neutralAmbient = $false
    $State.heapSyncIdle   = $false
    $State.safeMode       = $false
    $State.frameGenOn     = $true
    $State.memoryStackOn  = [bool]$WithMemoryPatch
    $State.trainerOn      = $true
    $State.trainerCash    = '250000'
    Save-Settings
    if ($WithMemoryPatch) {
        Write-Host "`nApplied OFFICIAL TESTING BUILD WITH MEMORY PATCH (Series S, 1920x1080, FSR4 PC @ 0.67, FG2x, CPU Ports, Dynamic 0.8 + Air, SaveMod ON, IJKL ON, Trainer ON @ `$250k + GPU Detile 256MB [V] ON)." -ForegroundColor Cyan
    } else {
        Write-Host "`nApplied OFFICIAL TESTING PRESET (Series S, 1920x1080, FSR4 PC @ 0.67, FG2x, CPU Ports, Dynamic 0.8 + Air, SaveMod ON, IJKL ON, Trainer ON @ `$250k)." -ForegroundColor Magenta
    }
}

function Load-Settings {
    if (Test-Path $SettingsFile) {
        try {
            $raw = Get-Content $SettingsFile -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($raw.gameDir)                          { $State.gameDir        = [string]$raw.gameDir }
            if ($raw.consoleMode -in $ConsoleModes)    { $State.consoleMode    = [string]$raw.consoleMode }
            if ($raw.displayMode -in $DisplayModes)    { $State.displayMode    = [string]$raw.displayMode }
            if ($raw.renderScale -eq '0.59')           { $State.renderScale    = '0.6' }
            elseif ($raw.renderScale -eq '0.333')      { $State.renderScale    = '0.334' }
            elseif ($raw.renderScale -in $RenderScales){ $State.renderScale    = [string]$raw.renderScale }
            if ($raw.upscalerMode -in $UpscalerModes)  { $State.upscalerMode   = [string]$raw.upscalerMode }
            if ($raw.portsMode -in $PortsModes)        { $State.portsMode      = [string]$raw.portsMode }
            if ($null -ne $raw.saveModOn)              { $State.saveModOn      = [bool]$raw.saveModOn }
            if ($null -ne $raw.ijklOn)                 { $State.ijklOn         = [bool]$raw.ijklOn }
            if ($null -ne $raw.neutralAmbient)         { $State.neutralAmbient = [bool]$raw.neutralAmbient }
            if ($null -ne $raw.heapSyncIdle)           { $State.heapSyncIdle   = [bool]$raw.heapSyncIdle }
            if ($null -ne $raw.safeMode)               { $State.safeMode       = [bool]$raw.safeMode }
            if ($null -ne $raw.frameGenOn)             { $State.frameGenOn     = [bool]$raw.frameGenOn }
            if ($null -ne $raw.memoryStackOn)          { $State.memoryStackOn  = [bool]$raw.memoryStackOn }
            if ($null -ne $raw.trainerOn)              { $State.trainerOn      = [bool]$raw.trainerOn }
            if ($raw.trainerCash -and ([int]$raw.trainerCash -gt 0)) { $State.trainerCash = [string]$raw.trainerCash }
        } catch {
            Write-Host "Note: Could not read launcher-settings.json, using defaults." -ForegroundColor DarkYellow
        }
    }

    # Apply any explicit CLI parameter overrides for this invocation
    if ($Console)                                      { $State.consoleMode    = $Console }
    if ($Display -and ($Display -in $DisplayModes))    { $State.displayMode    = $Display }
    if ($Scale   -and ($Scale   -in $RenderScales))    { $State.renderScale    = $Scale }
    if ($Upscaler)                                     { $State.upscalerMode   = $Upscaler }
    if ($Ports)                                        { $State.portsMode      = $Ports }
    if ($ScriptBound.ContainsKey('SaveMod'))        { $State.saveModOn      = [bool]$SaveMod }
    if ($ScriptBound.ContainsKey('Ijkl'))           { $State.ijklOn         = [bool]$Ijkl }
    if ($ScriptBound.ContainsKey('NeutralAmbient')) { $State.neutralAmbient = [bool]$NeutralAmbient }
    if ($ScriptBound.ContainsKey('HeapSyncIdle'))   { $State.heapSyncIdle   = [bool]$HeapSyncIdle }
    if ($ScriptBound.ContainsKey('SafeMode'))       { $State.safeMode       = [bool]$SafeMode }
    if ($ScriptBound.ContainsKey('FrameGen'))       { $State.frameGenOn     = [bool]$FrameGen }
    if ($ScriptBound.ContainsKey('MemoryStack'))    { $State.memoryStackOn  = [bool]$MemoryStack }
    if ($ScriptBound.ContainsKey('Trainer'))        { $State.trainerOn      = [bool]$Trainer }
    if ($TrainerCash -gt 0)                         { $State.trainerCash    = [string]$TrainerCash }
}

function Save-Settings {
    try {
        $State | ConvertTo-Json | Set-Content -Path $SettingsFile -Encoding UTF8
    } catch {}
}

function Write-PortableConfig {
    New-Item -ItemType Directory -Path $CacheDir, $DataDir, $LogDir -Force | Out-Null
    $gDir = $State.gameDir -replace "'", "''"
    $cDir = $CacheDir      -replace "'", "''"
    $dDir = $DataDir       -replace "'", "''"
    $toml = @(
        '# Portable VIctory Low-VRAM configuration (auto-generated by Launch-VIctory.ps1)'
        ''
        '[paths]'
        "game_dir = '$gDir'"
        "cache_dir = '$cDir'"
        "data_dir = '$dDir'"
        ''
        'test_titles = []'
    ) -join "`r`n"
    Set-Content -Path $ConfigFile -Value $toml -Encoding UTF8
}

function Get-VictoryExe {
    if (Test-Path $BinExe)     { return $BinExe }
    if (Test-Path $SrcRelease) { return $SrcRelease }
    return $null
}

function Test-BuildStale {
    $exe = Get-VictoryExe
    if (-not $exe) { return $false }
    $cratesDir = Join-Path $SrcDir 'crates'
    if (-not (Test-Path $cratesDir)) { return $false }
    $exeTime = (Get-Item $exe).LastWriteTime
    $newestSrc = Get-ChildItem $cratesDir -Recurse -File -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newestSrc -and $newestSrc.LastWriteTime -gt $exeTime) { return $true }
    $cargoToml = Join-Path $SrcDir 'Cargo.toml'
    if ((Test-Path $cargoToml) -and ((Get-Item $cargoToml).LastWriteTime -gt $exeTime)) { return $true }
    return $false
}

function Show-Banner {
    Clear-Host
    Write-Host ""
    Write-Host "  __      _______      _                      _                    __      _______            __  __ " -ForegroundColor Magenta
    Write-Host "  \ \    / /_   _|    | |                    | |                   \ \    / /  __ \     /\   |  \/  |" -ForegroundColor Magenta
    Write-Host "   \ \  / /  | |   ___| |_ ___  _ __ _   _   | |     _____      __  \ \  / /| |__) |   /  \  | \  / |" -ForegroundColor Cyan
    Write-Host "    \ \/ /   | |  / __| __/ _ \| '__| | | |  | |    / _ \ \ /\ / /   \ \/ / |  _  /   / /\ \ | |\/| |" -ForegroundColor Cyan
    Write-Host "     \  /   _| |_| (__| || (_) | |  | |_| |  | |___| (_) \ V  V /     \  /  | | \ \  / ____ \| |  | |" -ForegroundColor Yellow
    Write-Host "      \/   |_____|\___|\__\___/|_|   \__, |  |______\___/ \_/\_/       \/   |_|  \_\/_/    \_\_|  |_|" -ForegroundColor Yellow
    Write-Host "                                      __/ |                                                          " -ForegroundColor DarkMagenta
    Write-Host "   ==================================|___/====  PORTABLE WORKING ENVIRONMENT (FSR4 + PORTS)  =======" -ForegroundColor DarkCyan
    Write-Host ""
}

function Refresh-SessionPath {
    $machine  = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $user     = [Environment]::GetEnvironmentVariable('Path', 'User')
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    $parts    = @($cargoBin, $user, $machine) | Where-Object { $_ }
    $env:Path = ($parts -join ';')
}

function Test-CompilerDependencies {
    Refresh-SessionPath
    $hasRustup = [bool](Get-Command rustup -ErrorAction SilentlyContinue)
    $hasCargo  = [bool](Get-Command cargo  -ErrorAction SilentlyContinue)
    $hasPinned = $false
    if ($hasRustup) {
        $tcList = & rustup toolchain list 2>&1 | Out-String
        if ($tcList -match [regex]::Escape($PinnedToolchain)) { $hasPinned = $true }
    }

    $hasMsvc = $false
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path $vswhere) {
        $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
        if ($vsPath) { $hasMsvc = $true }
    }
    if (-not $hasMsvc -and (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
        $hasMsvc = $true
    }

    $hasWinget = [bool](Get-Command winget -ErrorAction SilentlyContinue)
    return [PSCustomObject]@{
        Rustup   = $hasRustup
        Cargo    = $hasCargo
        PinnedTC = $hasPinned
        Msvc     = $hasMsvc
        Winget   = $hasWinget
        AllOk    = ($hasRustup -and $hasCargo -and $hasPinned -and $hasMsvc)
    }
}

function Invoke-DependencyCheckAndInstall {
    Write-Host "`n--- Compiler Dependency Check ---" -ForegroundColor Cyan
    $d = Test-CompilerDependencies
    $fmt = { param($ok, $label) if ($ok) { Write-Host "  [OK]      $label" -ForegroundColor Green } else { Write-Host "  [MISSING] $label" -ForegroundColor Red } }
    & $fmt $d.Rustup   "rustup (Rust toolchain manager)"
    & $fmt $d.Cargo    "cargo (Rust package builder)"
    & $fmt $d.PinnedTC "Rust toolchain $PinnedToolchain (x86_64-pc-windows-msvc)"
    & $fmt $d.Msvc     "Visual Studio C++ Build Tools + Windows SDK (MSVC)"

    if ($d.AllOk) {
        Write-Host "`nAll compiler dependencies are installed and ready!" -ForegroundColor Green
        return $true
    }

    Write-Host ""
    $ans = (Read-Host "Install missing compiler dependencies now? (Y/n)").Trim().ToUpper()
    if ($ans -eq 'N') {
        Write-Host "Skipped installation." -ForegroundColor Yellow
        return $false
    }

    if (-not $d.Rustup -or -not $d.Cargo) {
        if ($d.Winget) {
            Write-Host "`nInstalling Rustup via winget..." -ForegroundColor Cyan
            $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
            & winget install -e --id Rustlang.Rustup --accept-package-agreements --accept-source-agreements
            $ErrorActionPreference = $prev
            Refresh-SessionPath
        } else {
            Write-Host "`nwinget not found. Please install Rustup manually from: https://rustup.rs/" -ForegroundColor Yellow
            return $false
        }
    }

    $d = Test-CompilerDependencies
    if ($d.Rustup -and -not $d.PinnedTC) {
        Write-Host "`nInstalling pinned Rust toolchain $PinnedToolchain (x86_64-pc-windows-msvc)..." -ForegroundColor Cyan
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & rustup toolchain install $PinnedToolchain --profile minimal --target x86_64-pc-windows-msvc
        $ErrorActionPreference = $prev
    }

    if (-not $d.Msvc) {
        if ($d.Winget) {
            Write-Host "`nInstalling Visual Studio 2022 Build Tools (C++ workload + Windows SDK)..." -ForegroundColor Cyan
            Write-Host "This may open a UAC prompt and take a few minutes." -ForegroundColor DarkYellow
            $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
            & winget install -e --id Microsoft.VisualStudio.2022.BuildTools --accept-package-agreements --accept-source-agreements --override "--passive --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
            $ErrorActionPreference = $prev
            Refresh-SessionPath
        } else {
            Write-Host "`nwinget not found. Install Visual Studio Build Tools (Desktop development with C++) from:" -ForegroundColor Yellow
            Write-Host "  https://visualstudio.microsoft.com/visual-cpp-build-tools/" -ForegroundColor Cyan
            return $false
        }
    }

    $d = Test-CompilerDependencies
    if ($d.AllOk) {
        Write-Host "`nAll compiler dependencies verified!" -ForegroundColor Green
        return $true
    }
    Write-Host "`nSome dependencies are still missing. If you just installed Rustup/MSVC, try reopening this launcher." -ForegroundColor Yellow
    return $false
}

function Invoke-BuildVictory([switch]$ForceClean) {
    if (-not (Test-Path (Join-Path $SrcDir 'Cargo.toml'))) {
        Write-Host "`nSource folder missing at $SrcDir" -ForegroundColor Red
        return $false
    }
    $deps = Test-CompilerDependencies
    if (-not $deps.AllOk) {
        Write-Host "`nMissing compiler dependencies detected before build." -ForegroundColor Yellow
        if (-not (Invoke-DependencyCheckAndInstall)) {
            return $false
        }
    }

    Write-Host "`nBuilding victory.exe with exact release flags:" -ForegroundColor Cyan
    Write-Host "  cargo $($BuildArgs -join ' ')" -ForegroundColor DarkGray
    Write-Host "  Working dir: $SrcDir" -ForegroundColor DarkGray
    if ($DryRun) {
        Write-Host "[DryRun] Skipping actual cargo build." -ForegroundColor DarkYellow
        return $true
    }

    Push-Location $SrcDir
    try {
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        if ($ForceClean) {
            Write-Host "Cleaning victory crate build artifacts first (-Force)..." -ForegroundColor DarkYellow
            & cargo clean -p victory
        }
        & cargo @BuildArgs
        $rc = $LASTEXITCODE
        $ErrorActionPreference = $prev
        if ($rc -ne 0) {
            Write-Host "`nBuild failed (exit code $rc)." -ForegroundColor Red
            return $false
        }
    } finally {
        Pop-Location
    }

    if (Test-Path $SrcRelease) {
        New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
        Copy-Item $SrcRelease $BinExe -Force
        Write-Host "`nBuild succeeded! Copied to $BinExe" -ForegroundColor Green
        return $true
    }
    Write-Host "`nBuild finished but $SrcRelease was not found." -ForegroundColor Red
    return $false
}

function Invoke-LinkGameDir {
    Write-Host "`n--- Link GTA VI Xbox Dump Directory ---" -ForegroundColor Cyan
    if ($State.gameDir) {
        Write-Host "Current game_dir: $($State.gameDir)" -ForegroundColor DarkGray
    }
    Write-Host "Tip: You can paste or drag-and-drop the folder containing game_scarlett_master.exe." -ForegroundColor DarkGray
    $inputDir = (Read-Host "Game directory path (blank to cancel)").Trim().Trim('"')
    if (-not $inputDir) { return $false }

    if (-not (Test-Path $inputDir -PathType Container)) {
        Write-Host "Folder does not exist: $inputDir" -ForegroundColor Red
        return $false
    }
    $exeCheck = Join-Path $inputDir 'game_scarlett_master.exe'
    if (-not (Test-Path $exeCheck)) {
        Write-Host "Warning: game_scarlett_master.exe was not found directly inside:" -ForegroundColor Yellow
        Write-Host "  $inputDir" -ForegroundColor Yellow
        $nested = Get-ChildItem $inputDir -Directory -ErrorAction SilentlyContinue |
            Where-Object { Test-Path (Join-Path $_.FullName 'game_scarlett_master.exe') } |
            Select-Object -First 1
        if ($nested) {
            Write-Host "Found game_scarlett_master.exe in subfolder: $($nested.FullName)" -ForegroundColor Green
            $useNested = (Read-Host "Use that subfolder instead? (Y/n)").Trim().ToUpper()
            if ($useNested -ne 'N') { $inputDir = $nested.FullName }
        } else {
            $keep = (Read-Host "Save this path anyway? (y/N)").Trim().ToUpper()
            if ($keep -ne 'Y') { return $false }
        }
    }
    $State.gameDir = $inputDir
    Save-Settings
    Write-PortableConfig
    Write-Host "Linked game_dir -> $($State.gameDir)" -ForegroundColor Green
    Write-Host "Updated portable config: $ConfigFile" -ForegroundColor DarkGray
    return $true
}

function Invoke-WarmShaders {
    $exe = Get-VictoryExe
    if (-not $exe) {
        Write-Host "`nvictory.exe is not built yet. Build it first via [5]." -ForegroundColor Yellow
        return
    }
    if (-not $State.gameDir -or -not (Test-Path $State.gameDir)) {
        Write-Host "`nGame directory is not linked yet. Let's link it first." -ForegroundColor Yellow
        if (-not (Invoke-LinkGameDir)) { return }
    }
    $shadersRpf = Join-Path $State.gameDir 'shaders.rpf'
    if (-not (Test-Path $shadersRpf)) {
        Write-Host "`nshaders.rpf not found at: $shadersRpf" -ForegroundColor Red
        return
    }
    Write-PortableConfig
    $savedCfg = [Environment]::GetEnvironmentVariable('VICTORY_CONFIG', 'Process')
    $savedCbv = [Environment]::GetEnvironmentVariable('VICTORY_PORT_CBV', 'Process')
    [Environment]::SetEnvironmentVariable('VICTORY_CONFIG', $ConfigFile, 'Process')
    if ($State.portsMode -eq 'full' -and -not $State.safeMode) {
        [Environment]::SetEnvironmentVariable('VICTORY_PORT_CBV', '1', 'Process')
    }
    try {
        $jobs = [Environment]::ProcessorCount
        $warmArgs = @('shaders', '--jobs', $jobs, $shadersRpf)
        Write-Host "`nPre-warming shaders into portable cache ($CacheDir)..." -ForegroundColor Cyan
        if ($State.portsMode -eq 'full' -and -not $State.safeMode) {
            Write-Host "Ports=FULL active: warming with VICTORY_PORT_CBV=1 (raw CBV shader cache key)." -ForegroundColor Magenta
        }
        Write-Host "Note: Run once after first install, a rebuild with new shader passes, GPU driver update, or toggling Ports=FULL." -ForegroundColor DarkYellow
        Write-Host "Command: $exe $($warmArgs -join ' ')" -ForegroundColor DarkGray
        if ($DryRun) {
            Write-Host "[DryRun] Skipping actual shader warm." -ForegroundColor DarkYellow
            return
        }
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $exe @warmArgs
        $ErrorActionPreference = $prev
    } finally {
        [Environment]::SetEnvironmentVariable('VICTORY_CONFIG', $savedCfg, 'Process')
        [Environment]::SetEnvironmentVariable('VICTORY_PORT_CBV', $savedCbv, 'Process')
    }
}

function Invoke-WarmPsos([switch]$UsedOnly) {
    $exe = Get-VictoryExe
    if (-not $exe) {
        Write-Host "`nvictory.exe is not built yet. Build it first via [5]." -ForegroundColor Yellow
        return
    }
    $knownFile = Join-Path $CacheDir 'pipelines\known-pipelines.bin'
    if (-not (Test-Path $knownFile)) {
        Write-Host "`nNo recorded pipelines yet ($knownFile)." -ForegroundColor Yellow
        Write-Host "Launch the game once via [1] or [E] (VICTORY_PIPELINE_BOOK=1 is now enabled automatically)" -ForegroundColor Cyan
        Write-Host "and let it reach the main menu/world (~60s) to record all ~84,000 title pipelines, then run [B] again." -ForegroundColor Cyan
        return
    }
    Write-PortableConfig
    $savedCfg = [Environment]::GetEnvironmentVariable('VICTORY_CONFIG', 'Process')
    $savedCbv = [Environment]::GetEnvironmentVariable('VICTORY_PORT_CBV', 'Process')
    [Environment]::SetEnvironmentVariable('VICTORY_CONFIG', $ConfigFile, 'Process')
    if ($State.portsMode -eq 'full' -and -not $State.safeMode) {
        [Environment]::SetEnvironmentVariable('VICTORY_PORT_CBV', '1', 'Process')
    }
    try {
        $warmArgs = @('warm')
        if ($UsedOnly) { $warmArgs += '--used' }
        Write-Host "`nPrecompiling host D3D12 PSOs into driver cache (resumable anytime with Ctrl+C)..." -ForegroundColor Cyan
        Write-Host "Command: $exe $($warmArgs -join ' ')" -ForegroundColor DarkGray
        if ($DryRun) {
            Write-Host "[DryRun] Skipping actual PSO warm." -ForegroundColor DarkYellow
            return
        }
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $exe @warmArgs
        $ErrorActionPreference = $prev
    } finally {
        [Environment]::SetEnvironmentVariable('VICTORY_CONFIG', $savedCfg, 'Process')
        [Environment]::SetEnvironmentVariable('VICTORY_PORT_CBV', $savedCbv, 'Process')
    }
}

# === Portable Save Manager & PS5 Save Importer ===

function Get-AsavSlotPreview([string]$Dir) {
    $savesRoot = Join-Path $Dir 'saves'
    if (-not (Test-Path $savesRoot)) { return '' }
    $slotBlobs = @(Get-ChildItem $savesRoot -Recurse -File -Filter '0' -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Parent.Name -like 'SARC*' } |
        Sort-Object LastWriteTime -Descending)
    foreach ($blob in $slotBlobs) {
        if ($blob.Length -lt 0x160) { continue }
        try {
            $fs = [IO.File]::OpenRead($blob.FullName)
            try {
                $buf = New-Object byte[] 0x160
                $read = $fs.Read($buf, 0, $buf.Length)
                if ($read -lt 0x160) { continue }
            } finally {
                $fs.Dispose()
            }
            if ([Text.Encoding]::ASCII.GetString($buf, 0, 4) -eq 'ASAV') {
                $title = ([Text.Encoding]::Unicode.GetString($buf, 0x28, 256)).TrimEnd([char]0).Trim()
                $pct   = [BitConverter]::ToSingle($buf, 0x158)
                $slot  = ($blob.Directory.Parent.Name -split '~')[0]
                if ($title) {
                    if ($pct -ge 0 -and $pct -le 100) {
                        return ("{0}: `"{1}`" ({2:0.0}%)" -f $slot, $title, $pct)
                    }
                    return ("{0}: `"{1}`"" -f $slot, $title)
                }
            }
        } catch {}
    }
    return ''
}

function Get-ExternalSaveProfiles {
    $profiles = [ordered]@{}
    if (-not $env:LOCALAPPDATA -or -not (Test-Path $env:LOCALAPPDATA)) {
        return $profiles
    }

    $portableFull = try { [IO.Path]::GetFullPath($PortableSaveDir).TrimEnd('\') } catch { $PortableSaveDir }
    $found = @()

    # Dynamically scan %LOCALAPPDATA%\victory* (matches victory, victory-*, and all victory* forks)
    $dirs = @(Get-ChildItem -Path $env:LOCALAPPDATA -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like 'victory*' -or $_.Name -like 'victory-*' } |
        Sort-Object Name)

    foreach ($d in $dirs) {
        $candidates = @(
            (Join-Path $d.FullName "data\$TitleId"),
            (Join-Path $d.FullName $TitleId),
            $d.FullName
        )
        $picked = $null
        foreach ($c in $candidates) {
            if (-not (Test-Path $c)) { continue }
            $hasSavesDir = Test-Path (Join-Path $c 'saves')
            $hasSettings = Test-Path (Join-Path $c 'storage\settings\settings.xml')
            if ($hasSavesDir -or $hasSettings) {
                $picked = $c
                break
            }
        }
        if (-not $picked) { continue }

        $pickedFull = try { [IO.Path]::GetFullPath($picked).TrimEnd('\') } catch { $picked }
        if ($pickedFull -ieq $portableFull) { continue }

        $sum = Get-SaveSummary $picked
        if (-not $sum.HasSaves -and -not $sum.HasSettings) { continue }

        $preview = if ($sum.Slots.Count -gt 0) { Get-AsavSlotPreview $picked } else { '' }
        $found += [PSCustomObject]@{
            Key        = $d.Name
            FolderName = $d.Name
            Name       = "%LOCALAPPDATA%\$($d.Name)"
            DataDir    = $picked
            Summary    = $sum
            Preview    = $preview
            HasSlots   = ($sum.Slots.Count -gt 0)
            SortTime   = if ($sum.Latest) { $sum.Latest } else { [datetime]::MinValue }
        }
    }

    # Sort: story-save installs first (newest first), then profile-only installs
    $sorted = @($found | Sort-Object @{ Expression = { $_.HasSlots }; Descending = $true }, @{ Expression = { $_.SortTime }; Descending = $true }, @{ Expression = { $_.FolderName }; Descending = $false })
    foreach ($item in $sorted) {
        $profiles[$item.Key] = @{
            FolderName = $item.FolderName
            Name       = $item.Name
            DataDir    = $item.DataDir
            Summary    = $item.Summary
            Preview    = $item.Preview
        }
    }
    return $profiles
}

function Get-SaveSummary([string]$Dir) {
    $savesRoot    = Join-Path $Dir 'saves'
    $settingsFile = Join-Path $Dir 'storage\settings\settings.xml'
    $hasSettings  = Test-Path $settingsFile
    if (-not (Test-Path $savesRoot)) {
        return @{ HasSaves = $false; HasSettings = $hasSettings; Slots = @(); Containers = @(); Latest = $null; Bytes = 0 }
    }
    $files = @(Get-ChildItem $savesRoot -Recurse -File -ErrorAction SilentlyContinue)
    if ($files.Count -eq 0) {
        return @{ HasSaves = $false; HasSettings = $hasSettings; Slots = @(); Containers = @(); Latest = $null; Bytes = 0 }
    }
    $containers = Get-ChildItem $savesRoot -Directory -ErrorAction SilentlyContinue |
        ForEach-Object { Get-ChildItem $_.FullName -Directory -ErrorAction SilentlyContinue } |
        ForEach-Object { Get-ChildItem $_.FullName -Directory -ErrorAction SilentlyContinue } |
        ForEach-Object { ($_.Name -split '~')[0] } | Sort-Object -Unique
    $slots  = @($containers | Where-Object { $_ -like 'SARC*' })
    $latest = ($files | Sort-Object LastWriteTime -Descending | Select-Object -First 1).LastWriteTime
    $bytes  = ($files | Measure-Object Length -Sum).Sum
    return @{
        HasSaves    = $true
        HasSettings = $hasSettings
        Slots       = $slots
        Containers  = @($containers)
        Latest      = $latest
        Bytes       = $bytes
    }
}

function Copy-SaveTree([string]$SrcDir, [string]$DstDir, [switch]$AutoBackup, [string]$BackupTag = 'portable') {
    $srcSaves    = Join-Path $SrcDir 'saves'
    $srcSettings = Join-Path $SrcDir 'storage\settings\settings.xml'
    if (-not (Test-Path $srcSaves) -and -not (Test-Path $srcSettings)) {
        Write-Host "Nothing to copy from $SrcDir" -ForegroundColor Red
        return $false
    }
    $dstSaves    = Join-Path $DstDir 'saves'
    $dstSettings = Join-Path $DstDir 'storage\settings\settings.xml'
    if ($AutoBackup -and ((Test-Path $dstSaves) -or (Test-Path $dstSettings))) {
        $stamp  = Get-Date -Format 'yyyyMMdd-HHmmss'
        $bakDir = Join-Path $BackupRoot "auto-$BackupTag-$stamp"
        Write-Host "Backing up existing destination saves -> $bakDir" -ForegroundColor DarkGray
        $null = Copy-SaveTree -SrcDir $DstDir -DstDir $bakDir
    }
    New-Item -ItemType Directory -Path $DstDir -Force | Out-Null
    if (Test-Path $srcSaves) {
        if (Test-Path $dstSaves) { Remove-Item -LiteralPath $dstSaves -Recurse -Force }
        Copy-Item -LiteralPath $srcSaves -Destination $dstSaves -Recurse -Force
    }
    if (Test-Path $srcSettings) {
        $dstSettingsDir = Split-Path $dstSettings -Parent
        New-Item -ItemType Directory -Path $dstSettingsDir -Force | Out-Null
        Copy-Item -LiteralPath $srcSettings -Destination $dstSettings -Force
    }
    return $true
}

$script:FnvHelperLoaded = $false
function Ensure-FnvHelper {
    if ($script:FnvHelperLoaded) { return }
    Add-Type -TypeDefinition @"
using System;
public static class VictoryPortableFnv1a64 {
    public static ulong Hash(byte[] data) {
        unchecked {
            ulong h = 0xcbf29ce484222325UL;
            for (int i = 0; i < data.Length; i++) {
                h ^= data[i];
                h *= 0x100000001b3UL;
            }
            return h;
        }
    }
}
"@
    $script:FnvHelperLoaded = $true
}

function Get-Fnv1a64Hex([string]$Text) {
    Ensure-FnvHelper
    $bytes = [Text.Encoding]::UTF8.GetBytes($Text)
    return ([VictoryPortableFnv1a64]::Hash($bytes)).ToString('x16')
}

function Build-XGameSaveManifest([string]$ContainerName, [string]$DisplayName, [string[]]$BlobNames) {
    $ms = New-Object IO.MemoryStream
    try {
        foreach ($s in (@($ContainerName, $DisplayName) + $BlobNames)) {
            $b   = [Text.Encoding]::UTF8.GetBytes($s)
            $len = [BitConverter]::GetBytes([uint32]$b.Length)
            $ms.Write($len, 0, 4)
            $ms.Write($b, 0, $b.Length)
        }
        return $ms.ToArray()
    } finally {
        $ms.Dispose()
    }
}

function Build-AsavSaveHeader([byte[]]$Asav) {
    $hdr = New-Object byte[] 296
    [Array]::Copy([BitConverter]::GetBytes([uint32]6), 0, $hdr, 0x00, 4)
    [Array]::Copy([BitConverter]::GetBytes([uint32]$Asav.Length), 0, $hdr, 0x04, 4)
    Ensure-FnvHelper
    $h = [VictoryPortableFnv1a64]::Hash($Asav)
    [Array]::Copy([BitConverter]::GetBytes($h), 0, $hdr, 0x08, 8)
    [Array]::Copy($Asav, 0x20,  $hdr, 0x10, 8)
    [Array]::Copy($Asav, 0x154, $hdr, 0x18, 4)
    [Array]::Copy($Asav, 0x18,  $hdr, 0x1c, 4)
    [Array]::Copy($Asav, 0x1c,  $hdr, 0x20, 4)
    [Array]::Copy($Asav, 0x28,  $hdr, 0x24, 256)
    return $hdr
}

function Import-Ps5SaveBuiltin([string]$InputPath) {
    if (-not (Test-Path $InputPath)) {
        Write-Host "PS5 save path not found: $InputPath" -ForegroundColor Red
        return $false
    }
    [byte[]]$rawChives = $null
    if ((Get-Item $InputPath).PSIsContainer) {
        $cf = Get-ChildItem $InputPath -Recurse -Filter 'chives.dat' -File -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $cf) {
            Write-Host "No chives.dat found inside $InputPath" -ForegroundColor Red
            return $false
        }
        $rawChives = [IO.File]::ReadAllBytes($cf.FullName)
    } elseif ($InputPath -like '*.zip') {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($InputPath)
        try {
            $entry = $zip.Entries | Where-Object { $_.Name -eq 'chives.dat' } | Select-Object -First 1
            if (-not $entry) {
                Write-Host "No chives.dat found inside zip: $InputPath" -ForegroundColor Red
                return $false
            }
            $ms = New-Object IO.MemoryStream
            $s  = $entry.Open(); $s.CopyTo($ms); $s.Dispose()
            $rawChives = $ms.ToArray(); $ms.Dispose()
        } finally {
            $zip.Dispose()
        }
    } else {
        $rawChives = [IO.File]::ReadAllBytes($InputPath)
    }

    $slotName = ''
    [byte[]]$asav = $null
    $magic8 = [Text.Encoding]::ASCII.GetString($rawChives, 0, [Math]::Min(8, $rawChives.Length))
    if ($magic8 -eq "SLAYER1`0") {
        $nameLen    = [BitConverter]::ToUInt32($rawChives, 12)
        $slotName   = [Text.Encoding]::ASCII.GetString($rawChives, 16, $nameLen)
        $payloadLen = [int][BitConverter]::ToUInt64($rawChives, 16 + $nameLen)
        $payloadOff = 16 + $nameLen + 8
        $asav       = New-Object byte[] $payloadLen
        [Array]::Copy($rawChives, $payloadOff, $asav, 0, $payloadLen)
    } elseif ($magic8.StartsWith('ASAV')) {
        $asav = $rawChives
    } else {
        Write-Host "Unrecognized save header (expected SLAYER1 or ASAV; JSAV requires Node.js + ztrx-ps5-save-import)." -ForegroundColor Red
        return $false
    }

    if ([Text.Encoding]::ASCII.GetString($asav, 0, 4) -ne 'ASAV') {
        Write-Host "Unwrapped payload does not start with ASAV." -ForegroundColor Red
        return $false
    }
    if (-not $slotName) {
        $slotBytes = $asav[0x128..0x14F]
        $zero = [Array]::IndexOf($slotBytes, [byte]0)
        if ($zero -lt 0) { $zero = $slotBytes.Length }
        $slotName = [Text.Encoding]::ASCII.GetString($slotBytes, 0, $zero)
    }
    $title = ([Text.Encoding]::Unicode.GetString($asav[0x28..0x127])).TrimEnd([char]0)
    $pct   = [BitConverter]::ToSingle($asav, 0x158)

    $userSavesRoot = Join-Path $PortableSaveDir 'saves\0009000000000001\00000000-0000-0000-0000-00007952987a'
    $hash          = Get-Fnv1a64Hex $slotName
    $containerDir  = Join-Path $userSavesRoot "$slotName~$hash"
    $verDir        = Join-Path $containerDir 'v1'

    if (Test-Path $containerDir) {
        $stamp  = Get-Date -Format 'yyyyMMdd-HHmmss'
        $bakDir = Join-Path $BackupRoot "auto-import-portable-$stamp"
        Write-Host "Backing up existing portable saves -> $bakDir" -ForegroundColor DarkGray
        $null = Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $bakDir
        Remove-Item -LiteralPath $containerDir -Recurse -Force
    }

    New-Item -ItemType Directory -Path $verDir -Force | Out-Null
    $manifestBytes = Build-XGameSaveManifest -ContainerName $slotName -DisplayName $slotName -BlobNames @('Save Game Data', 'Save Game Header')
    $headerBytes   = Build-AsavSaveHeader -Asav $asav

    [IO.File]::WriteAllBytes((Join-Path $verDir 'manifest'), $manifestBytes)
    [IO.File]::WriteAllBytes((Join-Path $verDir '0'), $asav)
    [IO.File]::WriteAllBytes((Join-Path $verDir '1'), $headerBytes)

    Write-Host "Imported PS5 save '$title' ($([math]::Round($pct, 1))%) as $slotName~$hash -> Portable" -ForegroundColor Green
    Write-Host "  Container: $verDir ($($asav.Length) bytes ASAV + 296-byte header)" -ForegroundColor DarkGray
    return $true
}

function Invoke-ImportPs5Save([string]$InputPath, [switch]$AutoLoad) {
    if (-not $InputPath -or -not (Test-Path $InputPath)) {
        Write-Host "PS5 save path not found: $InputPath" -ForegroundColor Red
        return $false
    }
    New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
    $hasNode = [bool](Get-Command node -ErrorAction SilentlyContinue)
    if ($Ps5ImporterScript -and $hasNode) {
        # Auto-backup portable saves before importing
        if (Test-Path (Join-Path $PortableSaveDir 'saves')) {
            $stamp  = Get-Date -Format 'yyyyMMdd-HHmmss'
            $bakDir = Join-Path $BackupRoot "auto-import-portable-$stamp"
            Write-Host "Backing up existing portable saves -> $bakDir" -ForegroundColor DarkGray
            $null = Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $bakDir
        }
        $impArgs = @($InputPath, '-DataDir', $DataDir)
        if ($AutoLoad) { $impArgs += '-AutoLoad' }
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $Ps5ImporterScript @impArgs
        $rc = $LASTEXITCODE
        $ErrorActionPreference = $prev
        return ($rc -eq 0)
    }
    Write-Host "Using built-in PowerShell SLAYER1/ASAV importer (Node.js/ztrx script unavailable)." -ForegroundColor DarkYellow
    return (Import-Ps5SaveBuiltin -InputPath $InputPath)
}

function Show-SaveStatus {
    Write-Host "  Portable Saves (.\data\$TitleId):" -ForegroundColor White
    $ps = Get-SaveSummary $PortableSaveDir
    $pSlotText = if ($ps.Slots.Count -gt 0) { "SLOTS: $($ps.Slots -join ', ')" } elseif ($ps.HasSaves) { "Profile only (no game save yet)" } else { "Empty" }
    $pColor    = if ($ps.Slots.Count -gt 0) { 'Green' } elseif ($ps.HasSaves) { 'Yellow' } else { 'DarkGray' }
    $pTime     = if ($ps.Latest) { $ps.Latest.ToString('yyyy-MM-dd HH:mm') } else { '-' }
    $pKb       = [math]::Round($ps.Bytes / 1KB, 0)
    Write-Host ("    [P] {0,-30} " -f 'Portable (Active)') -ForegroundColor Cyan -NoNewline
    Write-Host ("{0,-32}" -f $pSlotText) -ForegroundColor $pColor -NoNewline
    Write-Host (" {0,5} KB  ({1})" -f $pKb, $pTime) -ForegroundColor DarkGray

    $ext = Get-ExternalSaveProfiles
    if ($ext.Count -gt 0) {
        Write-Host ""
        Write-Host "  Detected %LOCALAPPDATA%\victory* & victory-* Saves:" -ForegroundColor Magenta
        $idx = 1
        foreach ($k in $ext.Keys) {
            $s = $ext[$k].Summary
            $slotText = if ($s.Slots.Count -gt 0) { "SLOTS: $($s.Slots -join ', ')" } elseif ($s.HasSaves) { "Profile only" } else { "Settings only" }
            $color    = if ($s.Slots.Count -gt 0) { 'Green' } elseif ($s.HasSaves) { 'Yellow' } else { 'DarkGray' }
            $timeText = if ($s.Latest) { $s.Latest.ToString('yyyy-MM-dd HH:mm') } else { '-' }
            $kb       = [math]::Round($s.Bytes / 1KB, 0)
            Write-Host ("    [{0}] " -f $idx) -ForegroundColor Cyan -NoNewline
            Write-Host ("{0,-30} " -f $ext[$k].Name) -ForegroundColor White -NoNewline
            Write-Host ("{0,-32}" -f $slotText) -ForegroundColor $color -NoNewline
            Write-Host (" {0,5} KB  ({1})" -f $kb, $timeText) -ForegroundColor DarkGray
            $idx++
        }
    }

    Write-Host ""
    $backups = if (Test-Path $BackupRoot) {
        @(Get-ChildItem $BackupRoot -Directory -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending)
    } else { @() }
    Write-Host "  Portable Snapshots (.\save-backups\): $($backups.Count)" -ForegroundColor DarkCyan
    foreach ($b in ($backups | Select-Object -First 6)) {
        $bs     = Get-SaveSummary $b.FullName
        $bSlots = if ($bs.Slots.Count -gt 0) { $bs.Slots -join ', ' } else { 'profile only' }
        Write-Host ("      - {0,-34} ({1}, {2})" -f $b.Name, $bSlots, $b.LastWriteTime.ToString('yyyy-MM-dd HH:mm')) -ForegroundColor DarkGray
    }
}

function Invoke-AppDataSaveImporter([string]$SelectSource = '') {
    New-Item -ItemType Directory -Path $BackupRoot -Force | Out-Null

    while ($true) {
        $ext  = Get-ExternalSaveProfiles
        $keys = @($ext.Keys)
        $ps   = Get-SaveSummary $PortableSaveDir

        if (-not $DryRun -and -not $SelectSource) { Clear-Host }
        Write-Host ""
        Write-Host "  ========================================================================" -ForegroundColor Magenta
        Write-Host "    APPDATA SAVE IMPORTER   " -ForegroundColor Cyan -NoNewline
        Write-Host "(Scanning %LOCALAPPDATA%\victory* & victory-*)" -ForegroundColor Yellow
        Write-Host "  ========================================================================" -ForegroundColor Magenta
        Write-Host ""

        # Current Portable Target
        $pSlotText = if ($ps.Slots.Count -gt 0) { "SLOTS: $($ps.Slots -join ', ')" } elseif ($ps.HasSaves) { "Profile only (no story slot)" } else { "Empty" }
        $pColor    = if ($ps.Slots.Count -gt 0) { 'Green' } elseif ($ps.HasSaves) { 'Yellow' } else { 'DarkGray' }
        $pTime     = if ($ps.Latest) { $ps.Latest.ToString('yyyy-MM-dd HH:mm') } else { '-' }
        $pKb       = [math]::Round($ps.Bytes / 1KB, 0)
        Write-Host "  Target  : " -ForegroundColor White -NoNewline
        Write-Host "Portable (.\data\$TitleId)" -ForegroundColor Cyan -NoNewline
        Write-Host "  |  " -ForegroundColor DarkGray -NoNewline
        Write-Host $pSlotText -ForegroundColor $pColor -NoNewline
        Write-Host ("  ({0} KB, {1})" -f $pKb, $pTime) -ForegroundColor DarkGray
        Write-Host ""

        if ($keys.Count -eq 0) {
            Write-Host "  [!] No GTA VI saves found under %LOCALAPPDATA%\victory* or victory-*." -ForegroundColor Yellow
            Write-Host "      Looked in: $env:LOCALAPPDATA\victory*" -ForegroundColor DarkGray
            if ($DryRun -or $SelectSource) { return $false }
            Write-Host ""
            $ans = (Read-Host "  Press [R] to re-scan or [B] to go back").Trim().ToUpper()
            if ($ans -eq 'R') { continue }
            return $false
        }

        Write-Host ("  Found {0} AppData save source(s):" -f $keys.Count) -ForegroundColor White
        Write-Host ""
        $newestKey = ($keys | Where-Object { $ext[$_].Summary.Slots.Count -gt 0 } | Select-Object -First 1)
        for ($i = 0; $i -lt $keys.Count; $i++) {
            $k    = $keys[$i]
            $item = $ext[$k]
            $s    = $item.Summary
            $isNewest = ($k -eq $newestKey)

            $slotText = if ($s.Slots.Count -gt 0) { $s.Slots -join ', ' } elseif ($s.HasSaves) { 'Profile only' } else { 'Settings only' }
            $slotCol  = if ($s.Slots.Count -gt 0) { 'Green' } elseif ($s.HasSaves) { 'Yellow' } else { 'DarkGray' }
            $timeText = if ($s.Latest) { $s.Latest.ToString('yyyy-MM-dd HH:mm') } else { '-' }
            $kb       = [math]::Round($s.Bytes / 1KB, 0)

            Write-Host ("  [{0}] " -f ($i + 1)) -ForegroundColor Cyan -NoNewline
            Write-Host ("{0,-22}" -f $item.FolderName) -ForegroundColor White -NoNewline
            if ($isNewest) {
                Write-Host " [NEWEST] " -ForegroundColor Magenta -NoNewline
            } else {
                Write-Host "          " -NoNewline
            }
            Write-Host ("{0,-26}" -f $slotText) -ForegroundColor $slotCol -NoNewline
            Write-Host (" {0,5} KB  " -f $kb) -ForegroundColor Yellow -NoNewline
            Write-Host ("({0})" -f $timeText) -ForegroundColor DarkCyan

            $details = @()
            if ($item.Preview)  { $details += "Latest: $($item.Preview)" }
            if ($s.HasSettings) { $details += "settings.xml: YES" }
            $details += $item.DataDir
            Write-Host ("      -> {0}" -f ($details -join '  |  ')) -ForegroundColor DarkGray
        }

        if ($DryRun) {
            Write-Host ""
            Write-Host "  [DryRun] AppData save scan complete; no files copied." -ForegroundColor Green
            return $true
        }

        # Non-interactive single-source import via CLI (-Action import-appdata -Source <folder|newest>)
        if ($SelectSource) {
            $chosenKey = if ($SelectSource -ieq 'newest') {
                if ($newestKey) { $newestKey } else { $keys[0] }
            } else {
                $keys | Where-Object { $_ -ieq $SelectSource } | Select-Object -First 1
            }
            if (-not $chosenKey) {
                Write-Host "`n  [!] AppData source '$SelectSource' not found." -ForegroundColor Red
                return $false
            }
            Write-Host ""
            Write-Host "  Importing " -ForegroundColor White -NoNewline
            Write-Host $ext[$chosenKey].Name -ForegroundColor Magenta -NoNewline
            Write-Host " -> Portable saves..." -ForegroundColor Cyan
            if (Copy-SaveTree -SrcDir $ext[$chosenKey].DataDir -DstDir $PortableSaveDir -AutoBackup -BackupTag 'portable') {
                Write-Host "  [OK] Imported $($ext[$chosenKey].FolderName) -> .\data\$TitleId" -ForegroundColor Green
                return $true
            }
            return $false
        }

        Write-Host ""
        Write-Host "  --- Importer Actions ---" -ForegroundColor White
        Write-Host "  [1-$($keys.Count)] " -ForegroundColor Cyan -NoNewline
        Write-Host "Import selected AppData folder -> Portable (auto-backs up existing)" -ForegroundColor Green
        if ($newestKey) {
            Write-Host "  [A]   " -ForegroundColor Magenta -NoNewline
            Write-Host "Quick-Import NEWEST story saves ($newestKey) -> Portable" -ForegroundColor Yellow
        }
        Write-Host "  [S]   " -ForegroundColor Cyan -NoNewline
        Write-Host "Sync Portable saves -> back to an AppData folder" -ForegroundColor DarkCyan
        Write-Host "  [R]   " -ForegroundColor DarkGray -NoNewline
        Write-Host "Re-scan %LOCALAPPDATA%\victory*" -ForegroundColor DarkGray
        Write-Host "  [B]   " -ForegroundColor DarkGray -NoNewline
        Write-Host "Back" -ForegroundColor DarkGray
        Write-Host ""

        $pick = (Read-Host "  Select source to import").Trim().ToUpper()
        if (-not $pick -or $pick -eq 'B' -or $pick -eq 'Q') { return $true }
        if ($pick -eq 'R') { continue }

        if ($pick -eq 'S') {
            Write-Host ""
            Write-Host "  Sync Portable saves TO:" -ForegroundColor Cyan
            for ($i = 0; $i -lt $keys.Count; $i++) {
                Write-Host ("    [{0}] " -f ($i + 1)) -ForegroundColor Cyan -NoNewline
                Write-Host $ext[$keys[$i]].Name -ForegroundColor White
            }
            Write-Host "    [A] " -ForegroundColor Magenta -NoNewline
            Write-Host "ALL detected AppData installs" -ForegroundColor Yellow
            $dstAns = (Read-Host "  Destination (blank to cancel)").Trim().ToUpper()
            $targets = if ($dstAns -eq 'A' -or $dstAns -eq 'ALL') {
                $keys
            } else {
                $n = 0
                if ([int]::TryParse($dstAns, [ref]$n) -and $n -ge 1 -and $n -le $keys.Count) { @($keys[$n - 1]) } else { @() }
            }
            foreach ($tk in $targets) {
                if (Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $ext[$tk].DataDir -AutoBackup -BackupTag $tk) {
                    Write-Host "  [OK] Synced Portable -> $($ext[$tk].Name)" -ForegroundColor Green
                }
            }
            if ($targets.Count -gt 0) { Read-Host "`n  Press Enter to continue" }
            continue
        }

        $srcKey = $null
        if ($pick -eq 'A' -and $newestKey) {
            $srcKey = $newestKey
        } else {
            $n = 0
            if ([int]::TryParse($pick, [ref]$n) -and $n -ge 1 -and $n -le $keys.Count) {
                $srcKey = $keys[$n - 1]
            }
        }
        if (-not $srcKey) { continue }

        Write-Host ""
        Write-Host "  Importing " -ForegroundColor White -NoNewline
        Write-Host $ext[$srcKey].Name -ForegroundColor Magenta -NoNewline
        Write-Host " -> " -ForegroundColor DarkGray -NoNewline
        Write-Host "Portable (.\data\$TitleId)" -ForegroundColor Cyan
        if (Copy-SaveTree -SrcDir $ext[$srcKey].DataDir -DstDir $PortableSaveDir -AutoBackup -BackupTag 'portable') {
            $imported = Get-SaveSummary $PortableSaveDir
            $slotMsg  = if ($imported.Slots.Count -gt 0) { $imported.Slots -join ', ' } else { 'Profile / Settings' }
            Write-Host ""
            Write-Host "  [OK] Save import complete!" -ForegroundColor Green
            Write-Host "       Imported : " -ForegroundColor DarkGray -NoNewline; Write-Host $slotMsg -ForegroundColor Yellow
            Write-Host "       Source   : " -ForegroundColor DarkGray -NoNewline; Write-Host $ext[$srcKey].DataDir -ForegroundColor Cyan
            Write-Host "       Note     : Existing Portable saves (if any) were backed up in .\save-backups\" -ForegroundColor DarkGray
        }
        Read-Host "`n  Press Enter to continue"
    }
}

function Invoke-SaveManager {
    New-Item -ItemType Directory -Path $BackupRoot -Force | Out-Null
    while ($true) {
        Clear-Host
        Write-Host "==================================================================" -ForegroundColor Cyan
        Write-Host "              Portable Save Manager (VIctory Low-VRAM)            " -ForegroundColor Cyan
        Write-Host "==================================================================" -ForegroundColor Cyan
        Write-Host ""
        Show-SaveStatus
        Write-Host ""
        Write-Host "  --- Save Actions ---" -ForegroundColor White
        Write-Host "  [1] " -ForegroundColor Cyan -NoNewline; Write-Host "Create a named backup snapshot of Portable saves" -ForegroundColor Green
        Write-Host "  [2] " -ForegroundColor Cyan -NoNewline; Write-Host "Restore a backup snapshot -> Portable saves (auto-backs up first)" -ForegroundColor Yellow
        Write-Host "  [3] " -ForegroundColor Cyan -NoNewline; Write-Host "Import PS5 save (.zip / folder / JSAV / ASAV) -> Portable saves" -ForegroundColor Magenta
        Write-Host "  [4] " -ForegroundColor Cyan -NoNewline; Write-Host "AppData Save Importer (scan %LOCALAPPDATA%\victory* & victory-*)" -ForegroundColor Green
        Write-Host "  [5] " -ForegroundColor Cyan -NoNewline; Write-Host "Sync Portable saves -> detected AppData install(s)" -ForegroundColor DarkCyan
        Write-Host "  [6] " -ForegroundColor Cyan -NoNewline; Write-Host "Open portable save-backups & data folders in Explorer" -ForegroundColor White
        Write-Host "  [B] " -ForegroundColor DarkGray -NoNewline; Write-Host "Back to main menu" -ForegroundColor DarkGray
        Write-Host ""

        $c = (Read-Host "  Select save action").Trim().ToUpper()
        switch ($c) {
            '1' {
                $defaultName = "portable-$(Get-Date -Format 'yyyyMMdd-HHmm')"
                $snapName = (Read-Host "Snapshot name (Enter for '$defaultName')").Trim()
                if (-not $snapName) { $snapName = $defaultName }
                $snapName = $snapName -replace '[\\/:*?"<>|]', '_'
                $dst = Join-Path $BackupRoot $snapName
                if (Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $dst) {
                    Write-Host "`nSaved snapshot: $dst" -ForegroundColor Green
                }
                Read-Host "`nPress Enter to continue"
            }
            '2' {
                $allBackups = @()
                if (Test-Path $BackupRoot) {
                    $allBackups += @(Get-ChildItem $BackupRoot -Directory -ErrorAction SilentlyContinue)
                }
                $parentBak = Join-Path (Split-Path $PortableRoot -Parent) 'save-backups'
                if ((Test-Path $parentBak) -and ($parentBak -ne $BackupRoot)) {
                    $allBackups += @(Get-ChildItem $parentBak -Directory -ErrorAction SilentlyContinue)
                }
                $allBackups = @($allBackups | Sort-Object LastWriteTime -Descending)
                if ($allBackups.Count -eq 0) {
                    Write-Host "`nNo backup snapshots found." -ForegroundColor Yellow
                    Read-Host "Press Enter to continue"
                    continue
                }
                Write-Host "`nAvailable snapshots:" -ForegroundColor Cyan
                for ($i = 0; $i -lt $allBackups.Count; $i++) {
                    $locTag = if ($allBackups[$i].FullName.StartsWith($BackupRoot)) { '[portable]' } else { '[parent]' }
                    Write-Host ("  [{0}] {1} {2}" -f ($i + 1), $allBackups[$i].Name, $locTag)
                }
                $pick = (Read-Host "Snapshot # (blank to cancel)").Trim()
                $idx  = 0
                if (-not ([int]::TryParse($pick, [ref]$idx) -and $idx -ge 1 -and $idx -le $allBackups.Count)) { continue }
                if (Copy-SaveTree -SrcDir $allBackups[$idx - 1].FullName -DstDir $PortableSaveDir -AutoBackup -BackupTag 'portable') {
                    Write-Host "`nRestored $($allBackups[$idx - 1].Name) -> Portable saves" -ForegroundColor Green
                }
                Read-Host "`nPress Enter to continue"
            }
            '3' {
                $zips = @()
                if (Test-Path $BackupRoot) {
                    $zips += @(Get-ChildItem $BackupRoot -Filter '*.zip' -File -ErrorAction SilentlyContinue)
                }
                $parentBak = Join-Path (Split-Path $PortableRoot -Parent) 'save-backups'
                if ((Test-Path $parentBak) -and ($parentBak -ne $BackupRoot)) {
                    $zips += @(Get-ChildItem $parentBak -Filter '*.zip' -File -ErrorAction SilentlyContinue)
                }
                $zips = @($zips | Sort-Object LastWriteTime -Descending)
                if ($zips.Count -gt 0) {
                    Write-Host "`nDetected .zip archives:" -ForegroundColor Cyan
                    for ($i = 0; $i -lt $zips.Count; $i++) {
                        Write-Host ("  [{0}] {1}" -f ($i + 1), $zips[$i].FullName)
                    }
                }
                Write-Host "`nNote: Keep SaveMod ON ([P]) when launching with imported unencrypted PS5 saves." -ForegroundColor DarkYellow
                $srcAns = (Read-Host "Pick # above or paste path to PS5 .zip / folder / JSAV / chives.dat").Trim().Trim('"')
                if (-not $srcAns) { continue }
                $n = 0
                $srcPath = if ([int]::TryParse($srcAns, [ref]$n) -and $n -ge 1 -and $n -le $zips.Count) {
                    $zips[$n - 1].FullName
                } else {
                    $srcAns
                }
                $autoAns = (Read-Host "Move other story saves aside so game auto-loads this one? (Y/n)").Trim().ToUpper()
                $null = Invoke-ImportPs5Save -InputPath $srcPath -AutoLoad:($autoAns -ne 'N')
                Read-Host "`nPress Enter to continue"
            }
            '4' {
                $null = Invoke-AppDataSaveImporter
            }
            '5' {
                $ext = Get-ExternalSaveProfiles
                if ($ext.Count -eq 0) {
                    Write-Host "`nNo legacy AppData VIctory installs detected on this PC." -ForegroundColor Yellow
                    Read-Host "Press Enter to continue"
                    continue
                }
                $keys = @($ext.Keys)
                Write-Host "`nSync Portable saves TO:" -ForegroundColor Cyan
                for ($i = 0; $i -lt $keys.Count; $i++) {
                    Write-Host ("  [{0}] {1}" -f ($i + 1), $ext[$keys[$i]].Name)
                }
                Write-Host "  [A] ALL detected AppData installs"
                $dstAns = (Read-Host "Destination").Trim().ToUpper()
                $targets = if ($dstAns -eq 'A' -or $dstAns -eq 'ALL') {
                    $keys
                } else {
                    $n = 0
                    if ([int]::TryParse($dstAns, [ref]$n) -and $n -ge 1 -and $n -le $keys.Count) { @($keys[$n - 1]) } else { @() }
                }
                foreach ($tk in $targets) {
                    if (Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $ext[$tk].DataDir -AutoBackup -BackupTag $tk) {
                        Write-Host "Synced Portable -> $($ext[$tk].Name)" -ForegroundColor Green
                    }
                }
                Read-Host "`nPress Enter to continue"
            }
            '6' {
                New-Item -ItemType Directory -Path $BackupRoot, $DataDir -Force | Out-Null
                Start-Process explorer.exe $BackupRoot
                Start-Process explorer.exe $DataDir
            }
            'B' { return }
            'Q' { return }
        }
    }
}

# === Game Launch ===

function Invoke-LaunchGame([switch]$SyncNoRelay) {
    $exe = Get-VictoryExe
    if (-not $exe) {
        Write-Host "`nvictory.exe not found! Starting dependency check & build..." -ForegroundColor Yellow
        if (-not (Invoke-BuildVictory)) { return }
        $exe = Get-VictoryExe
        if (-not $exe) { return }
    } elseif (-not $DryRun -and -not $AutoLaunch -and $Action -eq 'menu' -and (Test-BuildStale)) {
        Write-Host "`n[!] Source files in .\src\ are newer than $exe." -ForegroundColor Yellow
        $reb = (Read-Host "Rebuild victory.exe before launching? (y/N)").Trim().ToUpper()
        if ($reb -eq 'Y') {
            if (-not (Invoke-BuildVictory)) { return }
            $exe = Get-VictoryExe
        }
    }

    if (-not $State.gameDir -or -not (Test-Path (Join-Path $State.gameDir 'game_scarlett_master.exe'))) {
        Write-Host "`nGame directory is not linked (or game_scarlett_master.exe missing)." -ForegroundColor Yellow
        if (-not (Invoke-LinkGameDir)) { return }
    }
    $gameExe = Join-Path $State.gameDir 'game_scarlett_master.exe'
    if (-not (Test-Path $gameExe)) {
        Write-Host "Cannot launch: $gameExe not found." -ForegroundColor Red
        return
    }

    Write-PortableConfig

    $saved = @{}
    function Set-TmpEnv([string]$VarName, [string]$Value) {
        if (-not $saved.ContainsKey($VarName)) {
            $saved[$VarName] = [Environment]::GetEnvironmentVariable($VarName, 'Process')
        }
        [Environment]::SetEnvironmentVariable($VarName, $Value, 'Process')
    }

    try {
        Set-TmpEnv 'VICTORY_CONFIG' $ConfigFile

        # Clear potentially stale optional vars before applying current profile
        foreach ($k in 'VICTORY_UP_QUEUE', 'VICTORY_JOIN_BARRIERS', 'VICTORY_PORT_CONSTANTS', 'VICTORY_PORT_DESCRIPTORS',
            'VICTORY_PORT_GUARD', 'VICTORY_PORT_JOURNAL', 'VICTORY_ASK_SPREAD', 'VICTORY_SYNC_FINE',
            'VICTORY_PORT_CBV', 'VICTORY_PORT_BUFFERS', 'VICTORY_INPLACE', 'VICTORY_INPLACE_MB',
            'VICTORY_HEAP_SYNC_IDLE', 'VICTORY_UNDER_WIDE', 'VICTORY_LAND_ECHO', 'VICTORY_FSR_FRAMEGEN',
            'VICTORY_THIN_THREADS', 'VICTORY_LAND_THREADS', 'VICTORY_TRAINER', 'VICTORY_TRAINER_CASH',
            'VICTORY_ALLOCATOR_TRIM', 'VICTORY_ALLOCATOR_TRIM_S', 'VICTORY_SLOT_EVICT',
            'VICTORY_SLOT_EVICT_PERCENT', 'VICTORY_SLOT_EVICT_LOW_PERCENT', 'VICTORY_SLOT_EVICT_MB',
            'VICTORY_BINDLESS_FEEDBACK', 'VICTORY_BINDLESS_FEEDBACK_EVERY', 'VICTORY_BINDLESS_IDLE_S',
            'VICTORY_GPU_DETILE', 'VICTORY_GPU_DETILE_VERIFY', 'VICTORY_GPU_DETILE_TRIM',
            'VICTORY_GPU_DETILE_RAW_MB', 'VICTORY_GPU_DETILE_OUT_MB', 'VICTORY_GPU_DETILE_SMALL_MB',
            'VICTORY_GPU_DETILE_TRIM_S', 'VICTORY_HANG_WATCH_S') {
            Set-TmpEnv $k $null
        }

        $logicalCores = [Environment]::ProcessorCount
        $thinThreads  = if ($logicalCores -ge 16) { '6' } else { '4' }
        $landThreads  = if ($logicalCores -ge 16) { '4' } elseif ($logicalCores -ge 12) { '3' } else { '2' }

        if ($SyncNoRelay) {
            # Sync / No-Relay diagnostic launch (parity with multi-launcher Sync mode)
            Set-TmpEnv 'VICTORY_RELAY'          '0'
            Set-TmpEnv 'VICTORY_D3D12_DRED'     'light'
            Set-TmpEnv 'VICTORY_SKIP_PIPELINES' 'none'
            Set-TmpEnv 'VICTORY_TEXTURE_POOL'   '1'
            Set-TmpEnv 'VICTORY_POOL_BLOCK_MB'  '16'
        } else {
            # === EXACT Tuned Low-VRAM Preset ===
            $lowVramEnv = [ordered]@{
                VICTORY_TEXTURE_NO_WAIT     = '1'
                VICTORY_RELAY               = '2'
                VICTORY_WIDE_BACK           = '1'
                VICTORY_CARD_REHASH_RUNS    = '1'
                VICTORY_JOIN_COPIES         = '1'
                VICTORY_INDIRECT_WINDOW     = '1'
                VICTORY_RELAY_COPY          = '1'
                VICTORY_CARD_STEPS          = '2'
                VICTORY_INDIRECT_BATCH      = '2'
                VICTORY_MAP_THREADS         = '1'
                VICTORY_TITLE_PRIORITIES    = '0'
                VICTORY_CARD_AWAKE          = '1'
                VICTORY_SHOW_AFTER          = '1'
                VICTORY_FETCH_CHECK         = '1'
                VICTORY_D3D12_DRED          = 'light'
                VICTORY_SKIP_PIPELINES      = 'none'
                VICTORY_THIN                = '1'
                VICTORY_THIN_THREADS        = $thinThreads
                VICTORY_LAND_THREADS        = $landThreads
                VICTORY_JOIN_PARTS          = '1'
                VICTORY_UPLOAD_AHEAD        = '1'
                VICTORY_CARD_BUFFERS_MIN_KB = '64'
                VICTORY_CARD_BUFFERS_MB     = '1024'
                VICTORY_TEXTURE_POOL        = '1'
                VICTORY_POOL_BLOCK_MB       = '16'
                VICTORY_LEVELS_ON_DEMAND    = '0'
            }
            foreach ($kv in $lowVramEnv.GetEnumerator()) { Set-TmpEnv $kv.Key $kv.Value }

            # Renderer Ports (cpu = default, full = +CBV/BUFFERS/INPLACE 1GB, off = none)
            if ($State.portsMode -in @('cpu', 'full') -and -not $State.safeMode) {
                $portEnv = [ordered]@{
                    VICTORY_UP_QUEUE         = '1'
                    VICTORY_JOIN_BARRIERS    = '1'
                    VICTORY_PORT_CONSTANTS   = '1'
                    VICTORY_PORT_DESCRIPTORS = '1'
                    VICTORY_PORT_GUARD       = '1'
                    VICTORY_PORT_JOURNAL     = '1'
                    VICTORY_ASK_SPREAD       = '1'
                    VICTORY_SYNC_FINE        = '1'
                }
                if ($State.portsMode -eq 'full') {
                    $portEnv['VICTORY_PORT_CBV']     = '1'
                    $portEnv['VICTORY_PORT_BUFFERS'] = '1'
                    $portEnv['VICTORY_INPLACE']      = '1'
                    $portEnv['VICTORY_INPLACE_MB']   = '1024'
                }
                foreach ($kv in $portEnv.GetEnumerator()) { Set-TmpEnv $kv.Key $kv.Value }
            }

            if ($State.safeMode) {
                Set-TmpEnv 'VICTORY_THIN'           '0'
                Set-TmpEnv 'VICTORY_JOIN_PARTS'     '0'
                Set-TmpEnv 'VICTORY_UPLOAD_AHEAD'   '0'
                Set-TmpEnv 'VICTORY_CARD_STEPS'     '0'
                Set-TmpEnv 'VICTORY_UNDER_WIDE'     '0'
                Set-TmpEnv 'VICTORY_LAND_ECHO'      '0'
                Set-TmpEnv 'VICTORY_HEAP_SYNC_IDLE' '1'
            } elseif ($State.heapSyncIdle) {
                Set-TmpEnv 'VICTORY_HEAP_SYNC_IDLE' '1'
            }

            # Record title pipelines asynchronously during load so [B] (`victory warm`) can precompile PSOs offline.
            Set-TmpEnv 'VICTORY_PIPELINE_BOOK' '1'

            # Opt-in Memory Patch (RDNA 2 12 GB + 16 MiB pool vetted subset:
            # GPU Detile on fixed 256/256 MB rings + 20s hang watch; uses standard warmed host-pipelines.bin.
            # SlotEvict / BindlessFeedback / AllocTrim stay OFF in preset to avoid 16 MiB pool fragmentation,
            # parked black player textures, and 30s allocator stutter waves; still available opt-in via env vars).
            if ($State.memoryStackOn -and -not $State.safeMode) {
                $memStackEnv = [ordered]@{
                    VICTORY_UPLOAD_AHEAD      = '0'
                    VICTORY_GPU_DETILE        = '1'
                    VICTORY_GPU_DETILE_VERIFY = '0'
                    VICTORY_GPU_DETILE_TRIM   = '0'
                    VICTORY_GPU_DETILE_RAW_MB = '256'
                    VICTORY_GPU_DETILE_OUT_MB = '256'
                    VICTORY_HANG_WATCH_S      = '20'
                }
                foreach ($kv in $memStackEnv.GetEnumerator()) { Set-TmpEnv $kv.Key $kv.Value }
            }
        }

        # Ambient (chroma-safe dynamic 0.8 + air 1.5 default, or flat constant:0.2)
        if ($State.neutralAmbient) {
            Set-TmpEnv 'VICTORY_AMBIENT'     'constant:0.2'
            Set-TmpEnv 'VICTORY_AMBIENT_AIR' $null
        } else {
            Set-TmpEnv 'VICTORY_AMBIENT'     '0.8'
            Set-TmpEnv 'VICTORY_AMBIENT_AIR' '1.5'
        }

        # Upscaler (bundled .\fsr\ DX12 DLLs for FSR4 / FSR3.1, or Victory OWN temporal)
        $scale    = if ($State.renderScale) { $State.renderScale } else { '0.67' }
        $useFsrPc = ($State.upscalerMode -eq 'fsr4' -or $State.upscalerMode -eq 'fsr3')
        if ($useFsrPc) {
            $ffxPath = if (Test-Path (Join-Path $FsrDir 'amd_fidelityfx_loader_dx12.dll')) { $FsrDir } else { $State.gameDir }
            Set-TmpEnv 'VICTORY_OWN_UPSCALER'   '0'
            Set-TmpEnv 'VICTORY_FIDELITYFX_DIR' $ffxPath
            if ($State.upscalerMode -eq 'fsr3') {
                Set-TmpEnv 'VICTORY_FIDELITYFX_VERSION' '3.1.6'
            } else {
                Set-TmpEnv 'VICTORY_FIDELITYFX_VERSION' $null
            }
            if ($scale -eq '0.67') {
                Set-TmpEnv 'VICTORY_RENDER_SCALE' $null
            } else {
                Set-TmpEnv 'VICTORY_RENDER_SCALE' $scale
            }
        } else {
            Set-TmpEnv 'VICTORY_FIDELITYFX_DIR'     $null
            Set-TmpEnv 'VICTORY_FIDELITYFX_VERSION' $null
            if ($scale -eq '1.0' -or $scale -eq '1') {
                Set-TmpEnv 'VICTORY_OWN_UPSCALER' '0'
                Set-TmpEnv 'VICTORY_RENDER_SCALE' '1.0'
            } else {
                Set-TmpEnv 'VICTORY_OWN_UPSCALER' '1'
                Set-TmpEnv 'VICTORY_RENDER_SCALE' $scale
            }
        }

        # Display, IJKL Controls, SaveMod, FSR 3.1 Frame Generation
        Set-TmpEnv 'VICTORY_DISPLAY_MODE' $State.displayMode
        if ($State.ijklOn)    { Set-TmpEnv 'VICTORY_CONTROLS' '0' } else { Set-TmpEnv 'VICTORY_CONTROLS' $null }
        if ($State.saveModOn) { Set-TmpEnv 'VICTORY_PATCH' $DefaultSavePatch } else { Set-TmpEnv 'VICTORY_PATCH' $null }

        $useFrameGen = $State.frameGenOn -and (-not $SyncNoRelay) -and (-not $State.safeMode)
        if ($useFrameGen) {
            Set-TmpEnv 'VICTORY_FSR_FRAMEGEN' '1'
        } else {
            Set-TmpEnv 'VICTORY_FSR_FRAMEGEN' $null
        }

        $trainerCashVal = if ($State.trainerCash -and ([int]$State.trainerCash -gt 0)) { [string]$State.trainerCash } else { '250000' }
        if ($State.trainerOn) {
            Set-TmpEnv 'VICTORY_TRAINER'      '1'
            Set-TmpEnv 'VICTORY_TRAINER_CASH' $trainerCashVal
        } else {
            Set-TmpEnv 'VICTORY_TRAINER'      $null
            Set-TmpEnv 'VICTORY_TRAINER_CASH' $null
        }

        $consoleArg = if ($State.consoleMode) { $State.consoleMode } else { 'series-s' }
        $runArgs    = @('run', $gameExe, '--execute', '--console', $consoleArg)

        $upTag    = switch ($State.upscalerMode) { 'fsr4' { 'FSR4_PC(4.1.2)' } 'fsr3' { 'FSR3.1_PC(3.1.6)' } default { 'OWN_TEMPORAL' } }
        $ambTag   = if ($State.neutralAmbient) { 'constant:0.2' } else { '0.8 + AIR=1.5' }
        $portsTag = if ($SyncNoRelay) { 'SYNC (NO RELAY)' } elseif ($State.safeMode -or $State.portsMode -eq 'off') { 'OFF' } elseif ($State.portsMode -eq 'cpu') { 'CPU(1,2,6,7+UP_QUEUE+JOIN_BARRIERS+ASK_SPREAD+SYNC_FINE)' } else { 'FULL(+CBV,BUFFERS,INPLACE=1GB)' }

        Write-Host "`nLaunching VIctory Low-VRAM Portable..." -ForegroundColor Cyan
        Write-Host "  Binary  : $exe" -ForegroundColor DarkGray
        Write-Host "  Config  : $ConfigFile" -ForegroundColor DarkGray
        Write-Host "  Display : $($State.displayMode) | $($consoleArg.ToUpper()) | Upscaler=$upTag | Scale=$scale" -ForegroundColor Yellow
        if ($SyncNoRelay) {
            Write-Host "  Mode    : SYNC / NO RELAY (VICTORY_RELAY=0, diagnostic)" -ForegroundColor DarkYellow
        } else {
            Write-Host "  Preset  : THIN=1(${thinThreads}T) + LAND=${landThreads}T + CARD_STEPS=2 + TEX_POOL=16MB + FETCH_CHECK=1 + AMBIENT=$ambTag" -ForegroundColor Yellow
            Write-Host "  Ports   : $portsTag" -ForegroundColor Green
        }
        if ($useFsrPc) {
            Write-Host "  FSR Dir : $($env:VICTORY_FIDELITYFX_DIR)" -ForegroundColor Green
            if ($consoleArg -ne 'series-s') {
                Write-Host "  Warning : GTA VI only invokes FidelityFX FSR on the series-s console profile!" -ForegroundColor DarkYellow
            }
        }
        if ($useFrameGen) {
            Write-Host "  FrameGen: ON (FSR 3.1 Frame Generation 2x + Series S HUD-less plane)" -ForegroundColor Magenta
            if (-not $useFsrPc) {
                Write-Host "  Warning : FSR 3 FrameGen needs FSR4 PC or FSR3.1 PC upscaler enabled ([F]) to capture depth & motion vectors!" -ForegroundColor DarkYellow
            }
        }
        if ($State.saveModOn)    { Write-Host "  SaveMod : ON (in-memory unencrypted saves)" -ForegroundColor Green }
        if ($State.memoryStackOn -and (-not $SyncNoRelay) -and (-not $State.safeMode)) {
            Write-Host "  MemPatch: ON (GPU Detile 256MB Fixed + UploadAhead=0 + HangWatch 20s; standard host-pipelines.bin)" -ForegroundColor Green
        }
        if ($State.trainerOn)    { Write-Host ("  Trainer : ON (F1=HUD | F5=Heal | F6=GodMode | F7=+`${0:N0} [Pkt<=19.5k / Chk<=2M] | F8=Status | F9=ClearWanted)" -f [int64]$trainerCashVal) -ForegroundColor Magenta }
        if ($State.ijklOn)       { Write-Host "  Controls: IJKL camera / classic pad (VICTORY_CONTROLS=0)" -ForegroundColor Cyan }
        if ($State.heapSyncIdle) { Write-Host "  HangGrd : HEAP_SYNC_IDLE=1" -ForegroundColor Cyan }
        if ($State.safeMode)     { Write-Host "  SafeMode: ON (THIN=0, CARD_STEPS=0, PORTS=OFF, HEAP_SYNC_IDLE=1)" -ForegroundColor DarkYellow }

        $logFile = Join-Path $LogDir 'last-victory.log'
        Write-Host "  Log     : $logFile`n" -ForegroundColor DarkGray

        if ($DryRun) {
            Write-Host "[DryRun] Environment validated; skipping launch." -ForegroundColor Green
            return
        }

        New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
        if (Test-Path $logFile) {
            try { Copy-Item -Path $logFile -Destination (Join-Path $LogDir 'prev-victory.log') -Force } catch {}
        }
        $fs = [IO.File]::Open($logFile, [IO.FileMode]::Create, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite)
        $sw = New-Object IO.StreamWriter($fs, [Text.UTF8Encoding]::new($false))
        $sw.AutoFlush = $true
        $ansiRe = [regex]'\x1b\[[0-9;]*[A-Za-z]'
        try {
            $sw.WriteLine("=== $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') | VIctory Low-VRAM Portable ===")
            $sw.WriteLine("CMD: $exe $($runArgs -join ' ')")
            $sw.WriteLine("ENV: CONSOLE=$consoleArg DISPLAY=$($env:VICTORY_DISPLAY_MODE) RELAY=$($env:VICTORY_RELAY) THIN_T=$($env:VICTORY_THIN_THREADS) LAND_T=$($env:VICTORY_LAND_THREADS) UPSCALER=$upTag SCALE=$scale PORTS=$($State.portsMode) FRAMEGEN=$(if ($useFrameGen) {'ON'} else {'OFF'}) MEMSTACK=$(if ($State.memoryStackOn -and -not $SyncNoRelay -and -not $State.safeMode) {'ON'} else {'OFF'}) TRAINER=$(if ($State.trainerOn) {"ON($trainerCashVal)"} else {'OFF'}) AMBIENT=$($env:VICTORY_AMBIENT) AIR=$($env:VICTORY_AMBIENT_AIR) FFX_DIR=$($env:VICTORY_FIDELITYFX_DIR) HEAP_SYNC_IDLE=$($env:VICTORY_HEAP_SYNC_IDLE) PATCH=$(if ($State.saveModOn) {'ON'} else {'OFF'}) IJKL=$(if ($State.ijklOn) {'ON'} else {'OFF'})")
            $sw.WriteLine("")
            $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
            & $exe @runArgs 2>&1 | ForEach-Object {
                $line = if ($_ -is [Management.Automation.ErrorRecord]) { $_.Exception.Message } else { "$_" }
                [Console]::WriteLine($line)
                $sw.WriteLine($ansiRe.Replace($line, ''))
            }
            $ErrorActionPreference = $prev
        } finally {
            $sw.Dispose()
            $fs.Dispose()
        }
        if ($LASTEXITCODE -ne 0) {
            Write-Host "`nvictory.exe exited with code $LASTEXITCODE." -ForegroundColor Yellow
        }
    } finally {
        foreach ($kv in $saved.GetEnumerator()) {
            [Environment]::SetEnvironmentVariable($kv.Key, $kv.Value, 'Process')
        }
    }
}

# === Main Startup & CLI Dispatch ===
Load-Settings

if ($AutoLaunch -or ($Action -and $Action -ne 'menu')) {
    $effectiveAction = if ($AutoLaunch) { 'launch' } else { $Action }
    switch ($effectiveAction) {
        'launch' { Invoke-LaunchGame -SyncNoRelay:$NoRelay }
        'build'  { $ok = Invoke-BuildVictory -ForceClean:$Force; if (-not $ok) { exit 1 } }
        'warm'      { Invoke-WarmShaders }
        'warm-psos' { Invoke-WarmPsos }
        'saves'  { Invoke-SaveManager }
        'backup-saves' {
            New-Item -ItemType Directory -Path $BackupRoot -Force | Out-Null
            $snap = if ($Name) { $Name } else { "portable-$(Get-Date -Format 'yyyyMMdd-HHmm')" }
            $snap = $snap -replace '[\\/:*?"<>|]', '_'
            $dst  = Join-Path $BackupRoot $snap
            if (Copy-SaveTree -SrcDir $PortableSaveDir -DstDir $dst) {
                Write-Host "Saved snapshot: $dst" -ForegroundColor Green
            } else { exit 1 }
        }
        'import-ps5' {
            if (-not $Source) { Write-Error "Pass -Source <path-to-zip-folder-or-chives.dat>"; exit 1 }
            $ok = Invoke-ImportPs5Save -InputPath $Source -AutoLoad
            if (-not $ok) { exit 1 }
        }
        'import-appdata' {
            $ok = Invoke-AppDataSaveImporter -SelectSource $Source
            if (-not $ok) { exit 1 }
        }
    }
    exit 0
}

# First-run check: if victory.exe is absent, offer dep check + build right away
if (-not (Get-VictoryExe) -and -not $DryRun) {
    Show-Banner
    Write-Host "  [!] victory.exe was not found in .\bin\ or .\src\target\release\." -ForegroundColor Yellow
    $ans = (Read-Host "  Check compiler dependencies and build victory.exe now? (Y/n)").Trim().ToUpper()
    if ($ans -ne 'N') {
        $null = Invoke-BuildVictory
        Read-Host "`nPress Enter to continue to menu"
    }
}

# === Interactive Menu Loop ===
while ($true) {
    Show-Banner

    $exePath   = Get-VictoryExe
    $isStale   = Test-BuildStale
    if ($exePath) {
        $exeInfo   = Get-Item $exePath
        $exeStamp  = $exeInfo.LastWriteTime.ToString('yyyy-MM-dd HH:mm')
        $exeStatus = if ($isStale) { "STALE ($exeStamp - .\src\ modified, press [5] to rebuild)" } else { "READY ($exeStamp)" }
        $exeColor  = if ($isStale) { 'Yellow' } else { 'Green' }
    } else {
        $exeStatus = "NOT BUILT (use [5] to build)"
        $exeColor  = 'Red'
    }

    $fsrReady  = (Test-Path (Join-Path $FsrDir 'amd_fidelityfx_loader_dx12.dll')) -and (Test-Path (Join-Path $FsrDir 'amd_fidelityfx_upscaler_dx12.dll'))
    $fgReady   = Test-Path (Join-Path $FsrDir 'amd_fidelityfx_framegeneration_dx12.dll')
    $fsrLabel  = if ($fsrReady -and $fgReady) { "BUNDLED (FSR 4.1.2 + FSR 3.1.6 + FSR 3.1 FG in .\fsr\)" } elseif ($fsrReady) { "BUNDLED (FSR 4.1.2 + FSR 3.1.6 in .\fsr\; FG DLL missing)" } else { "MISSING from .\fsr\" }
    $gameOk    = $State.gameDir -and (Test-Path (Join-Path $State.gameDir 'game_scarlett_master.exe'))
    $gameText  = if ($gameOk) { $State.gameDir } elseif ($State.gameDir) { "$($State.gameDir) [exe missing!]" } else { "NOT LINKED (use [6] to link)" }
    $gameColor = if ($gameOk) { 'Green' } else { 'Yellow' }

    $saveSum   = Get-SaveSummary $PortableSaveDir
    $saveText  = if ($saveSum.Slots.Count -gt 0) {
        "$($saveSum.Slots -join ', ') ($([math]::Round($saveSum.Bytes / 1KB, 0)) KB, $($saveSum.Latest.ToString('MM-dd HH:mm')))"
    } elseif ($saveSum.HasSaves) {
        "Profile only (use [4] Save Manager to import/pull saves)"
    } else {
        "Empty (use [4] Save Manager to import/pull saves)"
    }
    $saveColor = if ($saveSum.Slots.Count -gt 0) { 'Green' } elseif ($saveSum.HasSaves) { 'Yellow' } else { 'DarkGray' }

    $consoleNote = if ($State.consoleMode -eq 'series-s') { "SERIES-S (--console series-s, required for FSR)" } else { "SERIES-X (--console series-x; note: FSR needs Series S)" }

    Write-Host "  Binary   : " -NoNewline; Write-Host $exeStatus   -ForegroundColor $exeColor
    Write-Host "  Game Dir : " -NoNewline; Write-Host $gameText    -ForegroundColor $gameColor
    Write-Host "  Saves    : " -NoNewline; Write-Host $saveText    -ForegroundColor $saveColor
    Write-Host "  FSR DLLs : " -NoNewline; Write-Host $fsrLabel   -ForegroundColor $(if ($fsrReady) { 'Green' } else { 'Red' })
    Write-Host "  Console  : " -NoNewline; Write-Host $consoleNote -ForegroundColor $(if ($State.consoleMode -eq 'series-s') { 'Yellow' } else { 'DarkYellow' })
    Write-Host ""
    Write-Host "  Display  : " -NoNewline; Write-Host $State.displayMode -ForegroundColor Cyan -NoNewline
    Write-Host "  |  Scale: " -NoNewline; Write-Host $State.renderScale -ForegroundColor Magenta -NoNewline
    Write-Host "  |  Upscaler: " -NoNewline
    $upLabel = switch ($State.upscalerMode) { 'fsr4' { 'FSR4 PC' } 'fsr3' { 'FSR3.1 PC' } default { 'OWN' } }
    Write-Host $upLabel -ForegroundColor $(if ($State.upscalerMode -eq 'fsr4') { 'Green' } elseif ($State.upscalerMode -eq 'fsr3') { 'Cyan' } else { 'Yellow' }) -NoNewline
    Write-Host "  |  FrameGen: " -NoNewline; Write-Host $(if ($State.frameGenOn) { 'FSR3 2x' } else { 'OFF' }) -ForegroundColor $(if ($State.frameGenOn) { 'Magenta' } else { 'DarkGray' }) -NoNewline
    Write-Host "  |  Ports: " -NoNewline; Write-Host $State.portsMode.ToUpper() -ForegroundColor Green
    Write-Host "  SaveMod  : " -NoNewline; Write-Host $(if ($State.saveModOn) { 'ON' } else { 'OFF' }) -ForegroundColor $(if ($State.saveModOn) { 'Green' } else { 'DarkGray' }) -NoNewline
    Write-Host "  |  IJKL: " -NoNewline; Write-Host $(if ($State.ijklOn) { 'ON' } else { 'OFF' }) -ForegroundColor $(if ($State.ijklOn) { 'Green' } else { 'DarkGray' }) -NoNewline
    Write-Host "  |  Ambient: " -NoNewline; Write-Host $(if ($State.neutralAmbient) { 'Constant 0.2' } else { 'Dynamic 0.8 + Air' }) -ForegroundColor Cyan -NoNewline
    Write-Host "  |  HeapSync: " -NoNewline; Write-Host $(if ($State.heapSyncIdle) { 'ON' } else { 'OFF' }) -ForegroundColor $(if ($State.heapSyncIdle) { 'Cyan' } else { 'DarkGray' }) -NoNewline
    Write-Host "  |  Safe: " -NoNewline; Write-Host $(if ($State.safeMode) { 'ON' } else { 'OFF' }) -ForegroundColor $(if ($State.safeMode) { 'Yellow' } else { 'DarkGray' })
    $menuCores = [Environment]::ProcessorCount
    $menuThin  = if ($menuCores -ge 16) { 6 } else { 4 }
    $menuLand  = if ($menuCores -ge 16) { 4 } elseif ($menuCores -ge 12) { 3 } else { 2 }
    $cashNum   = if ($State.trainerCash) { [int64]$State.trainerCash } else { 250000 }
    $cashTag   = if ($cashNum -ge 1000000) { ("`${0:0.#}M" -f ($cashNum / 1000000.0)) } elseif ($cashNum -ge 1000) { ("`${0:0.#}k" -f ($cashNum / 1000.0)) } else { "`$$cashNum" }
    Write-Host "  Threads  : " -NoNewline; Write-Host "THIN=${menuThin}T / LAND=${menuLand}T" -ForegroundColor DarkCyan -NoNewline
    Write-Host "  |  MemPatch: " -NoNewline; Write-Host $(if ($State.memoryStackOn) { 'ON (GPU Detile 256MB)' } else { 'OFF' }) -ForegroundColor $(if ($State.memoryStackOn) { 'Green' } else { 'DarkGray' }) -NoNewline
    Write-Host "  |  Trainer: " -NoNewline; Write-Host $(if ($State.trainerOn) { "ON ($cashTag | F1=HUD F5-F9)" } else { "OFF ($cashTag)" }) -ForegroundColor $(if ($State.trainerOn) { 'Magenta' } else { 'DarkGray' })
    Write-Host ""
    Write-Host "  --- Actions ---" -ForegroundColor White
    $fgTag = if ($State.frameGenOn) { ' + FG2x' } else { '' }
    Write-Host "  [1] Launch GTA VI  (Fast: $($State.consoleMode.ToUpper()) + $upLabel @ $($State.renderScale)$fgTag + Ports=$($State.portsMode.ToUpper()))" -ForegroundColor Green
    Write-Host "  [2] Launch GTA VI  (Sync / No Relay diagnostic: VICTORY_RELAY=0)"
    Write-Host "  [M] OFFICIAL TESTING PRESET (Series S, 1080p, FSR4 @ 0.67, FG2x, CPU Ports, Trainer ON, SaveMod+IJKL)" -ForegroundColor Magenta
    Write-Host "  [E] OFFICIAL TESTING BUILD WITH MEMORY PATCH (Same as [M] + GPU Detile 256MB [V] ON; standard shader cache)" -ForegroundColor Cyan
    Write-Host "  [3] Warm Shaders   ([W] also works - pre-translates all shaders from shaders.rpf into .\cache\shaders\)" -ForegroundColor Cyan
    $knownPsoFile = Join-Path $CacheDir 'pipelines\known-pipelines.bin'
    $psoHint = if (Test-Path $knownPsoFile) { "ready ($([math]::Round((Get-Item $knownPsoFile).Length / 1MB, 1)) MB recorded) - precompile D3D12 PSOs offline" } else { "launch once to record title PSOs, then precompile offline" }
    Write-Host "  [B] Precompile PSOs ($psoHint)" -ForegroundColor DarkCyan
    Write-Host "  [4] Save Manager   (Backup, restore, PS5 save import, pull/sync AppData saves)" -ForegroundColor Yellow
    $extSaves     = Get-ExternalSaveProfiles
    $extCount     = $extSaves.Count
    $extHintColor = if ($extCount -gt 0) { 'Green' } else { 'DarkGray' }
    $extHintText  = if ($extCount -gt 0) { "found $extCount in %LOCALAPPDATA%\victory*: $(($extSaves.Keys) -join ', ')" } else { "scans %LOCALAPPDATA%\victory* & victory-*" }
    Write-Host "  [I] Save Importer  " -ForegroundColor Magenta -NoNewline
    Write-Host "($extHintText)" -ForegroundColor $extHintColor
    Write-Host "  [5] Build / Re-Build victory.exe (compiles .\src\ with --release --locked -> .\bin\)"
    Write-Host "  [6] Link / Change Game Directory"
    Write-Host "  [7] Check / Install Compiler Dependencies (Rust $PinnedToolchain + MSVC Build Tools)"
    Write-Host ""
    Write-Host "  --- Settings ---" -ForegroundColor White
    Write-Host "  [D] Cycle Display Mode    (1920x1080 / 1280x720 / 2560x1440 / 3840x2160)"
    Write-Host "  [R] Cycle Render Scale    (0.67 Qual / 0.6 Bal / 0.5 Perf / 0.75 / 1.0 Native / 0.334)"
    Write-Host "  [F] Cycle Upscaler        (FSR4 PC / FSR3.1 PC / OWN temporal)"
    Write-Host "  [N] Toggle FSR3 FrameGen  (2x frame interpolation + Series S HUD-less; pairs with FSR4/FSR3)"
    Write-Host "  [O] Cycle Renderer Ports  (CPU [recommended] / FULL [+CBV, 1GB inplace] / OFF)"
    Write-Host "  [V] Toggle GPU Detile     (Opt-in Memory Patch: GPU Detile 256MB Fixed + UploadAhead=0 + HangWatch 20s)"
    Write-Host "  [G] Toggle Ambient Mode   (Dynamic 0.8 + Air 1.5 / Constant 0.2)"
    Write-Host "  [H] Toggle HeapSyncIdle   (VICTORY_HEAP_SYNC_IDLE=1; RDNA 2 hang guard)"
    Write-Host "  [J] Toggle Safe Mode      (THIN=0, CARD_STEPS=0, PORTS=OFF, HEAP_SYNC_IDLE=1)"
    Write-Host "  [K] Toggle IJKL Camera    (VICTORY_CONTROLS=0, RDP-friendly)"
    Write-Host "  [P] Toggle SaveMod Patch  (in-memory unencrypted saves)"
    Write-Host "  [T] Toggle Trainer        (save-safe: F1=HUD, F5=Heal, F6=GodMode, F7=+Cash, F8=Status, F9=ClearWanted)"
    Write-Host "  [C] Cycle Trainer Cash    (`$250k / `$500k / `$1M / `$5k / `$20k / `$50k / `$100k)"
    Write-Host "  [S] Toggle Console        (Series S [required for FSR] / Series X)"
    Write-Host "  [Q] Quit"
    Write-Host ""

    if ($DryRun) {
        Invoke-LaunchGame -SyncNoRelay:$NoRelay
        break
    }

    $choice = (Read-Host "  Select option").Trim().ToUpper()
    switch ($choice) {
        '1' { Save-Settings; Invoke-LaunchGame; Read-Host "`nPress Enter to return to menu" }
        '2' { Save-Settings; Invoke-LaunchGame -SyncNoRelay; Read-Host "`nPress Enter to return to menu" }
        'M' { Reset-OfficialTestingPreset; Invoke-LaunchGame; Read-Host "`nPress Enter to return to menu" }
        'E' { Reset-OfficialTestingPreset -WithMemoryPatch; Invoke-LaunchGame; Read-Host "`nPress Enter to return to menu" }
        '3' { Save-Settings; Invoke-WarmShaders; Read-Host "`nPress Enter to return to menu" }
        'W' { Save-Settings; Invoke-WarmShaders; Read-Host "`nPress Enter to return to menu" }
        'B' {
            Save-Settings
            $psoMode = (Read-Host "  [1] Fast (--used: gameplay PSOs first) or [2] Full (ALL recorded PSOs, resumable with Ctrl+C)? [1/2, default 2]").Trim()
            Invoke-WarmPsos -UsedOnly:($psoMode -eq '1')
            Read-Host "`nPress Enter to return to menu"
        }
        '4' { Invoke-SaveManager }
        'I' { $null = Invoke-AppDataSaveImporter }
        '5' {
            $cleanAns = (Read-Host "Clean victory crate before rebuilding? (y/N)").Trim().ToUpper()
            $null = Invoke-BuildVictory -ForceClean:($cleanAns -eq 'Y')
            Read-Host "`nPress Enter to return to menu"
        }
        '6' { $null = Invoke-LinkGameDir; Read-Host "`nPress Enter to return to menu" }
        '7' { $null = Invoke-DependencyCheckAndInstall; Read-Host "`nPress Enter to return to menu" }
        'D' { $i = [Array]::IndexOf($DisplayModes,  $State.displayMode);  $State.displayMode  = $DisplayModes[($i + 1) % $DisplayModes.Count];   Save-Settings }
        'R' { $i = [Array]::IndexOf($RenderScales,  $State.renderScale);  $State.renderScale  = $RenderScales[($i + 1) % $RenderScales.Count];   Save-Settings }
        'F' { $i = [Array]::IndexOf($UpscalerModes, $State.upscalerMode); $State.upscalerMode = $UpscalerModes[($i + 1) % $UpscalerModes.Count]; Save-Settings }
        'N' { $State.frameGenOn     = -not $State.frameGenOn;     Save-Settings }
        'O' { $i = [Array]::IndexOf($PortsModes,    $State.portsMode);    $State.portsMode    = $PortsModes[($i + 1) % $PortsModes.Count];       Save-Settings }
        'V' { $State.memoryStackOn  = -not $State.memoryStackOn;  Save-Settings }
        'G' { $State.neutralAmbient = -not $State.neutralAmbient; Save-Settings }
        'H' { $State.heapSyncIdle   = -not $State.heapSyncIdle;   Save-Settings }
        'J' { $State.safeMode       = -not $State.safeMode;       Save-Settings }
        'K' { $State.ijklOn         = -not $State.ijklOn;         Save-Settings }
        'P' { $State.saveModOn      = -not $State.saveModOn;      Save-Settings }
        'T' { $State.trainerOn      = -not $State.trainerOn;      Save-Settings }
        'C' {
            $i = [Array]::IndexOf($TrainerCashChoices, [string]$State.trainerCash)
            $State.trainerCash = $TrainerCashChoices[($i + 1) % $TrainerCashChoices.Count]
            Save-Settings
        }
        'S' { $State.consoleMode    = if ($State.consoleMode -eq 'series-s') { 'series-x' } else { 'series-s' }; Save-Settings }
        'Q' { Save-Settings; exit 0 }
    }
}
