# Installs (or, with -Remove, takes out) the WinUSB driver package for an Android
# phone in accessory mode, squigl-accessory.inf beside this script. Run elevated, by
# Squigl's installer and uninstaller; nothing here asks a question.
#
# Windows takes a driver package only with a signed catalog. This one is signed on
# this computer, with a certificate made here for the purpose and trusted by this
# computer alone -- what Zadig (libwdi) does. The certificate's private key is
# deleted as soon as the catalog is signed, so nothing else can ever be signed with
# what this computer was told to trust.
#
# Written for Windows PowerShell 5.1.
param(
    [switch]$Remove,
    [string]$Log = (Join-Path $env:ProgramData 'Squigl\driver.log')
)
$ErrorActionPreference = 'Continue'
$Subject = 'CN=Squigl accessory driver (this computer only)'
$Inf = Join-Path $PSScriptRoot 'squigl-accessory.inf'
$Cat = Join-Path $PSScriptRoot 'squigl-accessory.cat'
$Cer = Join-Path $PSScriptRoot 'squigl-accessory.cer'

New-Item -ItemType Directory -Force -Path (Split-Path $Log) | Out-Null
function Say([string]$text) {
    Add-Content -Path $Log -Value "[$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')] $text" -Encoding UTF8
}

# Started from PowerShell 7 (a terminal, a build step), this Windows PowerShell
# inherits a module path that hides its own modules: no Cert: drive, no certificate
# cmdlets. Its own path, then, and the two modules by name.
$env:PSModulePath = "$PSHOME\Modules;$env:ProgramFiles\WindowsPowerShell\Modules"
foreach ($module in 'Microsoft.PowerShell.Security', 'PKI') {
    try { Import-Module $module -ErrorAction Stop } catch { Say "module ${module}: $_" }
}

# Runs a program, logs what it prints, returns its exit code.
function Run([string]$file, [string[]]$arguments) {
    Say "> $file $($arguments -join ' ')"
    $output = & $file @arguments 2>&1
    $code = $LASTEXITCODE
    foreach ($line in $output) { Say "  $line" }
    Say "  (exit code $code)"
    return $code
}

function Remove-Package {
    $published = & pnputil.exe /enum-drivers 2>&1
    $name = $null
    foreach ($line in $published) {
        if ($line -match '(oem\d+\.inf)') { $name = $Matches[1] }
        if ($line -match 'squigl-accessory\.inf' -and $name) {
            Run 'pnputil.exe' @('/delete-driver', $name, '/uninstall', '/force') | Out-Null
            $name = $null
        }
    }
}

function Remove-Certificates {
    foreach ($store in 'My', 'Root', 'TrustedPublisher') {
        Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object { $_.Subject -eq $Subject } |
            ForEach-Object {
                Say "removing certificate $($_.Thumbprint) from $store"
                Remove-Item $_.PSPath -Force -DeleteKey -ErrorAction SilentlyContinue
                if (Test-Path $_.PSPath) { Remove-Item $_.PSPath -Force }
            }
    }
}

if ($Remove) {
    Say 'Removing the accessory driver package'
    Remove-Package
    Remove-Certificates
    Remove-Item $Cat, $Cer -ErrorAction SilentlyContinue
    Run 'pnputil.exe' @('/scan-devices') | Out-Null
    Say 'REMOVED'
    exit 0
}

Say 'Installing the accessory driver package'
# An earlier install's package and certificates would only pile up.
Remove-Package
Remove-Certificates
$installed = $false
try {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $Subject `
        -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy NonExportable `
        -NotAfter (Get-Date).AddYears(10)
    Say "certificate $($cert.Thumbprint)"
    Export-Certificate -Cert $cert -FilePath $Cer | Out-Null
    Import-Certificate -FilePath $Cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate -FilePath $Cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null

    Remove-Item $Cat -ErrorAction SilentlyContinue
    New-FileCatalog -Path $Inf -CatalogFilePath $Cat -CatalogVersion 2 | Out-Null
    $signature = Set-AuthenticodeSignature -FilePath $Cat -Certificate $cert -HashAlgorithm SHA256
    Say "catalog signature: $($signature.Status) $($signature.StatusMessage)"

    $code = Run 'pnputil.exe' @('/add-driver', $Inf, '/install')
    # 0, or "restart needed", or "no device to put it on yet": all are in.
    $installed = ($code -eq 0 -or $code -eq 3010 -or $code -eq 259)
} catch {
    Say "failed: $_"
} finally {
    # The private key goes whatever happened; the public half stays trusted.
    Get-ChildItem Cert:\LocalMachine\My | Where-Object { $_.Subject -eq $Subject } |
        ForEach-Object { Remove-Item $_.PSPath -Force -DeleteKey }
}
if ($installed) {
    Run 'pnputil.exe' @('/scan-devices') | Out-Null
    Say 'INSTALLED'
    exit 0
}
Remove-Certificates
Say 'NOT INSTALLED'
exit 1
