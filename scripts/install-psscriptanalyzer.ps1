$ErrorActionPreference = 'Stop'

$version = '1.25.0'
$sha256 = '14e634c828eb98efb9f40b2918ba90f139ed5eccdf663a2a747736d996995d60'
$url = "https://github.com/PowerShell/PSScriptAnalyzer/releases/download/$version/PSScriptAnalyzer.$version.nupkg"
$installRoot = Join-Path ([System.IO.Path]::GetTempPath()) "mote-psscriptanalyzer-$version"
if (Test-Path -LiteralPath $installRoot) {
  Remove-Item -LiteralPath $installRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $installRoot -Force | Out-Null

$nupkg = Join-Path $installRoot "PSScriptAnalyzer.$version.nupkg"
$zip = Join-Path $installRoot "PSScriptAnalyzer.$version.zip"
Invoke-WebRequest -Uri $url -OutFile $nupkg -UseBasicParsing
$actual = (Get-FileHash -Path $nupkg -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $sha256) {
  throw "PSScriptAnalyzer checksum mismatch: expected $sha256, got $actual"
}
Move-Item -Path $nupkg -Destination $zip

$moduleDir = Join-Path $installRoot $version
Expand-Archive -Path $zip -DestinationPath $moduleDir -Force
$manifest = Join-Path $moduleDir 'PSScriptAnalyzer.psd1'
if (-not (Test-Path -LiteralPath $manifest)) {
  throw 'PSScriptAnalyzer manifest missing from package'
}
Import-Module -Name $manifest -Force -ErrorAction Stop
$loaded = Get-Module -Name PSScriptAnalyzer
if (-not $loaded -or $loaded.Version.ToString() -ne $version) {
  throw "PSScriptAnalyzer $version failed to load"
}
Write-Output "PSScriptAnalyzer $version installed"
