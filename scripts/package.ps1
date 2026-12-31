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
  & cargo build --release --locked --target $target
} else {
  & cargo build --release --locked
}
if ($LASTEXITCODE -ne 0) { throw 'cargo build --release --locked failed' }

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

$signingConfigured = ($env:MOTE_WINDOWS_PFX_BASE64 -and $env:MOTE_WINDOWS_PFX_BASE64.Trim()) -or ($env:MOTE_WINDOWS_PFX_PASSWORD -and $env:MOTE_WINDOWS_PFX_PASSWORD.Trim())
if ($signingConfigured) {
  if (-not $env:MOTE_WINDOWS_PFX_BASE64 -or -not $env:MOTE_WINDOWS_PFX_BASE64.Trim()) {
    throw 'MOTE_WINDOWS_PFX_BASE64 is required when MOTE_WINDOWS_PFX_PASSWORD is set'
  }
  if (-not $env:MOTE_WINDOWS_PFX_PASSWORD -or -not $env:MOTE_WINDOWS_PFX_PASSWORD.Trim()) {
    throw 'MOTE_WINDOWS_PFX_PASSWORD is required when MOTE_WINDOWS_PFX_BASE64 is set'
  }
  if (-not $onWindows) {
    throw 'Windows code signing requires a Windows host'
  }
  & (Join-Path $PSScriptRoot 'sign-windows.ps1') -FilePath (Join-Path $stage $binName)
} else {
  Write-Output 'code signing (Windows): skipped (MOTE_WINDOWS_PFX_BASE64 not set)'
}

$zip = "$stage.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "$zip.sha256" -Value "$hash  $(Split-Path -Leaf $zip)" -Encoding Ascii
Remove-Item -Recurse -Force $stage
$smokeDir = Join-Path ([System.IO.Path]::GetTempPath()) ("mote-smoke-" + [Guid]::NewGuid().ToString('N'))
try {
  New-Item -ItemType Directory -Path $smokeDir -Force | Out-Null
  & tar -xf $zip -C $smokeDir
  if ($LASTEXITCODE -ne 0) { throw 'smoke test: failed to extract packaged zip' }
  $smokeBase = Join-Path $smokeDir "mote-v$version-$target"
  if (-not (Test-Path $smokeBase)) { $smokeBase = $smokeDir }
  $smokeBin = Join-Path $smokeBase $binName
  if (-not (Test-Path $smokeBin)) { throw "smoke test: missing $binName in archive" }
  $smokeVersion = (& $smokeBin --version | Out-String).Trim()
  if ($LASTEXITCODE -ne 0 -or $smokeVersion -ne "mote $version") {
    throw "smoke test: version mismatch: $smokeVersion"
  }
  Write-Output "smoke test (Windows): $smokeVersion"
} finally {
  Remove-Item -Recurse -Force $smokeDir -ErrorAction SilentlyContinue
}
Write-Output "packaged: $zip"
