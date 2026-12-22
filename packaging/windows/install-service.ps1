<#
.SYNOPSIS
Installs and starts DBGateway as a Windows service.

.DESCRIPTION
Registers dbgateway.exe (found next to this script) with the Service Control
Manager, so the gateway starts with Windows and runs without a console. Run
this from an elevated PowerShell prompt.

The configuration file is copied to ProgramData so that the service does not
depend on the extracted ZIP: the SCM starts a service in a system working
directory, and an unzipped folder can be moved or deleted at any time.

.PARAMETER Config
Configuration file to install. The default is dbgateway.toml next to this
script if it exists, otherwise dbgateway.toml.example, which contains a
generated authentication token.

.PARAMETER Name
Service name. Defaults to dbgateway.

.PARAMETER Account
Account to run the service as. Defaults to LocalSystem. Any other account
needs -Password and gets write access to the data directory.

.EXAMPLE
PS> .\install-service.ps1

.EXAMPLE
PS> .\install-service.ps1 -Account 'NT AUTHORITY\LocalService'
#>
[CmdletBinding()]
param(
    [string]$Config = '',
    [string]$Name = 'dbgateway',
    [string]$DisplayName = 'DBGateway',
    [string]$Description = 'DBGateway service for the 4D for ADO replacement plugin',
    [string]$Account = '',
    [string]$Password = '',
    [string]$DataDirectory = (Join-Path $env:ProgramData 'DBGateway'),
    [switch]$Manual,
    [switch]$NoStart
)

# Windows PowerShell 5.1 resolves its type data through PSModulePath, and the
# process that starts this script may have inherited PowerShell 7's: 5.1 then
# refuses the first cmdlet it runs ("members already present"). This script
# needs no module at all, so drop the inherited path and give 5.1 one harmless
# cmdlet to settle on before errors become exceptions.
if ($env:PSModulePath -and $PSVersionTable.PSVersion.Major -lt 6) {
    $env:PSModulePath = ''
    $Error.Clear()
    Get-Date -ErrorAction SilentlyContinue | Out-Null
}

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The setup runs this script with its output hidden, so a throw would otherwise
# leave no trace: the installer reported success and the machine had no service
# until 0.1.5 added the check. Record the reason where a technician can find it.
trap {
    $line = "$(Get-Date -Format o) $($_.Exception.GetType().Name): $($_.Exception.Message)"
    try {
        $directory = Join-Path $env:ProgramData 'DBGateway'
        if (-not (Test-Path -LiteralPath $directory)) {
            New-Item -ItemType Directory -Path $directory | Out-Null
        }
        $line | Add-Content -LiteralPath (Join-Path $directory 'install-error.log') -Encoding utf8
        Write-Host "wrote $line"
    } catch {
        # Nothing left to do: the original error still decides the exit code.
    }
    break
}

function Assert-Elevated {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Installing a service needs an elevated PowerShell prompt (Run as Administrator).'
    }
}

function Assert-SignedBinary([string]$Path) {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid') {
        throw "$Path is not validly signed ($($signature.Status)); download the archive again instead of rebuilding it."
    }
    if ($signature.SignerCertificate.Subject -notmatch 'O=') {
        throw "unexpected signer certificate: $($signature.SignerCertificate.Subject)"
    }
    Write-Host "signature: $($signature.SignerCertificate.Subject)"
    if ($signature.TimeStamperCertificate) {
        Write-Host "timestamp: $($signature.TimeStamperCertificate.Subject)"
    } else {
        Write-Host 'timestamp: none (the signature expires with its certificate)'
    }
}

function Resolve-FullPath([string]$Path) {
    # Resolve-Path answers with \?\C:\... for some locations, and that form ends
    # up verbatim in the service configuration, where it is noise at best.
    if (-not (Test-Path -LiteralPath $Path)) { throw "not found: $Path" }
    return (Get-Item -LiteralPath $Path).FullName
}

