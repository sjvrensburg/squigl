# Spike S9, the Windows probe: what Windows makes of the phone before and after the
# switch to accessory mode, and which route gets a WinUSB handle. One run, one log.
#
#   probe.ps1                 the whole probe (needs admin for the driver step)
#   probe.ps1 -ListOnly       only say what is there (changes nothing)
#   probe.ps1 -NoDriver       stop before installing anything
#   probe.ps1 -Remove         take the spike's driver and certificate out again
#   probe.ps1 -SelfTest EXE   install the driver, then run `EXE --usb-selftest`
#                             (squigl-cli.exe, as CI builds it) and log what it says
#
# Written for Windows PowerShell 5.1, as the QEMU guest agent runs it (SYSTEM, no
# desktop): nothing here asks a question.
param(
    [string]$Exe = (Join-Path $PSScriptRoot 's9-aoa-host.exe'),
    [string]$Log = (Join-Path $PSScriptRoot 's9-probe.log'),
    [string[]]$Vendors = @('04E8', '18D1'),
    [string]$SelfTest = '',
    [switch]$ListOnly,
    [switch]$NoDriver,
    [switch]$Remove
)
$ErrorActionPreference = 'Continue'
$Subject = 'CN=squigl S9 spike'
$Work = Join-Path $PSScriptRoot 'driver'

function Say([string]$text) {
    Add-Content -Path $Log -Value $text -Encoding UTF8
}

function Section([string]$title) {
    Say ''
    Say "=== $title  [$(Get-Date -Format 'HH:mm:ss.fff')]"
}

# Runs a program, puts everything it prints in the log, returns its exit code.
function Run([string]$file, [string[]]$arguments) {
    Say "> $file $($arguments -join ' ')"
    $output = & $file @arguments 2>&1
    $code = $LASTEXITCODE
    foreach ($line in $output) { Say "  $line" }
    Say "  (exit code $code)"
    return $code
}

# Every present device of the phone's vendor or Google's, with its driver.
function Devices([string]$title) {
    Section $title
    $pattern = 'VID_(' + ($Vendors -join '|') + ')'
    $found = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match $pattern })
    if ($found.Count -eq 0) { Say '(no such device present)' }
    foreach ($device in $found) {
        Say "$($device.InstanceId)"
        Say "    name: $($device.FriendlyName)   class: $($device.Class)   status: $($device.Status)   problem: $($device.Problem)   service: $($device.Service)"
        foreach ($key in 'DEVPKEY_Device_HardwareIds', 'DEVPKEY_Device_CompatibleIds',
            'DEVPKEY_Device_DriverInfPath', 'DEVPKEY_Device_DriverProvider',
            'DEVPKEY_Device_Parent') {
            $property = Get-PnpDeviceProperty -InstanceId $device.InstanceId -KeyName $key -ErrorAction SilentlyContinue
            if ($property -and $null -ne $property.Data) {
                Say "    $($key -replace 'DEVPKEY_Device_', ''): $(@($property.Data) -join ' | ')"
            }
        }
    }
}

function Accessory-Present {
    @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match 'VID_18D1&PID_2D0[0-5]' }).Count -gt 0
}

function Remove-Spike {
    Section 'Removing the spike driver and certificate'
    $published = & pnputil.exe /enum-drivers 2>&1
    $name = $null
    foreach ($line in $published) {
        if ($line -match '(oem\d+\.inf)') { $name = $Matches[1] }
        if ($line -match 'squigl-aoa\.inf' -and $name) {
            Run 'pnputil.exe' @('/delete-driver', $name, '/uninstall', '/force') | Out-Null
        }
    }
    foreach ($store in 'My', 'Root', 'TrustedPublisher') {
        Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object { $_.Subject -eq $Subject } |
            ForEach-Object {
                Say "removing $($_.Thumbprint) from $store"
                Remove-Item $_.PSPath -Force
            }
    }
    Run 'pnputil.exe' @('/scan-devices') | Out-Null
}

