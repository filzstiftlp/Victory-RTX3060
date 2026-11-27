# Launcher for this fork's PC: an MSI Pulse GL76 laptop with a GeForce RTX 3060 Laptop GPU (6 GB), a Core
# i9-12900H (6 + 8 cores, 20 threads), 32 GB of memory and a 1920x1080 panel that hangs on the Intel Iris Xe
# beside the card.
#
#   .\scripts\play-3060.ps1                          the title in victory.toml's game_dir
#   .\scripts\play-3060.ps1 -Exe 'D:\MyDump\game_scarlett_master.exe'
#   .\scripts\play-3060.ps1 -Dlss quality            another DLSS mode (see below)
#   .\scripts\play-3060.ps1 -Sample C:\runs\a.txt    the frame rate, memory and card noted there every five seconds
#
# It is scripts\play-foxhound.ps1 with what this PC wants:
#   -SeriesS                the title's small profile: 1920x1080 out, which is the panel's size, and a third of
#                           the Series X profile's memory on the card. A 6 GB card cannot hold the other.
#   -Dlss                   the scene's size under that output: quality 1280x720, balanced 1114x626, performance
#                           960x540, ultraperformance 640x360; off is the title's own upscaling
#   -NoFrameGenReady        DLSS frame generation wants an RTX 40: on this card it is not made ready, and no part
#                           of the card's memory is held back for it
#   the RTX, not the Iris   the layer makes its device on the system's first adapter, which on a laptop is the
#                           one the panel hangs on. Windows puts the card first for a program whose graphics
#                           preference says "high performance": that is set here for the layer's own program
#                           (HKCU\Software\Microsoft\DirectX\UserGpuPreferences, the list Settings > Display >
#                           Graphics shows), once, and nothing else is touched
# Everything else is play-foxhound.ps1's: -Fps (no cap by default), -Build, -More @{VICTORY_X='1'}.
# The laptop has to be on its charger: on battery the card and the CPU are held to a fraction.
param(
    [string]$Exe,
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance', 'ultraperformance')][string]$Dlss = 'balanced',
    [ValidateSet('diag', 'release')][string]$Build = 'release',
    [ValidateRange(1, 1000)][int]$Fps = 1000,
    # The Series X profile after all (2560x1440 out, about 8 GB of the card's memory: for a bigger card).
    [switch]$SeriesX,
    # A file to note the window's title in every five seconds (frame rate, frame time, draws), with the
    # process's memory, what the PC has left, and the card's load, memory and temperature.
    [string]$Sample = '',
    [hashtable]$More = @{}
)
$repo = Split-Path $PSScriptRoot -Parent

if (-not $Exe) {
    # The game folder: VICTORY_GAME_DIR, else game_dir in victory.toml (VICTORY_CONFIG: another file).
    $dir = $env:VICTORY_GAME_DIR
    if (-not $dir) {
        $config = if ($env:VICTORY_CONFIG) { $env:VICTORY_CONFIG } else { Join-Path $repo 'victory.toml' }
        if (Test-Path -LiteralPath $config) {
            $line = Select-String -LiteralPath $config -Encoding utf8 -Pattern "^\s*game_dir\s*=\s*'([^']+)'" |
                Select-Object -First 1
            if ($line) { $dir = $line.Matches[0].Groups[1].Value }
        }
    }
    if (-not $dir -or -not (Test-Path -LiteralPath $dir)) {
        Write-Host 'No game folder: pass -Exe, or set game_dir in victory.toml (copy victory.example.toml).'
        exit 1
    }
    # The title's executable is the largest one there.
    $largest = Get-ChildItem -LiteralPath $dir -Filter '*.exe' -File | Sort-Object Length -Descending |
        Select-Object -First 1
    if (-not $largest) { Write-Host "No executable in $dir."; exit 1 }
    $Exe = $largest.FullName
}

$battery = Get-CimInstance Win32_Battery -ErrorAction SilentlyContinue | Select-Object -First 1
if ($battery -and $battery.BatteryStatus -eq 1) {
    Write-Host 'On battery: plug the charger in, or the frame rate is a fraction of what it can be.'
}

# The card first for the layer's program (see the top). The value is what Windows' own settings page writes.
$victory = Join-Path $repo "target\$Build\victory.exe"
$preferences = 'HKCU:\Software\Microsoft\DirectX\UserGpuPreferences'
$now = (Get-ItemProperty -Path $preferences -Name $victory -ErrorAction SilentlyContinue).$victory
if ($now -notmatch 'GpuPreference=2') {
    if (-not (Test-Path $preferences)) { New-Item -Path $preferences -Force | Out-Null }
    Set-ItemProperty -Path $preferences -Name $victory -Value 'GpuPreference=2;'
    Write-Host "Windows' graphics preference for $victory set to high performance (the RTX)."
}

$passed = @{ Exe = $Exe; Build = $Build; Fps = $Fps; NoFrameGenReady = $true }
if (-not $SeriesX) { $passed.SeriesS = $true }
# play-foxhound.ps1 knows the modes down to performance; the layer itself knows ultraperformance too.
if ($Dlss -eq 'ultraperformance') { $passed.Dlss = 'performance'; $More = $More.Clone(); $More.VICTORY_DLSS_MODE = 'ultraperformance' }
else { $passed.Dlss = $Dlss }
$passed.More = $More

$job = $null
if ($Sample) {
    $job = Start-Job -ArgumentList $Sample -ScriptBlock {
        param($file)
        while ($true) {
            Start-Sleep -Seconds 5
            $p = Get-Process victory -ErrorAction SilentlyContinue | Sort-Object StartTime | Select-Object -Last 1
            if (-not $p) { continue }
            $memory = ''
            try {
                $os = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory -ErrorAction Stop
                $memory = ' | private {0:0} MB, in RAM {1:0} MB, PC free {2} MB, pages/s {3}' -f ($p.PrivateMemorySize64 / 1MB),
                    ($p.WorkingSet64 / 1MB), $os.AvailableMBytes, $os.PagesPersec
            } catch {}
            $card = ''
            try { $card = ' | card ' + ((& nvidia-smi --query-gpu=utilization.gpu,memory.used,temperature.gpu,power.draw --format=csv,noheader) -join ' ') } catch {}
            Add-Content -LiteralPath $file -Value "$(Get-Date -Format 'HH:mm:ss') $($p.MainWindowTitle)$memory$card" -Encoding utf8
        }
    }
}
try { & (Join-Path $PSScriptRoot 'play-foxhound.ps1') @passed }
finally { if ($job) { Stop-Job $job; Remove-Job $job -Force } }
