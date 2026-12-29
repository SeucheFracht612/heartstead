# Runs a command on the Linux test laptop, in a copy of the working tree as it is right now, with
# everything that is not committed yet. Windows open on the laptop's own screen.
#
#   pwsh tools/laptop.ps1 cargo xtask check
#   pwsh tools/laptop.ps1 cargo bench -p client
#
# Needs an entry `laptop` in ~/.ssh/config that logs in without a password. The laptop needs rustup,
# a C compiler, rsync, Vulkan's validation layers, and a user in the group `render`.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path $PSScriptRoot)
if (-not $args) { throw 'Say what to run, like: pwsh tools/laptop.ps1 cargo xtask check' }

$list = New-TemporaryFile
try {
    # Git also lists files that were deleted but not committed.
    $files = git -c core.quotepath=off ls-files --cached --others --exclude-standard |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }
    [IO.File]::WriteAllText($list, ($files -join "`n") + "`n")
    # Only files with other contents are replaced, and those count as changed just now. So Cargo
    # rebuilds what it has to and nothing else, whatever the two clocks say.
    & "$env:SystemRoot\System32\tar.exe" -cf - -T $list | ssh laptop ('set -e; ' +
        'mkdir -p ~/heartstead-test/src; cd ~/heartstead-test; rm -rf new; mkdir new; ' +
        'tar -xf - -C new; rsync -r --checksum --delete new/ src/; rm -rf new')
} finally {
    Remove-Item $list
}

$PSNativeCommandUseErrorActionPreference = $false
ssh laptop ('export PATH=~/.cargo/bin:$PATH CARGO_TARGET_DIR=~/heartstead-test/target ' +
    'HEARTSTEAD_NEEDS_GPU=1 XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=wayland-0; ' +
    'cd ~/heartstead-test/src && ' + ($args -join ' '))
exit $LASTEXITCODE
