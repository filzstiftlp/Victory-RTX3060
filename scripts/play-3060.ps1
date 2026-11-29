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
#                           960x540 (what this starts with), ultraperformance 640x360; off is the title's own
#                           upscaling. The frame is the CPU's in every mode here (12 to 14 a second in the
#                           opening rooms with any of them); the smaller scene keeps the card, which the heat
#                           holds at half its clock, from being what a frame waits for. What the F1 menu saved
#                           (DLSS, SERIES S PICTURE) stands over the mode this starts with; a -Dlss given here
#                           stands over the menu (Play-3060-Rapido.cmd: 640x360 whatever the menu says)
#   -PreloadOnly            every shader and pipeline made ahead with these switches, and no game after it
#   -FrameGen               two frames shown for each one rendered, by AMD's FSR 3 (DLSS frame generation wants an
#                           RTX 40): 12 to 14 rendered, 25 to 27 shown. -NoFrameGen: without
#   the card's 6 GB         shared out for this card and profile: no texture level of more than a megabyte, and
#                           the room kept for render targets and the texture queue's line as this profile needs
#                           them (see where they are set)
#   VICTORY_AMBIENT_FLOOR   0.5: what faces away from the light (a face against a window) takes half of the
#                           light around instead of a fifth (crates\victory-gpu\src\ambient.rs)
#   VICTORY_LOG=warn        the layer's lines of numbers every second are left out while playing; with -Sample,
#                           or -Log info, they are written (the measurements are read from them)
#   a warm that is running  (scripts\warm-all.ps1) is stopped first, and started again when the title ends: the
#                           pipelines the title has created and that are not made yet are made ahead then, with
#                           nothing to remember (-NoWarm: not)
#   the title's process     is ended two seconds after its window went, if it has stayed (its sound with it)
#   the RTX, not the Iris   the layer makes its device on the system's first adapter, which on a laptop is the
#                           one the panel hangs on. Windows puts the card first for a program whose graphics
#                           preference says "high performance": that is set here for the layer's own program
#                           (HKCU\Software\Microsoft\DirectX\UserGpuPreferences, the list Settings > Display >
#                           Graphics shows), once, and nothing else is touched
# Everything else is play-foxhound.ps1's: -Fps (no cap by default), -Build, -More @{VICTORY_X='1'}.
# The laptop has to be on its charger: on battery the card and the CPU are held to a fraction.
param(
    [string]$Exe,
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance', 'ultraperformance')][string]$Dlss = 'performance',
    [ValidateSet('diag', 'release')][string]$Build = 'release',
    [ValidateRange(1, 1000)][int]$Fps = 1000,
    # The Series X profile after all (2560x1440 out, about 8 GB of the card's memory: for a bigger card).
    [switch]$SeriesX,
    # play-foxhound.ps1 keeps the card busy between submissions so that its clocks stay up
    # (VICTORY_CARD_AWAKE). In this laptop the card and the CPU share their cooling and the firmware holds both
    # down for the heat (the card from 86 degrees, the CPU to under 2 GHz): the watts that keep an idle card
    # awake are taken from the CPU thread a frame waits for. Off here; -CardAwake puts it back.
    [switch]$CardAwake,
    # Threads that make pipelines while playing. The layer's own count is two thirds of the CPU's threads, 13
    # here: with a scene's new pipelines queued they filled the CPU, its clocks fell to 1.5 GHz and the frame
    # rate to 3 a second until they were done. Fewer take longer over the queue and leave the frame its clocks.
    [ValidateRange(1, 16)][int]$PipelineWorkers = 6,
    # A file to note the window's title in every five seconds (frame rate, frame time, draws), with the
    # process's memory, what the PC has left, and the card's load, memory and temperature.
    [string]$Sample = '',
    # What the layer logs (VICTORY_LOG). Empty: warnings only, or everything with -Sample.
    [string]$Log = '',
    # Without the making of pipelines that follows the title (see the end).
    [switch]$NoWarm,
    # Without frame generation. With it (the default) two frames are shown for each one rendered: 12 to 14
    # rendered here, 25 to 27 shown. DLSS frame generation wants an RTX 40, so on this card it is AMD's FSR 3
    # (play-foxhound.ps1's -FgType auto), which needs AMD's two files (Get-AMD-FSR.cmd, about 30 MB from AMD's
    # GitHub); without them the title runs as it does with this switch.
    [switch]$NoFrameGen,
    # Every shader translated and every pipeline made ahead with this launcher's switches (`victory preload`,
    # what the F1 menu's PRELOAD SHADERS does), and the game not started after it: for after a build whose
    # translator changed, while nobody plays. An hour and more; it can be closed and goes on another day.
    [switch]$PreloadOnly,
    [hashtable]$More = @{}
)
$repo = Split-Path $PSScriptRoot -Parent
# -Dlss given by whoever starts this (Play-3060-Rapido.cmd) stands over what the F1 menu saved, and an F1
# restart keeps it; not given, the menu's choice stands (DLSS, or SERIES S PICTURE, down to 640x360).
$dlssAsked = $PSBoundParameters.ContainsKey('Dlss')

