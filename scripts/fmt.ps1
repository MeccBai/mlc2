#requires -Version 7.0
[CmdletBinding()]
param([string]$Mlc = 'mlc')

$ErrorActionPreference = 'Stop'
$compiler = (Get-Command $Mlc -CommandType Application).Source
$sources = Get-Item -LiteralPath (Join-Path $PSScriptRoot '../crates/examples/sources')

# Without an input file, mlc fmt walks up to the nearest project root.
for ($dir = $sources.Parent; $dir; $dir = $dir.Parent) {
    if (Test-Path -LiteralPath (Join-Path $dir.FullName 'Project.toml')) {
        throw "An enclosing Project.toml would expand formatting beyond $sources"
    }
}

Push-Location -LiteralPath $sources.FullName
try {
    & $compiler fmt
    if ($LASTEXITCODE -ne 0) { throw "Example formatting failed ($LASTEXITCODE)." }
} finally {
    Pop-Location
}
