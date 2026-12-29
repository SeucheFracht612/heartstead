# Starts the client and treats its window the way people do: resizes, drags, minimizes, and closes
# it, and flies around a bit. Takes about a minute and needs a screen, so it is not part of `cargo xtask check`.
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
$SC_MOVE = 0xF010
$MINIMIZE, $RESTORE = 7, 4                  # Both without taking the keyboard away.
$SIZE_ONLY, $NOT_WAITING = 0x16, 0x4000     # Keep position, order, and keyboard.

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
$F5, $CTRL = (0x74, 0x3F), (0x11, 0x1D)
$W, $S, $E = (0x57, 0x11), (0x53, 0x1F), (0x45, 0x12)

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

# At 50 metres per second, and back.
function Fly-Around {
    Send-Key $CTRL $true
    Press-Key $W 3
    # The blasts hit whatever is ahead.
    1..5 | ForEach-Object { Press-Key $E; Start-Sleep -Milliseconds 100 }
    Press-Key $S 3
    Send-Key $CTRL $false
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

    # Drivers and the world keep some memory from the first few rounds, so those do not count.
    $null = Watch-Client 'warming up' { Resize-Often 60; 1..2 | ForEach-Object { Fly-Around } }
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
    Assert-That ($end.Memory -lt $calm.Memory + 32MB) 'It uses more and more memory.'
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