function New-Configuration([string]$Path) {
    # A cryptographic generator, and an explicit byte[]: Windows PowerShell 5.1
    # -- which is what {sys}\WindowsPowerShell runs -- cannot bind an Object[] to
    # ToBase64String, so the pipeline form failed there and the service was never
    # installed. Get-Random was the wrong tool for a token in any case.
    $bytes = New-Object 'byte[]' 32
    $generator = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $generator.GetBytes($bytes) } finally { $generator.Dispose() }
    $token = [Convert]::ToBase64String($bytes)
    $hash = $token | & $script:Exe hash-token
    if ($LASTEXITCODE -ne 0) { throw 'cannot hash the generated token' }
    $hash = ($hash | Out-String).Trim()
    # $Path is the configuration file; the log goes beside it. Using the file
    # path here once produced log.file = "...\dbgateway.toml\dbgateway.log",
    # which no directory holds, so the service installed and then refused to
    # start -- and the installer, running the script hidden, said nothing.
    $escapedDirectory = (Split-Path -Parent $Path).Replace('\', '\\')
    @"
# DBGateway configuration written by install-service.ps1 $(Get-Date -Format o)
[server]
listen = ["127.0.0.1:19790"]

[auth]
mode = "token"
token_sha256 = ["$hash"]

[log]
level = "info"
file = "$escapedDirectory\\dbgateway.log"
max_bytes = 16777216
"@ | Set-Content -LiteralPath $Path -Encoding ascii
    Write-Host "generated $Path"
    Write-Host "client token (store it in the 4D database, it is not recoverable):"
    Write-Host "  $token"
}

Assert-Elevated
$script:Exe = Join-Path $PSScriptRoot 'dbgateway.exe'
if (-not (Test-Path -LiteralPath $script:Exe -PathType Leaf)) {
    throw "dbgateway.exe not found next to this script ($PSScriptRoot)"
}
Assert-SignedBinary $script:Exe

if (-not (Test-Path -LiteralPath $DataDirectory -PathType Container)) {
    New-Item -ItemType Directory -Path $DataDirectory | Out-Null
}
$DataDirectory = Resolve-FullPath $DataDirectory

if (-not $Config) {
    $candidate = Join-Path $PSScriptRoot 'dbgateway.toml'
    if (Test-Path -LiteralPath $candidate -PathType Leaf) {
        $Config = $candidate
    } else {
        $Config = Join-Path $DataDirectory 'dbgateway.toml'
        # An upgrade reuses the installed configuration: generating a new token
        # would leave every client unable to authenticate.
        if (Test-Path -LiteralPath $Config -PathType Leaf) {
            Write-Host "keeping the existing $Config"
        } else {
            New-Configuration $Config
        }
    }
}
$Config = Resolve-FullPath $Config
& $script:Exe check-config --config $Config
if ($LASTEXITCODE -ne 0) { throw "configuration is not valid: $Config" }

$installedConfig = Join-Path $DataDirectory 'dbgateway.toml'
if ($Config -ne $installedConfig) {
    Copy-Item -LiteralPath $Config -Destination $installedConfig -Force
    Write-Host "copied configuration to $installedConfig"
}

if ($Account -and $Account -notmatch '^(LocalSystem|NT AUTHORITY\\(SYSTEM|LocalService|NetworkService))$') {
    & icacls $DataDirectory /grant "${Account}:(OI)(CI)M" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "cannot grant $Account write access to $DataDirectory" }
}

$arguments = @('service', 'install', '--config', $installedConfig, '--name', $Name,
    '--display-name', $DisplayName, '--description', $Description)
if ($Manual) { $arguments += '--manual' }
if ($NoStart) { $arguments += '--no-start' }
if ($Account) {
    $arguments += @('--account', $Account)
    if ($Password) { $arguments += @('--password', $Password) }
}
if (Get-Service -Name $Name -ErrorAction SilentlyContinue) {
    Write-Host "updating the existing '$Name' service"
    & $script:Exe service stop --name $Name
    if ($LASTEXITCODE -ne 0) { throw "cannot stop the existing '$Name' service" }
}
& $script:Exe @arguments
if ($LASTEXITCODE -ne 0) { throw 'service installation failed' }

& $script:Exe service query --name $Name
Write-Host ''
Write-Host "installed '$Name' from $DataDirectory"
Write-Host "  configuration: $installedConfig"
Write-Host "  logs:          $DataDirectory\dbgateway.log"
Write-Host '  remove with:   .\uninstall-service.ps1'
