param(
  [Parameter(Mandatory = $true)][string]$FilePath,
  [string]$TimestampUrl = $env:MOTE_WINDOWS_TIMESTAMP_URL,
  [switch]$AllowUntrusted,
  [switch]$NoTimestamp
)
$ErrorActionPreference = 'Stop'

if (-not $env:MOTE_WINDOWS_PFX_BASE64 -or -not $env:MOTE_WINDOWS_PFX_BASE64.Trim()) {
  throw 'MOTE_WINDOWS_PFX_BASE64 is required for Windows code signing'
}
if (-not $env:MOTE_WINDOWS_PFX_PASSWORD -or -not $env:MOTE_WINDOWS_PFX_PASSWORD.Trim()) {
  throw 'MOTE_WINDOWS_PFX_PASSWORD is required for Windows code signing'
}
if (-not $NoTimestamp -and (-not $TimestampUrl -or -not $TimestampUrl.Trim())) {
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
  $params = @{
    FilePath = $FilePath
    Certificate = $cert
    HashAlgorithm = 'SHA256'
  }
  if (-not $NoTimestamp) {
    $params.TimestampServer = $TimestampUrl
  }
  $signature = Set-AuthenticodeSignature @params
  if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint) {
    throw 'Authenticode signer certificate thumbprint mismatch'
  }
  if ($signature.Status -ne 'Valid') {
    $allowedUntrusted = $AllowUntrusted -and $signature.Status -in @('UnknownError', 'NotTrusted')
    if (-not $allowedUntrusted) {
      throw "Authenticode signature status is $($signature.Status): $($signature.StatusMessage)"
    }
  }
  Write-Output "signed (Authenticode): $FilePath"
} finally {
  Remove-Item -LiteralPath $pfxPath -Force -ErrorAction SilentlyContinue
}
