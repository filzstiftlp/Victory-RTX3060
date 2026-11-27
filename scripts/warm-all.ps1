# Makes ahead every pipeline the title has ever created (`victory warm`), so that no scene has to make its own
# while it is played: that is what the first minutes of every new place were at 1 to 3 frames a second for.
#
#   .\scripts\warm-all.ps1            all of them (88,586 known after the first hours; about 6 a second here)
#   .\scripts\warm-all.ps1 -Used      only the ones earlier runs drew with (a minute or two): after each session
#
# Hours on this laptop, with every CPU thread busy: for when it is not played. It can be stopped at any time
# (close its window, or start scripts\play-3060.ps1, which stops it) and goes on where it was at its next start.
# Once per build of the layer and per graphics driver: the driver keeps what is made in its own cache on disk.
param(
    [switch]$Used,
    # Processes at once (the layer's own count: two thirds of the CPU's threads).
    [ValidateRange(0, 32)][int]$Jobs = 0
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
# Below everything else the PC does (the processes it starts take the same priority).
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
$env:VICTORY_HOST_WAVE = '32'   # NVIDIA runs 32-lane waves
$logs = Join-Path $env:LOCALAPPDATA 'victory\logs'; New-Item -ItemType Directory -Force $logs | Out-Null
$log = Join-Path $logs ('warm-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
$what = @('warm'); if ($Used) { $what += '--used' }; if ($Jobs -gt 0) { $what += '--jobs', "$Jobs" }
Write-Host "victory $($what -join ' ')   (log: $log)"
Push-Location $repo   # victory.toml is read from here
try { & $victory @what 2>&1 | ForEach-Object { $line = "$_"; Add-Content -LiteralPath $log -Value $line -Encoding utf8; $line } }
finally { Pop-Location }
