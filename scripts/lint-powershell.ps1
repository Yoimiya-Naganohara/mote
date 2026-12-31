$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
& (Join-Path $PSScriptRoot 'install-psscriptanalyzer.ps1')

$files = @(Get-ChildItem -Path (Join-Path $repo 'scripts'), (Join-Path $repo 'tests') -Filter '*.ps1' -Recurse -File)
$issues = @()
foreach ($file in $files) {
  $issues += @(Invoke-ScriptAnalyzer -Path $file.FullName -Severity Warning, Error)
}

if ($issues.Count -gt 0) {
  $issues | Format-Table RuleName, Severity, ScriptName, Line, Message -AutoSize | Out-String -Width 240 | Write-Output
  throw "PSScriptAnalyzer reported $($issues.Count) issue(s)"
}

Write-Output "POWERSHELL_LINT_OK ($($files.Count) scripts)"
