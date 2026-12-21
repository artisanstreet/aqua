param([switch]$Smoke)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $root
$backend = "aqua-gpu-d3d11"
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "2" }
$logs = if ($env:AQUA_VALIDATE_LOGS) { $env:AQUA_VALIDATE_LOGS } else { Join-Path $env:TEMP "aqua-validate" }
if (Test-Path $logs) { Remove-Item -Recurse -Force $logs }
New-Item -ItemType Directory -Path $logs | Out-Null
$script:pass = 0; $script:fail = 0; $script:skip = 0; $script:last = "PASS"

function Report($name, $status, $detail = "") {
  Write-Output "[$status] $name $detail"
  $script:last = $status
  switch ($status) { "PASS" { $script:pass++ } "FAIL" { $script:fail++ } "SKIP" { $script:skip++ } }
}

function Invoke-Step($name, $log, [string[]]$command) {
  $ErrorActionPreference = "Continue"
  & $command[0] $command[1..($command.Length - 1)] *> $log
  $code = $LASTEXITCODE
  $text = Get-Content $log -Raw
  if ($code -eq 0) {
    $markers = [regex]::Matches($text, "SKIP-[A-Z0-9-]+") | ForEach-Object { $_.Value } | Sort-Object -Unique
    if ($markers) { Report $name "SKIP" "(environment missing: $($markers -join ' '); see $log)" }
    else { Report $name "PASS" }
  }
  elseif ($text -match "(?m)^error\[E\d+\]|error: could not compile") { Report $name "FAIL" "(does not compile; see $log)" }
  else { Report $name "FAIL" "(see $log)" }
}

$metadata = (& cargo metadata --no-deps --format-version 1) | ConvertFrom-Json
$packages = $metadata.packages | ForEach-Object { $_.name } | Sort-Object
$backendTests = ($metadata.packages | Where-Object { $_.name -eq $backend }).targets |
  Where-Object { $_.kind -contains "test" } | ForEach-Object { $_.name } | Sort-Object
if ($backendTests -notcontains "conformance") { throw "$backend has no conformance test target" }

Write-Output "== fmt =="
Invoke-Step "cargo fmt --check" (Join-Path $logs "fmt.log") @("cargo", "fmt", "--check")

Write-Output "== compile every test target =="
Invoke-Step "cargo test --workspace --no-run" (Join-Path $logs "compile.log") @("cargo", "test", "--workspace", "--no-run")

if ($script:last -ne "FAIL") {
  Write-Output "== $backend conformance against the reference rasterizer =="
  Invoke-Step "conformance $backend" (Join-Path $logs "conformance-$backend.log") @("cargo", "test", "-p", $backend, "--test", "conformance", "--", "--nocapture", "--test-threads=1")

  Write-Output "== package tests =="
  foreach ($package in $packages) {
    $log = Join-Path $logs "test-$package.log"
    if ($package -eq $backend) {
      $selection = @("--lib") + ($backendTests | Where-Object { $_ -ne "conformance" } | ForEach-Object { @("--test", $_) })
      Invoke-Step "cargo test -p $package" $log (@("cargo", "test", "-p", $package) + $selection + @("--", "--nocapture", "--test-threads=1"))
    }
    elseif ($package -like "aqua-gpu-*") {
      Invoke-Step "cargo test -p $package" $log @("cargo", "test", "-p", $package, "--", "--nocapture", "--test-threads=1")
    }
    else {
      Invoke-Step "cargo test -p $package" $log @("cargo", "test", "-p", $package, "--", "--nocapture")
    }
  }
}
else {
  Report "package tests and conformance" "FAIL" "(not run: the workspace does not compile; see $(Join-Path $logs 'compile.log'))"
}

Write-Output "== clippy =="
Invoke-Step "cargo clippy --workspace --all-targets" (Join-Path $logs "clippy.log") @("cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings")

if ($Smoke) {
  Write-Output "== showcase smoke =="
  $env:AQUA_SMOKE_FRAMES = "120"
  Invoke-Step "showcase smoke" (Join-Path $logs "smoke.log") @("cargo", "run", "-p", "aqua", "--example", "showcase")
  Remove-Item Env:AQUA_SMOKE_FRAMES
}

Write-Output ""
Write-Output "validate: $($script:pass) passed, $($script:fail) failed, $($script:skip) skipped (logs in $logs)"
if ($script:fail -ne 0) { exit 1 }