# A WinUSB package for accessory mode, signed with a certificate made here and
# trusted on this machine alone: what libwdi (Zadig) does, with inbox tools.
function Install-Driver {
    Section 'Installing a self-signed WinUSB package for 18D1:2D00 / 2D01'
    New-Item -ItemType Directory -Force -Path $Work | Out-Null
    $inf = Join-Path $Work 'squigl-aoa.inf'
    $cat = Join-Path $Work 'squigl-aoa.cat'
    Remove-Item $cat -ErrorAction SilentlyContinue
    @'
[Version]
Signature   = "$Windows NT$"
Class       = USBDevice
ClassGUID   = {88BAE032-5A81-49f0-BC3D-A4FF138216D6}
Provider    = %Provider%
CatalogFile = squigl-aoa.cat
DriverVer   = 01/01/2026,0.0.9.0
PnpLockdown = 1

[Manufacturer]
%Provider% = Devices,NTamd64

[Devices.NTamd64]
%Accessory% = Install, USB\VID_18D1&PID_2D00
%Accessory% = Install, USB\VID_18D1&PID_2D01&MI_00
%Accessory% = Install, USB\VID_18D1&PID_2D04&MI_00
%Accessory% = Install, USB\VID_18D1&PID_2D05&MI_00

[Install]
Include = winusb.inf
Needs   = WINUSB.NT

[Install.Services]
Include = winusb.inf
Needs   = WINUSB.NT.Services

[Install.HW]
AddReg = Interface

[Interface]
HKR,,DeviceInterfaceGUIDs,0x10000,"{6f0a3b52-9d1c-4f0e-8a51-5c9e2d7b1a09}"

[Strings]
Provider  = "squigl (spike S9)"
Accessory = "Android accessory (squigl spike)"
'@ | Set-Content -Path $inf -Encoding ASCII

    try {
        $cert = Get-ChildItem Cert:\LocalMachine\My | Where-Object { $_.Subject -eq $Subject } | Select-Object -First 1
        if (-not $cert) {
            $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $Subject `
                -CertStoreLocation Cert:\LocalMachine\My -NotAfter (Get-Date).AddYears(1)
        }
        Say "certificate $($cert.Thumbprint)"
        $cer = Join-Path $Work 'squigl-s9.cer'
        Export-Certificate -Cert $cert -FilePath $cer | Out-Null
        Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
        Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    } catch {
        Say "certificate step failed: $_"
        return $false
    }

    foreach ($version in 2, 1) {
        try {
            Remove-Item $cat -ErrorAction SilentlyContinue
            New-FileCatalog -Path $inf -CatalogFilePath $cat -CatalogVersion $version | Out-Null
            $signature = Set-AuthenticodeSignature -FilePath $cat -Certificate $cert -HashAlgorithm SHA256
            Say "catalog version ${version}: signature $($signature.Status) $($signature.StatusMessage)"
        } catch {
            Say "catalog version ${version} failed: $_"
            continue
        }
        $code = Run 'pnputil.exe' @('/add-driver', $inf, '/install')
        if ($code -eq 0 -or $code -eq 3010 -or $code -eq 259) {
            Run 'pnputil.exe' @('/scan-devices') | Out-Null
            Start-Sleep -Seconds 5
            return $true
        }
    }
    return $false
}

# ---------------------------------------------------------------------------------

if ($Remove) {
    Remove-Spike
    Devices 'Devices after removing'
    Say 'REMOVED'
    exit 0
}

Remove-Item $Log -ErrorAction SilentlyContinue
Section 'System'
$os = Get-CimInstance Win32_OperatingSystem
Say "$($os.Caption) build $($os.BuildNumber), PowerShell $($PSVersionTable.PSVersion), as $(whoami)"
try { Say "Secure Boot: $(Confirm-SecureBootUEFI)" } catch { Say "Secure Boot: $_" }
Say "exe: $Exe ($(if (Test-Path $Exe) { (Get-Item $Exe).Length } else { 'MISSING' }) bytes)"

if ($SelfTest) {
    Say "self-test exe: $SelfTest ($(if (Test-Path $SelfTest) { (Get-Item $SelfTest).Length } else { 'MISSING' }) bytes)"
    Devices 'Devices before the self-test'
    # The driver first: the accessory then has it the moment it appears.
    $installed = Install-Driver
    Say "driver installed: $installed"
    Section 'The cameras (the switch to accessory mode happens here)'
    $env:RUST_LOG = 'debug'
    $listed = Run $SelfTest @('--list-sizes')
    Devices 'Devices after the switch'
    Section 'The self-test'
    $own = Join-Path $PSScriptRoot 'selftest.log'
    Remove-Item $own -ErrorAction SilentlyContinue
    $code = Run $SelfTest @('--usb-selftest', '--selftest-log', $own)
    Section 'Verdict'
    Say "LIST: exit code $listed"
    Say "SELFTEST: exit code $code"
    if (Test-Path $own) { Get-Content $own | Where-Object { $_ -match '^(PASS|FAIL)' } | ForEach-Object { Say $_ } }
    Say 'DONE'
    exit $code
}

Devices 'Devices before the switch'
Section 'What nusb sees'
Run $Exe @('list') | Out-Null
if ($ListOnly) {
    Say 'LISTED'
    exit 0
}

$verdict = @()
if (Accessory-Present) {
    $verdict += 'the phone was already in accessory mode: the switch was not tested'
} else {
    Section 'The switch (requests 51, 52, 53 through each interface)'
    $switched = Run $Exe @('switch')
    if ($switched -ne 0) {
        $verdict += 'SWITCH: no route took the requests with the drivers Windows has'
        Say ''
        Say ($verdict -join "`n")
        Say 'DONE'
        exit 1
    }
    $verdict += 'SWITCH: worked with the drivers Windows has'
    $waited = 0
    while (-not (Accessory-Present) -and $waited -lt 60) {
        Start-Sleep -Milliseconds 500
        $waited += 0.5
    }
    Say "accessory seen by Windows after $waited s: $(Accessory-Present)"
    Start-Sleep -Seconds 5    # time for Windows to look for a driver
}

Devices 'Devices after the switch'
Section 'Stream with the drivers Windows has'
$stream = Run $Exe @('run', '--seconds', '6')
if ($stream -eq 0) {
    $verdict += 'STREAM: worked with no driver of ours'
} else {
    $verdict += 'STREAM: not without a driver'
    if (-not $NoDriver) {
        $installed = Install-Driver
        Devices 'Devices after the driver install'
        if ($installed) {
            Section 'Stream with the self-signed WinUSB package'
            $stream = Run $Exe @('run', '--seconds', '6')
            if ($stream -eq 0) {
                $verdict += 'STREAM: worked with the self-signed WinUSB package'
            } else {
                $verdict += 'STREAM: failed even with the self-signed WinUSB package'
            }
        } else {
            $verdict += 'DRIVER: the self-signed package did not install'
        }
    }
}

Section 'Verdict'
Say ($verdict -join "`n")
Say 'DONE'
