$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

$match = Select-String -Path (Join-Path $repo 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $match) { throw 'version not found in Cargo.toml' }
$version = $match.Matches[0].Groups[1].Value

$hostLine = (& rustc -vV | Select-String '^host: ').ToString()
$hostTarget = ($hostLine -split '\s+')[1].Trim()
$target = if ($env:MOTE_TARGET) { $env:MOTE_TARGET } else { $hostTarget }
if ($target -ne $hostTarget) {
  & cargo build --release --target $target
} else {
  & cargo build --release
}
if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed' }

$onWindows = [System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT
$binName = if ($onWindows) { 'mote.exe' } else { 'mote' }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$bin = if ($target -ne $hostTarget) {
  Join-Path $targetDir "$target\release\$binName"
} else {
  Join-Path $targetDir "release\$binName"
}

$dist = Join-Path $repo 'dist'
$stage = Join-Path $dist "mote-v$version-$target"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item $bin (Join-Path $stage $binName)
Copy-Item (Join-Path $repo 'README.md') $stage
Copy-Item (Join-Path $repo 'LICENSE') $stage
Copy-Item (Join-Path $repo 'CHANGELOG.md') $stage
Copy-Item (Join-Path $repo 'examples') $stage -Recurse
Copy-Item (Join-Path $repo 'docs') $stage -Recurse

$zip = "$stage.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "$zip.sha256" -Value "$hash  $(Split-Path -Leaf $zip)" -Encoding Ascii
Remove-Item -Recurse -Force $stage
Write-Output "packaged: $zip"
