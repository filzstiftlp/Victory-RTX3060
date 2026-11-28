# Makes ahead every pipeline the title has ever created (`victory warm`), so that no scene has to make its own
# while it is played: that is what the first minutes of every new place were at 1 to 3 frames a second for.
#
#   .\scripts\warm-all.ps1            all of them (88,598 known after the first hours; about 6 a second here)
#   .\scripts\warm-all.ps1 -Used      only the ones earlier runs drew with (a minute or two): after each session
#
# Hours on this laptop, with every CPU thread busy and the card at rest: for when it is not played. It can be
# stopped at any time (close its window, or start scripts\play-3060.ps1, which stops it) and goes on where it
# was at its next start. While it runs the PC is kept from going to sleep (closing the lid still does).
#
# What is made is the driver's to keep, in its shader cache on disk (%LOCALAPPDATA%\NVIDIA\DXCache), and it is
# kept for as long as these stay as they are:
#   the graphics driver's version   it is part of the mark a made pipeline is noted with, and the driver makes
#                                   its cache anew
#   crates\victory-shader           a hash of the translator's source is part of that mark too: any change of
#                                   it, even of its layout, and `victory shaders` and this have to run again
#   the folder the layer is in      the driver keeps its cache by the program's path
#   the driver's cache itself       its size is limited ("Shader cache size" in NVIDIA's settings: 16 GB unless
#                                   set; what is made here is tens of GB, so set it higher first, or the driver
#                                   drops the oldest of it), and cleaning tools empty it
# Measured here: 200 pipelines made by 13 processes at once took 221 ms each (median); made again by one
# process, as the title is, 7.8 ms each. The title finds what these processes made.
param(
    [switch]$Used,
    # Processes at once (the layer's own count: two thirds of the CPU's threads).
    [ValidateRange(0, 32)][int]$Jobs = 0,
    # Stops when the system drive has less than this left, in GB.
    [ValidateRange(1, 500)][int]$LeaveFreeGb = 15
)
$repo = Split-Path $PSScriptRoot -Parent
$victory = Join-Path $repo 'target\release\victory.exe'
if (-not (Test-Path $victory)) { Write-Host "No $victory. Build it first: cargo build --release --locked -p victory"; exit 1 }
if (Get-CimInstance Win32_Process -Filter "Name='victory.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match '\srun\s' }) {
    Write-Host 'The title is running: not beside it.'; exit 1
}
# The card first for the layer's program, as scripts\play-3060.ps1 sets it: the pipelines have to be made by
# the driver of the card that will draw with them.
$preferences = 'HKCU:\Software\Microsoft\DirectX\UserGpuPreferences'
$now = (Get-ItemProperty -Path $preferences -Name $victory -ErrorAction SilentlyContinue).$victory
if ($now -notmatch 'GpuPreference=2') {
    if (-not (Test-Path $preferences)) { New-Item -Path $preferences -Force | Out-Null }
    Set-ItemProperty -Path $preferences -Name $victory -Value 'GpuPreference=2;'
}
# Below everything else the PC does (the processes it starts take the same priority), and no sleep meanwhile.
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
if (-not ('Win.Power' -as [type])) {
    Add-Type -Namespace Win -Name Power -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);'
}
[void][Win.Power]::SetThreadExecutionState([uint32]'0x80000001')   # continuous, the system is required
$env:VICTORY_HOST_WAVE = '32'   # NVIDIA runs 32-lane waves
# The switch the title is started with that is part of what tells one set of translations from another
# (crates\victory-gpu\src\shader_cache.rs): without it here, `shaders` and `warm` worked on translations the
# title never asks for, and the title translated every shader again at its first use (2,131 in the first
# eight minutes of a run right after a `shaders` without it, 2026-11-28). The F1 menu's PRELOAD SHADERS runs
# with the title's own switches and needs none of this.
$env:VICTORY_EARLY_DEPTH = '1'
$logs = Join-Path $env:LOCALAPPDATA 'victory\logs'; New-Item -ItemType Directory -Force $logs | Out-Null
$log = Join-Path $logs ('warm-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
$what = @('warm'); if ($Used) { $what += '--used' }; if ($Jobs -gt 0) { $what += '--jobs', "$Jobs" }
$cache = Join-Path $env:LOCALAPPDATA 'NVIDIA\DXCache'
$drive = (Get-Item $env:LOCALAPPDATA).PSDrive
# Where things stand: the driver's cache, the room left on the drive, the CPU's clocks and the card.
function Stand {
    $gb = [math]::Round(((Get-ChildItem $cache -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) / 1GB, 2)
    $free = [math]::Round((Get-PSDrive $drive.Name).Free / 1GB, 1)
    $cpu = Get-CimInstance Win32_PerfFormattedData_Counters_ProcessorInformation -Filter "Name='_Total'" -ErrorAction SilentlyContinue
    $card = try { (& nvidia-smi --query-gpu=temperature.gpu,power.draw --format=csv,noheader) -join ' ' } catch { '' }
    "   [{0:HH:mm:ss}] driver's cache {1} GB, drive {2} GB free, CPU {3}% busy at {4}% of its clock, card {5}" -f (Get-Date), $gb, $free, $cpu.PercentProcessorTime, $cpu.PercentProcessorPerformance, $card
}
function Note([string]$line) { Add-Content -LiteralPath $log -Value $line -Encoding utf8; Write-Host $line }
Note "victory $($what -join ' ')   (log: $log)"
Note (Stand)
Push-Location $repo   # victory.toml is read from here
try {
    & $victory @what 2>&1 | ForEach-Object {
        $line = "$_"
        Note $line
        if ($line -match '^\d+ of \d+,') {
            Note (Stand)
            if ((Get-PSDrive $drive.Name).Free -lt $LeaveFreeGb * 1GB) {
                Note "Under $LeaveFreeGb GB left on the drive: stopped here. It goes on where it was at its next start."
                Get-CimInstance Win32_Process -Filter "Name='victory.exe'" | Where-Object { $_.CommandLine -match '\swarm(\s|$)' } |
                    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
            }
        }
    }
    Note (Stand)
    Note "Ended $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')."
} finally {
    Pop-Location
    [void][Win.Power]::SetThreadExecutionState([uint32]'0x80000000')
}
