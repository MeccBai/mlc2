#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet('debug', 'release')][string]$Profile = 'debug',
    [switch]$SkipBuild
)

& (Join-Path $PSScriptRoot 'deploy.ps1') -Profile $Profile -SkipBuild:$SkipBuild -BinariesOnly
