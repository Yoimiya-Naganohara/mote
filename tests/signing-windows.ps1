[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingConvertToSecureStringWithPlainText', '', Justification = 'The signing fixture uses a generated throwaway certificate password.')]
param()
$ErrorActionPreference = 'Stop'
$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("mote-signing-test-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp -Force | Out-Null
$cert = $null
try {
  $fixture = Join-Path $temp 'fixture.exe'
  & rustc (Join-Path $PSScriptRoot 'fixtures\signing-fixture.rs') -o $fixture
  if ($LASTEXITCODE -ne 0) { throw 'rustc fixture build failed' }

  $subject = 'CN=Mote Test Signing ' + [Guid]::NewGuid().ToString('N')
  $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -CertStoreLocation 'Cert:\CurrentUser\My' -KeyExportPolicy Exportable -KeyLength 2048 -HashAlgorithm SHA256 -NotAfter (Get-Date).AddDays(1)
  $password = 'mote-test-password'
  $secure = ConvertTo-SecureString $password -AsPlainText -Force
  $pfx = Join-Path $temp 'test.pfx'
  Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $secure | Out-Null
  $env:MOTE_WINDOWS_PFX_BASE64 = [Convert]::ToBase64String([IO.File]::ReadAllBytes($pfx))
  $env:MOTE_WINDOWS_PFX_PASSWORD = $password
  Remove-Item Env:MOTE_WINDOWS_TIMESTAMP_URL -ErrorAction SilentlyContinue

  $signScript = Join-Path $PSScriptRoot '..\scripts\sign-windows.ps1'
  & $signScript -FilePath $fixture -AllowUntrusted -NoTimestamp
  $signature = Get-AuthenticodeSignature -FilePath $fixture
  if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint) {
    throw 'signed fixture thumbprint mismatch'
  }
  if ($signature.Status -in @('HashMismatch', 'NotSigned')) {
    throw "unexpected fixture signature status: $($signature.Status)"
  }
  Write-Output "signed fixture verified (status: $($signature.Status))"

  $tampered = Join-Path $temp 'tampered.exe'
  Copy-Item $fixture $tampered
  $bytes = [IO.File]::ReadAllBytes($tampered)
  $bytes[256] = $bytes[256] -bxor 0xFF
  [IO.File]::WriteAllBytes($tampered, $bytes)
  $bad = Get-AuthenticodeSignature -FilePath $tampered
  if ($bad.Status -ne 'HashMismatch') {
    throw "tampered fixture signature status: $($bad.Status)"
  }
  Write-Output 'tampered fixture rejected (HashMismatch)'

  $env:MOTE_WINDOWS_PFX_PASSWORD = 'wrong-password'
  $threw = $false
  try {
    & $signScript -FilePath $fixture -AllowUntrusted -NoTimestamp
  } catch {
    $threw = $true
  }
  if (-not $threw) { throw 'signing with wrong PFX password should fail' }
  Write-Output 'wrong PFX password rejected'
  Write-Output 'SIGNING_WINDOWS_TEST_OK'
} finally {
  if ($cert) {
    Remove-Item -Path ("Cert:\CurrentUser\My\" + $cert.Thumbprint) -Force -ErrorAction SilentlyContinue
  }
  Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue
}
