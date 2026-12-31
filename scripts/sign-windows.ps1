param(
  [Parameter(Mandatory = $true)][string]$FilePath,
  [string]$TimestampUrl = $env:MOTE_WINDOWS_TIMESTAMP_URL
)
$ErrorActionPreference = 'Stop'

if (-not $env:MOTE_WINDOWS_PFX_BASE64 -or -not $env:MOTE_WINDOWS_PFX_BASE64.Trim()) {
  throw 'MOTE_WINDOWS_PFX_BASE64 is required for Windows code signing'
}
if (-not $env:MOTE_WINDOWS_PFX_PASSWORD -or -not $env:MOTE_WINDOWS_PFX_PASSWORD.Trim()) {
  throw 'MOTE_WINDOWS_PFX_PASSWORD is required for Windows code signing'
}
if (-not $TimestampUrl -or -not $TimestampUrl.Trim()) {
  $TimestampUrl = 'http://timestamp.digicert.com'
}

$pfxPath = Join-Path ([System.IO.Path]::GetTempPath()) ("mote-sign-" + [Guid]::NewGuid().ToString('N') + ".pfx")
try {
  $bytes = [Convert]::FromBase64String($env:MOTE_WINDOWS_PFX_BASE64.Trim())
  [System.IO.File]::WriteAllBytes($pfxPath, $bytes)
  $cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
    $pfxPath,
    $env:MOTE_WINDOWS_PFX_PASSWORD
  )
  $signature = Set-AuthenticodeSignature -FilePath $FilePath -Certificate $cert -HashAlgorithm SHA256 -TimestampServer $TimestampUrl
  if ($signature.Status -ne 'Valid') {
    throw "Authenticode signature status is $($signature.Status): $($signature.StatusMessage)"
  }
  if ($signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint) {
    throw 'Authenticode signer certificate thumbprint mismatch'
  }
  Write-Output "signed (Authenticode): $FilePath"
} finally {
  Remove-Item -LiteralPath $pfxPath -Force -ErrorAction SilentlyContinue
}
