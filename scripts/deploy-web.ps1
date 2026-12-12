# Publish the web build to the nginx host.
#
#   pwsh ./scripts/deploy-web.ps1                      # build, then upload
#   pwsh ./scripts/deploy-web.ps1 -SkipBuild           # upload the current ui/dist
#   pwsh ./scripts/deploy-web.ps1 -DryRun              # package only, no upload
#
# The target (host, account, site path) is NOT part of this repository. It comes from a
# `.deploy/target.env` file in the workspace root, from $env:OFDBOX_DEPLOY_TARGET, or from
# -Config <path>. See `.deploy/README.md` there.
#
# The remote account only needs write access to the site directory; provisioning that is a
# one-time root job (see deploy/provision.sh). Old hashed assets are kept for a week so a
# browser still holding the previous index.html keeps working.

param(
  [string]$Config = '',
  [string]$Server = '',
  [string]$User = '',
  [string]$RemoteDir = '',
  [switch]$SkipBuild,
  [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

# --- deployment target -------------------------------------------------------------------
$configPath = $Config
if (-not $configPath) { $configPath = $env:OFDBOX_DEPLOY_TARGET }
if (-not $configPath) { $configPath = Join-Path $repo '..\.deploy\target.env' }
if (-not (Test-Path $configPath)) {
  throw @"
no deployment target configured.
Create $([IO.Path]::GetFullPath($configPath)) with:

  OFDBOX_DEPLOY_HOST=<host>
  OFDBOX_DEPLOY_USER=<account>
  OFDBOX_DEPLOY_PATH=<absolute site directory>
  OFDBOX_DEPLOY_KEY=<path to the private key>
  OFDBOX_DEPLOY_PASSWORD (optional, bootstrap only, no key yet)
"@
}

$cfg = @{}
Get-Content $configPath | ForEach-Object {
  if ($_ -match '^\s*([A-Za-z0-9_]+)\s*=\s*(.*)$') { $cfg[$Matches[1]] = $Matches[2].Trim() }
}
if (-not $Server) { $Server = $cfg['OFDBOX_DEPLOY_HOST'] }
if (-not $User) { $User = $cfg['OFDBOX_DEPLOY_USER'] }
if (-not $RemoteDir) { $RemoteDir = $cfg['OFDBOX_DEPLOY_PATH'] }
if (-not $Server -or -not $User -or -not $RemoteDir) {
  throw "target.env at $configPath must define OFDBOX_DEPLOY_HOST, OFDBOX_DEPLOY_USER and OFDBOX_DEPLOY_PATH"
}

# Authentication: the key named by OFDBOX_DEPLOY_KEY, else the password in
# OFDBOX_DEPLOY_PASSWORD through SSH_ASKPASS (Windows OpenSSH has no sshpass), else the
# interactive prompt.
$sshArgs = @('-o', 'StrictHostKeyChecking=accept-new', '-o', 'LogLevel=ERROR')
$keyPath = $cfg['OFDBOX_DEPLOY_KEY']
if ($keyPath -and (Test-Path $keyPath)) {
  $sshArgs += @('-i', $keyPath, '-o', 'IdentitiesOnly=yes', '-o', 'PreferredAuthentications=publickey')
} elseif ($cfg['OFDBOX_DEPLOY_PASSWORD'] -and -not $env:SSH_ASKPASS) {
  $askpass = Join-Path $env:TEMP 'dsh-askpass\ask.cmd'
  New-Item -ItemType Directory -Force -Path (Split-Path $askpass) | Out-Null
  Set-Content -Path $askpass -Value "@echo $($cfg['OFDBOX_DEPLOY_PASSWORD'])" -Encoding ascii
  $env:SSH_ASKPASS = $askpass
  $env:SSH_ASKPASS_REQUIRE = 'force'
  $env:DISPLAY = 'localhost:0'
}

$dist = Join-Path $repo 'ui\dist'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$tgz = Join-Path $env:TEMP "ofdbox-web-$stamp.tgz"
$target = "${User}@${Server}"

# The script goes over as base64: piping text through ssh from PowerShell would add CRs,
# and a CRLF shell script fails on `set -euo pipefail`.
function Invoke-Remote([string]$command) {
  $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes(($command -replace "`r", "")))
  ssh @sshArgs $target "echo $b64 | base64 -d | bash"
  if ($LASTEXITCODE -ne 0) { throw "remote command failed (exit $LASTEXITCODE)" }
}

# --- build -------------------------------------------------------------------------------
if (-not $SkipBuild) {
  Write-Host '== build ==' -ForegroundColor Cyan
  Push-Location (Join-Path $repo 'ui')
  try { npm run build:web } finally { Pop-Location }
  if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}

$index = Join-Path $dist 'index.html'
$wasm = Get-ChildItem (Join-Path $dist 'assets') -Filter *.wasm | Select-Object -First 1
if (-not (Test-Path $index)) { throw "no build at $dist; run without -SkipBuild" }
if (-not $wasm -or $wasm.Length -lt 4MB) {
  throw "engine looks wrong ($([math]::Round($wasm.Length / 1MB, 2)) MB); expected ~5.4 MB with hayro"
}

$sum = (Get-FileHash $index -Algorithm SHA256).Hash.ToLower()
$size = (Get-ChildItem $dist -Recurse -File | Measure-Object Length -Sum).Sum
Write-Host ("== package == {0:N2} MB, index.html {1}" -f ($size / 1MB), $sum.Substring(0, 12)) -ForegroundColor Cyan

if (Test-Path $tgz) { Remove-Item $tgz }
tar -czf $tgz -C $dist .
if ($LASTEXITCODE -ne 0) { throw 'tar failed' }

if ($DryRun) {
  Write-Host "would upload $tgz ($([math]::Round((Get-Item $tgz).Length / 1MB, 2)) MB) to ${target}:$RemoteDir" -ForegroundColor Yellow
  return
}

Write-Host '== upload ==' -ForegroundColor Cyan
scp @sshArgs $tgz "${target}:/tmp/ofdbox-web-$stamp.tgz"
if ($LASTEXITCODE -ne 0) { throw 'scp failed' }

Write-Host '== unpack ==' -ForegroundColor Cyan
Invoke-Remote @"
set -euo pipefail
mkdir -p '$RemoteDir'
tar -xzf '/tmp/ofdbox-web-$stamp.tgz' -C '$RemoteDir'
rm -f '/tmp/ofdbox-web-$stamp.tgz'
# Hashed names are never overwritten; drop the ones no build references any more.
find '$RemoteDir/assets' -type f -mtime +7 -delete
echo 'unpacked'
"@

Write-Host '== verify ==' -ForegroundColor Cyan
$remoteSum = (ssh @sshArgs $target "sha256sum '$RemoteDir/index.html'" ) -split '\s+' | Select-Object -First 1
if ($remoteSum -ne $sum) { throw "index.html mismatch: local $sum remote $remoteSum" }
$urlPath = if ($RemoteDir -match '^/var/www/html(/.*)$') { $Matches[1] } else { $RemoteDir }
$urlPath = $urlPath.TrimEnd('/') + '/'
Write-Host "ok  http://${Server}${urlPath}" -ForegroundColor Green
