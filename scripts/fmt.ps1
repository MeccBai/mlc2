#requires -Version 7.0
[CmdletBinding()]
param([string]$Mlc = 'mlc')

$ErrorActionPreference = 'Stop'
$compiler = (Get-Command $Mlc -CommandType Application).Source
$repo = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName

function Invoke-SourceFormat([IO.DirectoryInfo]$Root) {
    # mlc fmt walks up to the nearest project root.
    for ($dir = $Root; $dir; $dir = $dir.Parent) {
        foreach ($name in 'Project.toml', 'project.toml') {
            if (Test-Path -LiteralPath (Join-Path $dir.FullName $name)) {
                throw "An enclosing $name would expand formatting beyond $Root"
            }
        }
    }

    Push-Location -LiteralPath $Root.FullName
    try {
        & $compiler fmt
        if ($LASTEXITCODE -ne 0) { throw "Formatting $Root failed ($LASTEXITCODE)." }
    } finally {
        Pop-Location
    }
}

Write-Host 'Formatting examples'
Invoke-SourceFormat (Join-Path $repo 'crates/examples/sources')

# Keep mlc fmt's library protection intact. Only stage repository package sources.
$paths = git -C $repo -c core.quotepath=false ls-files --cached --others --exclude-standard -- 'packages/*/*/source/*.mml'
if ($LASTEXITCODE -ne 0) { throw 'Could not enumerate package sources.' }

$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$stage = New-Item -ItemType Directory -Path (Join-Path $temp "mlc-fmt-$([guid]::NewGuid())")
try {
    $files = [Collections.Generic.Dictionary[string,string]]::new()
    foreach ($path in $paths) {
        $source = Join-Path $repo $path
        if (!(Test-Path -LiteralPath $source -PathType Leaf)) { continue }
        $copy = Join-Path $stage.FullName $path.Substring('packages/'.Length)
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($copy)) | Out-Null
        [IO.File]::Copy($source, $copy)
        $files[$source] = $copy
    }

    Write-Host "Formatting $($files.Count) package sources"
    Invoke-SourceFormat $stage | ForEach-Object { $_.Replace($stage.FullName, (Join-Path $repo 'packages')) }
    foreach ($source in $files.Keys) {
        $copy = $files[$source]
        if ((Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $copy).Hash) {
            [IO.File]::Copy($copy, $source, $true)
        }
    }
} finally {
    if ((Resolve-Path -LiteralPath $stage.FullName).Path -eq $stage.FullName -and
        $stage.Parent.FullName -eq [IO.Path]::TrimEndingDirectorySeparator($temp)) {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
}