# The layer being built (a script that waited for the title to end and builds it and translates the shaders
# again leaves its process id in this file while it does): the title starts when that is done.
$building = Join-Path $env:LOCALAPPDATA 'victory\building.txt'
if (Test-Path $building) {
    $by = [int]((Get-Content $building -TotalCount 1) -replace '\D.*$', '')
    if ($by -and (Get-Process -Id $by -ErrorAction SilentlyContinue)) {
        Write-Host 'Se estan compilando mejoras de la capa (unos minutos). El juego se abre solo al terminar.'
        Write-Host 'The layer is being built (a few minutes). The title starts by itself when that is done.'
        while ((Test-Path $building) -and (Get-Process -Id $by -ErrorAction SilentlyContinue)) { Start-Sleep -Seconds 3 }
    } else { Remove-Item $building -ErrorAction SilentlyContinue }
}

# A preload under way (the F1 menu's PRELOAD SHADERS, `victory preload`: every shader translated and every
# pipeline made ahead, hours the first time) starts the title itself when it is done. Not beside it: the title
# would run at a few frames a second, and the stop of a running warm below ended the 13 processes the preload
# works with, which noted the pipelines they were making as bad ones (2026-11-28 10:25).
$preloading = @(Get-CimInstance Win32_Process -Filter "Name='victory.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.CommandLine -match '\spreload(\s|$)' })
if ($PreloadOnly -and $preloading) { Write-Host 'A preload is under way already.'; return }
if ($PreloadOnly -and @(Get-CimInstance Win32_Process -Filter "Name='victory.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match '\srun\s' })) {
    Write-Host 'El juego esta abierto: la precarga no se hace a su lado. / The title is running: no preload beside it.'; return
}
if ($preloading -and $env:VICTORY_PRELOAD -ne '1') {
    $done = Get-ChildItem (Join-Path $env:LOCALAPPDATA 'victory\logs\victory-nvidia-*.log') -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 3 |
        ForEach-Object { Get-Content $_.FullName | Where-Object { $_ -match '^# preload: (\d+ of \d+), \d+ s' } | Select-Object -Last 1 } |
        Select-Object -First 1
    Write-Host 'Hay una precarga de sombreadores en marcha: el juego se abre solo cuando termine.'
    Write-Host 'Para jugar ya, cierra la ventana de la precarga (lo hecho se guarda y sigue otro dia) y vuelve a abrir esto.'
    Write-Host 'A preload is under way: the title starts by itself when it is done. To play now, close its window first.'
    if ($done) { Write-Host ($done -replace '^# preload: ', 'Va por: ') }
    Start-Sleep -Seconds 12
    return
}

# A warm that is making pipelines ahead keeps every CPU thread busy: not beside the title.
$warming = @(Get-CimInstance Win32_Process -Filter "Name='victory.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.CommandLine -match '\swarm(\s|$)' })
if ($warming) {
    Write-Host "Stopping the warm that is running ($($warming.Count) processes); scripts\warm-all.ps1 goes on with it later."
    Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'warm-all\.ps1' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    $warming | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
}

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

$passed = @{ Exe = $Exe; Build = $Build; Fps = $Fps }
if ($NoFrameGen) { $passed.NoFrameGenReady = $true } else { $passed.FrameGen = $true }
if (-not $SeriesX) { $passed.SeriesS = $true }
$More = $More.Clone()
$passed.Dlss = $Dlss
# (Over the menu's saved mode: only -More goes over it.)
if ($dlssAsked -and $Dlss -ne 'off' -and -not $More.ContainsKey('VICTORY_DLSS_MODE')) { $More.VICTORY_DLSS_MODE = $Dlss }
if ($PreloadOnly) { $passed.PreloadOnly = $true }
# (An empty value takes a switch of play-foxhound.ps1's out.)
if (-not $CardAwake -and -not $More.ContainsKey('VICTORY_CARD_AWAKE')) { $More.VICTORY_CARD_AWAKE = '' }
if (-not $More.ContainsKey('VICTORY_PIPELINE_WORKERS')) { $More.VICTORY_PIPELINE_WORKERS = "$PipelineWorkers" }
# Three settings the layer's own play mode has had since foxhound 0.2.0-pre.4 (apps\victory\src\play.rs) and
# play-foxhound.ps1 has not: a frame's passes over textures within 8 ms together, the helpers woken at each
# submission's start, and the layer's threads a frame waits for above normal priority (its author's measure of
# the last on six cores with every one busy, as they are here: 8.6 to 9.6 frames a second).
foreach ($set in @{ VICTORY_TEXSPK_PASS_MS = '8'; VICTORY_PASSES_HOT = '1'; VICTORY_HELPER_PRIORITY = '1' }.GetEnumerator()) {
    if (-not $More.ContainsKey($set.Key)) { $More[$set.Key] = $set.Value }
}
# Two switches `victory play` has in its settings (apps\victory\src\play.rs) and play-foxhound.ps1 has not. Both
# are part of the translations' key: changing either means every shader translated again (-PreloadOnly).
# - VICTORY_BVH_MISS=1: rays miss every node while the title's structure builder is off (it cannot run on
#   NVIDIA's cards). Without it the traces walk whatever lies in the unbuilt structures' memory and turn it into
#   light: purple and magenta plants, and the card's time spent on the walks.
# - VICTORY_NAN_SCRUB=1: NaN and infinity in written colours become 0. One such texel is spread into a black
#   block by the blurs and by the temporal upscaler (DLSS here), frame after frame.
foreach ($set in @{ VICTORY_BVH_MISS = '1'; VICTORY_NAN_SCRUB = '1' }.GetEnumerator()) {
    if (-not $More.ContainsKey($set.Key)) { $More[$set.Key] = $set.Value }
}
# A third one of that key, which `victory play` leaves off: VICTORY_LDS_WRITE_ONLY_OK=1. Since 075785eb a wave64
# compute program that only writes shared memory where not every lane runs is translated for 32-lane waves only
# with a proof that its two host waves cannot write over each other (crates\victory-shader\src\emit\lds.rs);
# without one it is refused and its dispatches are dropped. On this card that took sixteen programs of the title
# that translated before (36 refused in place of 20, preload of 2026-11-28), nine of them in the pipelines the
# game makes: the trees' culling (InstanceCulling:CS_Tree_BatchCull and its five variants), the water's
# classification (water_shading:CS_Classification_Water), the indirect light's gather
# (indirect_diffuse_lighting:CS_DeferredGather_Shared and _Mixed) and its probes' rays and filter, a shadow
# trace and the projected decals' classification. With the switch they translate as they did until then (17
# refused; all nineteen it brings back pass dxil.dll's validator, `victory translate --list --validate` with
# VICTORY_HOST_WAVE=32). -More @{VICTORY_LDS_WRITE_ONLY_OK=''} is the tree's way.
if (-not $More.ContainsKey('VICTORY_LDS_WRITE_ONLY_OK')) { $More.VICTORY_LDS_WRITE_ONLY_OK = '1' }
# One folder for what the layer keeps (its caches, the title's saves) whoever starts this: %USERPROFILE%\victory-home,
# if it is there (VICTORY_HOME, crates\victory-core\src\config.rs). A process started from a packaged desktop app
# (MSIX: the Claude app this fork is worked on from) has the files it makes under %LOCALAPPDATA% kept in the
# package's own copy of it, so the preloads made from there and the saves of the runs started from there were not
# where a start from the desktop looks: 221,767 translations, the pipelines' stores and the saves in
# Packages\<the app>\LocalCache\Local\victory, 18 files in the real %LOCALAPPDATA%\victory (2026-11-29). A folder
# outside AppData is the same one from both.
if (-not $More.ContainsKey('VICTORY_HOME')) {
    $shared = Join-Path $env:USERPROFILE 'victory-home'
    if ($env:VICTORY_HOME) { $More.VICTORY_HOME = $env:VICTORY_HOME } elseif (Test-Path $shared) { $More.VICTORY_HOME = $shared }
}
# A store of the title's that faults on a guarded page is done beside the guard, in place of the block opened
# under the write tracker's lock (crates\victory-gpu\src\titlewrite.rs; the tree has it off unless asked for).
# KyleS98/VIctory-Neo has it on and measured it by turns in one run, 32.60 to 31.17 ms a frame in the prologue's
# cell (RTX 3090 Ti, Ryzen 9 9950X3D); the title's threads are a third of a frame here too. Not measured on this
# PC yet: -More @{VICTORY_STORE_BESIDE=''} is the tree's way.
if (-not $More.ContainsKey('VICTORY_STORE_BESIDE')) { $More.VICTORY_STORE_BESIDE = '1' }
# A submission's one asking of the write watch begun on a thread of its own beside the planning of the steps done
# on the card (crates\victory-gpu\src\watch.rs, `first`; the tree has it off unless asked for). Six runs one after
# the other through the same minute of the boat's cinematic, 2026-11-29 (victory-runs\lote2.txt): the asking
# took 5.6 ms of the submitting thread's frame with it and 7.8 to 8.9 in the five without (8.2 the mean); the
# frame as a whole moved less than two runs as they are differ by (72.3 and 65.5 ms of the submitting thread
# for as many draws at the same clock), so this is those 2.6 ms and no more that was seen.
if (-not $More.ContainsKey('VICTORY_ASK_FIRST')) { $More.VICTORY_ASK_FIRST = '1' }
# The title's threads where the system puts them (crates\victory-hle\src\modules\kernel.rs,
# SetThreadGroupAffinity; the tree passes on what the title asks for). The title keeps its threads to the
# console's sixteen processors by number, and on an i9-12900H those are the six fast cores' twelve threads and
# four of the slow cores: its eight workers of processors 0 to 7 share four cores two by two, and one thread
# busy three quarters of the time is kept to processor 13, a slow core (victory-runs\place.ps1 -List,
# 2026-11-29). By turns in one scene, A B A B (victory-runs\lote-hilos.txt): the submitting thread's work a
# frame, set to as many draws and the same clock, 61.2 and 68.0 ms without the pinning against 65.3 and 69.3
# with it. Two to six percent, with two runs a side whose scenes differed: small, and not sure.
# -More @{VICTORY_TITLE_CPUS=''} is the tree's way.
if (-not $More.ContainsKey('VICTORY_TITLE_CPUS')) { $More.VICTORY_TITLE_CPUS = 'all' }
if (-not $More.ContainsKey('VICTORY_AMBIENT_FLOOR')) { $More.VICTORY_AMBIENT_FLOOR = '0.5' }
# A least light under the estimate of the indirect light (crates\victory-gpu\src\ambient.rs): the estimate is
# made of what the picture's own surfaces send out, and a room or a street that only lamps light sends out
# nothing without the title's rays, which this layer does not trace on NVIDIA's cards: people were shapes on
# black. Looked at in one run with VICTORY_AMBIENT_FILE: 0.15 left faces black in a night interior, 0.3 lit a
# room evenly and people at night like a flash, 0.5 was a grey veil. 0.2, shaped by which way a surface faces.
if (-not $More.ContainsKey('VICTORY_AMBIENT_MIN')) { $More.VICTORY_AMBIENT_MIN = '0.2' }
# (The estimate of the indirect light is play-foxhound.ps1's, 0.8. This launcher had 2 with one bounce
# (VICTORY_AMBIENT_ONCE) from 2026-11-27 on the word of two pictures of two runs, 68 of 255 against 52 on a
# figure against a window: the title's hour had moved on between them. Changed in one scene of one run, seconds
# apart (VICTORY_AMBIENT_FILE), 0.8, 2.5 and 2.5 with one bounce gave the same figure, 60 to 64.)
#
# The card's 6 GB. Its budget is 5,226 MB, and in this profile render targets take 1.2 to 1.45 GB of it, card
# copies of title buffers 1 GB and the layer's other needs about as much: what is left for the title's
# textures is under 2 GB, and a texture that finds no room is drawn black (walls, clothes, people).
# - VICTORY_LEVELS_MAX_KB: no level of more than a megabyte in a host copy. A texture's first level is three
#   quarters of its bytes; at a megabyte a block-compressed texture shows from 1024x1024, on a scene rendered
#   at 960x540.
# - VICTORY_CARD_ROOM_FOR_TARGETS_MB: the layer keeps 3,072 MB of the card for render targets not made yet and
#   lets go of what is left of that once they hold half of it. Here they never do (1,320 MB at the most), and
#   1,750 MB stayed kept for targets that never came, in every session (every line of "the texture queue's
#   room" of 2026-11-27 says "no room"). 1,536 is what this profile's targets take, with a little over.
# - VICTORY_TEXTURE_ROOM_PERCENT: the queue's line, 80 % of the budget with frame generation in
#   play-foxhound.ps1 (for DLSS frame generation's own needs on its cards); 94 here. The budget is 900 MB under
#   what the card has, and nothing else is on this card (the desktop is the Iris Xe's).
# VICTORY_LEVELS_ON_DEMAND=1 was here from 2026-11-27 23:09 to the next morning and is not any more: with the
# layer's texture blocks on (the default) no texture was ever made level by level (resource.rs
# host_texture_as, mended since), and the switch turns the copies of the levels viewed alone off: every copy
# took all its levels, eight times the bytes, and whole places were drawn without their textures.
# (VICTORY_LEVELS_MAX_KB was taken out for one run of 2026-11-28, on the suspicion that it made the ground of
# the city a patchwork of other textures and plants coloured noise. Without it the prison's walls were black
# again: 7,443 slots due, the oldest for 1,137 frames, where with it 0 to 57 were. The patchwork was seen
# with 20,000 slots waiting and "no room": slots that go on showing what they showed while their texture
# waits, which is the want of room itself and not this. It is back.)
# (From 1024 to 256 on 2026-11-29. With 1024 the card was over its line again after the merge of that day, in
# the boat's cinematic of the first mission: "5189 MB in use ... no room, new textures wait" at the end of a
# run, and a patch of the shore's sand drawn black in two runs of two (a face in a third). One run each through
# the same four minutes: 512 ended 13 MB under the line and 256 93 MB under it ("room"), both with the sand
# there; the frame took 81.8 and 81.6 ms against 91.7, which one run each does not settle. At 256 KiB a
# block-compressed texture shows from 512x512; faces and clothes in the cinematic's close shots, rendered at
# 960x540, look the same in the pictures kept (t0-1024, t1-512, t2-256 of that morning).)
if (-not $More.ContainsKey('VICTORY_LEVELS_MAX_KB')) { $More.VICTORY_LEVELS_MAX_KB = '256' }
# - VICTORY_POOL_SMALL=1: host copies whose first level is 64 KiB or less lie at multiples of 4 KiB in their
#   block. play-foxhound.ps1 has 0 (every texture at a multiple of 64 KiB) since the device losses of an AMD
#   card, which read such a texture past the end of its piece. Most host copies here are of a few small levels
#   (48,263 of them took 1,063 MB in one run): at 64 KiB each, 15,544 copies took 1,783 MB; at 4 KiB, 16,855
#   took 1,198 MB, and the queue had 477 MB of room where it had none (2026-11-28). The diagnostics build's
#   check of where this card reads each such texture (pool.rs where_the_card_reads) found none past its piece
#   in that run. -More @{VICTORY_POOL_SMALL='0'} is the other way, if the card is ever lost.
if (-not $More.ContainsKey('VICTORY_POOL_SMALL')) { $More.VICTORY_POOL_SMALL = '1' }
if (-not $More.ContainsKey('VICTORY_CARD_ROOM_FOR_TARGETS_MB')) { $More.VICTORY_CARD_ROOM_FOR_TARGETS_MB = '1536' }
if (-not $More.ContainsKey('VICTORY_TEXTURE_ROOM_PERCENT')) { $More.VICTORY_TEXTURE_ROOM_PERCENT = '94' }
if (-not $Log) { $Log = if ($Sample) { 'info' } else { 'warn' } }
if (-not $More.ContainsKey('VICTORY_LOG')) { $More.VICTORY_LOG = $Log }
# The F1 menu starts the title again (SAVE AND RESTART, PRELOAD SHADERS) through this launcher. Through
# play-foxhound.ps1 alone, as it was, every switch above was cleared and, with no console saved by the menu,
# the Series X profile started, which a 6 GB card cannot hold (a PRELOAD SHADERS of 2026-11-28 was about to).
if (-not $More.ContainsKey('VICTORY_MENU_PLAY')) {
    $again = "-Build $Build"
    if ($dlssAsked) { $again += " -Dlss $Dlss" }
    if ($NoWarm) { $again += ' -NoWarm' }
    if ($Sample) { $again += " -Sample '$($Sample -replace "'", "''")'" }
    $More.VICTORY_MENU_PLAY = $PSCommandPath
    $More.VICTORY_MENU_ARGS = $again
}
$passed.More = $More

# Beside the title, a process of its own that looks every second:
# - Closing the title's window does not always end its process: it has stayed, without a window and with its
#   17 GB of memory, until it was ended by hand (three times of five on 2026-11-27), and while it stays its
#   sound plays on. Two seconds after the window went, the process is ended here (it was twenty: the title's
#   sound went on for as long after the window had closed).
# - With -Sample, the numbers are noted every five seconds.
$job = Start-Job -ArgumentList $Sample -ScriptBlock {
        param($file)
        $before = $null
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $title = 0   # the title's process, once it has shown a window
        $gone = 0    # looks since that window went
        $looks = 0
        while ($true) {
            Start-Sleep -Seconds 1
            $looks++
            $shown = Get-Process victory -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
            if ($shown) { $title = $shown.Id; $gone = 0 }
            elseif ($title -and (Get-Process -Id $title -ErrorAction SilentlyContinue)) {
                $gone++
                if ($gone -ge 2) { Stop-Process -Id $title -Force -ErrorAction SilentlyContinue; $title = 0; $gone = 0 }
            }
            if (-not $file -or $looks % 5) { continue }
            $p = if ($shown) { $shown } else { Get-Process victory -ErrorAction SilentlyContinue | Sort-Object StartTime | Select-Object -Last 1 }
            if (-not $p) { $before = $null; continue }
            # How many CPU threads the layer kept busy since the last look, how busy the whole PC is, and its
            # clocks against the nominal one (over 100: turbo; well under it under load: the heat holds them down).
            $cpu = ''
            try {
                $spent = $p.TotalProcessorTime.TotalSeconds
                $seconds = $clock.Elapsed.TotalSeconds
                $clock.Restart()
                if ($null -ne $before -and $seconds -gt 0) {
                    $all = Get-CimInstance Win32_PerfFormattedData_Counters_ProcessorInformation -Filter "Name='_Total'" -ErrorAction Stop
                    $cpu = ' | cpu {0:0.0} threads busy, PC {1}% busy, clocks {2}%' -f (($spent - $before) / $seconds),
                        $all.PercentProcessorTime, $all.PercentProcessorPerformance
                }
                $before = $spent
            } catch {}
            $memory = ''
            try {
                $os = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory -ErrorAction Stop
                $memory = ' | private {0:0} MB, in RAM {1:0} MB, PC free {2} MB, pages/s {3}' -f ($p.PrivateMemorySize64 / 1MB),
                    ($p.WorkingSet64 / 1MB), $os.AvailableMBytes, $os.PagesPersec
            } catch {}
            $card = ''
            # The card: how busy, its memory in use, degrees, watts, its clock, and whether the driver is holding
            # the clock down for the heat ("Active": on this laptop it does from 86 degrees, at about half the watts).
            try { $card = ' | card ' + ((& nvidia-smi --query-gpu=utilization.gpu,memory.used,temperature.gpu,power.draw,clocks.current.graphics,clocks_throttle_reasons.sw_thermal_slowdown --format=csv,noheader) -join ' ') } catch {}
            Add-Content -LiteralPath $file -Value "$(Get-Date -Format 'HH:mm:ss') $($p.MainWindowTitle)$cpu$memory$card" -Encoding utf8
        }
}
try { & (Join-Path $PSScriptRoot 'play-foxhound.ps1') @passed }
finally { if ($job) { Stop-Job $job; Remove-Job $job -Force } }

# After the title: the pipelines it created and that are not made yet are made ahead, so that the next session
# finds them (scripts\warm-all.ps1; the ones a session adds take minutes, all of them hours the first time).
# It goes on where it was, this window can be closed at any time, and the next start of the title stops it.
if (-not $NoWarm -and -not $PreloadOnly) {
    Write-Host ''
    Write-Host 'The title has ended. Making ahead the pipelines that are not made yet; close this window to stop it.'
    & (Join-Path $PSScriptRoot 'warm-all.ps1')
}
