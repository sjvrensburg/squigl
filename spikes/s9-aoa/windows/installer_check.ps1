# The installer on a real Windows with the phone on USB: install silently, see that
# the driver package is in, run the installed squigl-cli's self-test against the
# phone (the accessory must get the installer's driver, nobody else's), uninstall,
# see that nothing of the driver is left. One run, one log.
#
#   installer_check.ps1 -Setup C:\s9\squigl-…-x64-setup.exe
#
# Written for Windows PowerShell 5.1, as the QEMU guest agent runs it (SYSTEM, no
# desktop): nothing here asks a question.
# (No [Parameter()] attribute: with one, Windows PowerShell 5.1 has no $PSScriptRoot
# yet when the defaults are worked out.)
param(
    [string]$Setup,
    [string]$Log = (Join-Path $PSScriptRoot 'installer-check.log')
)
if (-not $Setup) { throw 'usage: installer_check.ps1 -Setup SETUP.exe' }
$ErrorActionPreference = 'Continue'
$Dir = Join-Path $env:ProgramFiles 'Squigl'
$DriverLog = Join-Path $env:ProgramData 'Squigl\driver.log'

function Say([string]$text) { Add-Content -Path $Log -Value $text -Encoding UTF8 }
function Section([string]$title) { Say ''; Say "=== $title  [$(Get-Date -Format 'HH:mm:ss.fff')]" }
function Run([string]$file, [string[]]$arguments) {
    Say "> $file $($arguments -join ' ')"
    $output = & $file @arguments 2>&1
    $code = $LASTEXITCODE
    foreach ($line in $output) { Say "  $line" }
    Say "  (exit code $code)"
    return $code
}
function Devices([string]$title) {
    Section $title
    $found = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match 'VID_(04E8|18D1)' })
    if ($found.Count -eq 0) { Say '(no phone present)' }
    foreach ($device in $found) {
        $inf = (Get-PnpDeviceProperty -InstanceId $device.InstanceId -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue).Data
        $provider = (Get-PnpDeviceProperty -InstanceId $device.InstanceId -KeyName 'DEVPKEY_Device_DriverProvider' -ErrorAction SilentlyContinue).Data
        Say "$($device.InstanceId)   $($device.FriendlyName)   status $($device.Status)   service $($device.Service)   inf $inf   provider $provider"
    }
}
function Package-In { [bool](@(& pnputil.exe /enum-drivers 2>&1) -match 'squigl-accessory\.inf') }
function Certificates {
    @('My', 'Root', 'TrustedPublisher' | ForEach-Object {
        $store = $_
        Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object { $_.Subject -like '*Squigl accessory driver*' } |
            ForEach-Object { "$store (private key: $($_.HasPrivateKey))" }
    })
}

Remove-Item $Log -ErrorAction SilentlyContinue
$verdict = @()
Section 'System'
$os = Get-CimInstance Win32_OperatingSystem
Say "$($os.Caption) build $($os.BuildNumber), as $(whoami)"
Say "setup: $Setup ($(if (Test-Path $Setup) { (Get-Item $Setup).Length } else { 'MISSING' }) bytes)"
Say "before: package in: $(Package-In); certificates: $((Certificates) -join ', ')"
Devices 'Devices before'

Section 'Install'
$install = Start-Process -FilePath $Setup -ArgumentList '/S' -Wait -PassThru
Say "installer exit code $($install.ExitCode)"
if (Test-Path $Dir) {
    Get-ChildItem $Dir -Recurse | ForEach-Object { Say "  $($_.FullName.Substring($Dir.Length))  $($_.Length)" }
}
if (Test-Path $DriverLog) { Say '--- driver.log'; Get-Content $DriverLog | ForEach-Object { Say "  $_" } }
$in = Package-In
$certs = Certificates
Say "package in: $in; certificates: $($certs -join ', ')"
$verdict += "INSTALL: exit code $($install.ExitCode); app there: $(Test-Path (Join-Path $Dir 'squigl.exe')); driver package in: $in"
$verdict += "KEY: private key kept: $([bool]($certs -match 'private key: True'))"

$cli = Join-Path $Dir 'squigl-cli.exe'
if (Test-Path $cli) {
    Section 'The cameras (the switch to accessory mode happens here)'
    $listed = Run $cli @('--list-sizes')
    Start-Sleep -Seconds 3
    Devices 'Devices after the switch'
    Section 'The self-test, from where the installer put it'
    $own = Join-Path $PSScriptRoot 'installer-selftest.log'
    Remove-Item $own -ErrorAction SilentlyContinue
    $code = Run $cli @('--usb-selftest', '--selftest-log', $own)
    $verdict += "LIST: exit code $listed"
    $verdict += "SELFTEST: exit code $code"
    if (Test-Path $own) { $verdict += @(Get-Content $own | Where-Object { $_ -match '^(PASS|FAIL)' }) }
} else {
    $verdict += 'SELFTEST: squigl-cli.exe is not there'
}

Section 'Does the app start'
$app = Join-Path $Dir 'squigl.exe'
if (Test-Path $app) {
    $env:SQUIGL_LOG_FILE = Join-Path $PSScriptRoot 'app.log'
    Remove-Item $env:SQUIGL_LOG_FILE -ErrorAction SilentlyContinue
    $help = Run $app @('--help')
    $verdict += "APP: --help exit code $help"
}

Section 'Uninstall'
$uninstall = Join-Path $Dir 'uninstall.exe'
if (Test-Path $uninstall) {
    $gone = Start-Process -FilePath $uninstall -ArgumentList '/S' -Wait -PassThru
    Say "uninstaller exit code $($gone.ExitCode)"
    Start-Sleep -Seconds 8
}
if (Test-Path $DriverLog) { Say '--- driver.log'; Get-Content $DriverLog | Select-Object -Last 14 | ForEach-Object { Say "  $_" } }
$left = if (Test-Path $Dir) { @(Get-ChildItem $Dir -Recurse | ForEach-Object { $_.FullName.Substring($Dir.Length) }) } else { @() }
$verdict += "UNINSTALL: driver package left: $(Package-In); certificates left: $((Certificates) -join ', '); files left: $($left -join ', ')"
Devices 'Devices after'

Section 'Verdict'
Say ($verdict -join "`n")
Say 'DONE'
