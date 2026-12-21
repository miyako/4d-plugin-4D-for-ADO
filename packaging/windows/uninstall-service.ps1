<#
.SYNOPSIS
Stops and removes the DBGateway Windows service.

.DESCRIPTION
Stops the service, deletes it from the Service Control Manager and leaves the
data directory (configuration and logs) in place unless -RemoveData is given.
Run this from an elevated PowerShell prompt.
#>
[CmdletBinding()]
param(
    [string]$Name = 'dbgateway',
    [string]$DataDirectory = (Join-Path $env:ProgramData 'DBGateway'),
    [switch]$RemoveData
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Removing a service needs an elevated PowerShell prompt (Run as Administrator).'
}

$exe = Join-Path $PSScriptRoot 'dbgateway.exe'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "dbgateway.exe not found next to this script ($PSScriptRoot)"
}

& $exe service uninstall --name $Name
if ($LASTEXITCODE -ne 0) { throw "cannot remove service '$Name'" }

if (Get-Service -Name $Name -ErrorAction SilentlyContinue) {
    throw "service '$Name' still exists"
}
Write-Host "removed service '$Name'"

if ($RemoveData) {
    if (Test-Path -LiteralPath $DataDirectory -PathType Container) {
        Remove-Item -LiteralPath $DataDirectory -Recurse -Force
        Write-Host "removed $DataDirectory"
    }
} else {
    Write-Host "kept configuration and logs in $DataDirectory (remove with -RemoveData)"
}
