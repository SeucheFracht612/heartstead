# Starts the client and treats its window the way people do: resizes, drags, minimizes, and closes
# it, and walks, flies, and digs a bit. Takes almost two minutes and needs a screen, so it is not
# part of `cargo xtask check`. Meanwhile, the window may take the mouse for a few seconds.
#
#   pwsh tools/window_test.ps1                     with Vulkan's validation layers
#   pwsh tools/window_test.ps1 -OtherLayers        also with the overlays of other programs
param([switch]$OtherLayers)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

Add-Type -Namespace WindowTest -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetWindowPos(
    IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
[DllImport("user32.dll")] public static extern bool PostMessage(
    IntPtr window, uint message, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
'@
$WM_CLOSE, $WM_CANCELMODE, $WM_KEYDOWN, $WM_KEYUP, $WM_SYSCOMMAND = 0x10, 0x1F, 0x100, 0x101, 0x112
$WM_LBUTTONDOWN, $WM_LBUTTONUP, $WM_MOUSEWHEEL = 0x201, 0x202, 0x20A
$SC_MOVE = 0xF010
$MINIMIZE, $RESTORE = 7, 4                  # Both without taking the keyboard away.
$SIZE_ONLY, $NOT_WAITING = 0x16, 0x4000     # Keep position, order, and keyboard.

cargo xtask mods
if ($LASTEXITCODE) { exit 1 }
cargo build --release -p client --locked
if ($LASTEXITCODE) { exit 1 }

$folder = Join-Path ([IO.Path]::GetTempPath()) "heartstead-window-test-$PID"
$null = New-Item -ItemType Directory $folder
$out, $err = "$folder\out.txt", "$folder\err.txt"
$env:VK_LOADER_LAYERS_DISABLE = if ($OtherLayers) { $null } else { '~implicit~' }
$client = Start-Process target\release\heartstead.exe '--report', '--validation' `
    -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
$null = $client.Handle                      # Without this, the exit code gets lost.
$failures = [Collections.Generic.List[string]]::new()

function Read-Report {
    foreach ($line in @(Get-Content $out)) {
        # The last line may only be half written.
        if ($line -notmatch 'problems=\d+$') { continue }
        $values = @{}
        foreach ($pair in -split $line) { $name, $value = $pair -split '='; $values[$name] = [long]$value }
        [pscustomobject]$values
    }
}

# Does something, then returns the reports of every full second that passed meanwhile.
function Watch-Client([string]$what, [scriptblock]$action) {
    $before = @(Read-Report).Count
    $cpu, $clock = $client.TotalProcessorTime, [Diagnostics.Stopwatch]::StartNew()
    & $action
    $client.Refresh()
    $share = ($client.TotalProcessorTime - $cpu).TotalSeconds / $clock.Elapsed.TotalSeconds
    if ($client.HasExited) { throw "The client ended during: $what" }
    $seconds = @(Read-Report | Select-Object -Skip ($before + 1))
    $frames = ($seconds.frames | Measure-Object -Average).Average
    $longest = ($seconds.longest_ms | Measure-Object -Maximum).Maximum
    Write-Host ('{0,-12} {1,5:n0} frames per second, longest gap {2,4} ms, {3,5:p1} of a core, {4} MiB' -f
        $what, $frames, $longest, $share, [math]::Round($client.PrivateMemorySize64 / 1MB))
    [pscustomobject]@{
        Frames = $frames; Longest = $longest; Cpu = $share; Seconds = $seconds
        Memory = $client.PrivateMemorySize64; Gpu = $seconds[-1].gpu_reserved
    }
}

function Assert-That([bool]$fine, [string]$message) {
    if (-not $fine) { $failures.Add($message) }
}

function Resize-Often([int]$times) {
    foreach ($i in 1..$times) {
        $width, $height = (Get-Random -Minimum 200 -Maximum 1900), (Get-Random -Minimum 100 -Maximum 1000)
        $null = [WindowTest.Win]::SetWindowPos($window, 0, 0, 0, $width, $height, $SIZE_ONLY -bor $NOT_WAITING)
        Start-Sleep -Milliseconds 25
    }
    $null = [WindowTest.Win]::SetWindowPos($window, 0, 0, 0, 1280, 720, $SIZE_ONLY)
}

# Each key has a number, and a place on the keyboard.
$F5, $CTRL, $SHIFT = (0x74, 0x3F), (0x11, 0x1D), (0x10, 0x2A)
$W, $F, $1 = (0x57, 0x11), (0x46, 0x21), (0x31, 0x02)
$SPACE, $ESCAPE = (0x20, 0x39), (0x1B, 0x01)

function Send-Key($key, [bool]$down) {
    $number, $place = $key
    $message, $flags = if ($down) { $WM_KEYDOWN, 0x00000001 } else { $WM_KEYUP, 0xC0000001 }
    $null = [WindowTest.Win]::PostMessage($window, $message, $number, ($flags -bor ($place -shl 16)))
}

function Press-Key($key, [double]$seconds = 0) {
    Send-Key $key $true
    Start-Sleep -Milliseconds ($seconds * 1000)
    Send-Key $key $false
}

# In a corner where the overlay never is.
function Click-Window {
    $place = (100 -shl 16) -bor 1200
    $null = [WindowTest.Win]::PostMessage($window, $WM_LBUTTONDOWN, 1, $place)
    Start-Sleep -Milliseconds 50
    $null = [WindowTest.Win]::PostMessage($window, $WM_LBUTTONUP, 0, $place)
    Start-Sleep -Milliseconds 100
}

# From the first place, at 50 metres per second, with a visit below the ground, and back.
function Fly-Around {
    # The first click takes the mouse, and one step of the wheel makes the holes large.
    Click-Window
    $null = [WindowTest.Win]::PostMessage($window, $WM_MOUSEWHEEL, (120 -shl 16), 0)
    Send-Key $W $true
    Press-Key $SPACE 0.5
    Press-Key $F
    Send-Key $CTRL $true
    Start-Sleep 3
    Press-Key $SHIFT 1
    # Down there, something is always in front of them.
    1..5 | ForEach-Object { Click-Window }
    Press-Key $SPACE 1
    Send-Key $CTRL $false
    Send-Key $W $false
    Press-Key $1
    Press-Key $F
    Press-Key $ESCAPE
    Start-Sleep 2
    Wait-ForWorld
}

# Until everything around the camera is on the screen.
function Wait-ForWorld {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 200
        if ($clock.Elapsed.TotalSeconds -gt 30) { throw 'The world does not appear.' }
        $last = @(Read-Report)[-1]
    } until ($last.chunks -eq 25 * 25 * 17 -and $last.waiting -eq 0)
}

try {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Read-Report) -and -not $client.HasExited -and $clock.Elapsed.TotalSeconds -lt 15) {
        Start-Sleep -Milliseconds 100
    }
    if (-not (Read-Report)) { throw 'The client did not start, or does not keep drawing.' }
    $client.Refresh()
    $window = $client.MainWindowHandle
    Wait-ForWorld

    # Drivers and the world keep some memory from the first few rounds, so those do not count. After
    # five, only the holes are added, about 2 MiB each time.
    $null = Watch-Client 'warming up' { Resize-Often 60; 1..5 | ForEach-Object { Fly-Around } }
    # Memory also goes down now and then, and coming back from there is no growth.
    $most = $client.PeakPagedMemorySize64
    $calm = Watch-Client 'calm' { Start-Sleep 4 }
    Assert-That ($calm.Frames -gt 30) 'It is slow even when nothing happens.'

    Press-Key $F5
    Start-Sleep 1
    $free = Watch-Client 'no vsync' { Start-Sleep 3 }
    Assert-That ($free.Frames -gt $calm.Frames * 1.5) 'It is not faster without vsync.'
    Press-Key $F5

    $flying = Watch-Client 'flying' { Fly-Around }
    Assert-That ($flying.Frames -gt $calm.Frames * 0.8) 'It is slow while flying.'

    $resized = Watch-Client 'resizing' { Resize-Often 240 }
    Assert-That ($resized.Longest -lt 500) 'It stands still while the window is resized.'

    $dragged = Watch-Client 'dragging' {
        # The same as choosing "Move" in the window's menu, which stops the usual event loop.
        $null = [WindowTest.Win]::PostMessage($window, $WM_SYSCOMMAND, $SC_MOVE, 0)
        Start-Sleep 5
        $null = [WindowTest.Win]::PostMessage($window, $WM_CANCELMODE, 0, 0)
        # Minimized before the drag has ended, a window comes back as small as its icon.
        Start-Sleep -Milliseconds 500
    }
    Assert-That ($dragged.Frames -gt $calm.Frames * 0.8) 'It is slow while the window is dragged.'

    $null = [WindowTest.Win]::ShowWindow($window, $MINIMIZE)
    Start-Sleep 1
    $hidden = Watch-Client 'minimized' { Start-Sleep 5 }
    Assert-That ($hidden.Frames -eq 0) 'It draws while minimized.'
    Assert-That ($hidden.Cpu -lt 0.02) 'It is busy while minimized.'
    $null = [WindowTest.Win]::ShowWindow($window, $RESTORE)

    $null = Watch-Client 'flickering' {
        foreach ($i in 1..20) {
            $null = [WindowTest.Win]::ShowWindow($window, $MINIMIZE); Start-Sleep -Milliseconds 80
            $null = [WindowTest.Win]::ShowWindow($window, $RESTORE); Start-Sleep -Milliseconds 80
        }
    }
    Wait-ForWorld
    $end = Watch-Client 'calm again' { Start-Sleep 4 }
    Assert-That ($end.Frames -gt $calm.Frames * 0.8) 'It got slower.'
    Assert-That ($end.Memory -lt $most + 32MB) 'It uses more and more memory.'
    Assert-That ($end.Gpu -le $calm.Gpu) 'It uses more and more graphics memory.'
    Assert-That ($end.Seconds[-1].width -eq $calm.Seconds[-1].width) 'It did not notice its size.'

    $null = [WindowTest.Win]::PostMessage($window, $WM_CLOSE, 0, 0)
    Assert-That $client.WaitForExit(5000) 'It does not close.'
    # The client itself reports the mistakes that Vulkan found.
    Assert-That ($client.ExitCode -eq 0) "It ended with exit code $($client.ExitCode)."
} catch {
    $failures.Add("$_")
} finally {
    if (-not $client.HasExited) { $client.Kill(); $client.WaitForExit() }
    $messages = @(Get-Content $err | Where-Object { $_ -notmatch ' INFO ' })
    $messages | Select-Object -First 20
    Remove-Item -Recurse $folder
}
if ($failures) { $failures | ForEach-Object { Write-Host "FAILED: $_" }; exit 1 }
Write-Host 'Everything is fine.'
