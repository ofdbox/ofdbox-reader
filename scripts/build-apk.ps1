# Builds a signed Android APK for the reader.
#
#   scripts/build-apk.ps1 [-Target aarch64] [-DebugBuild] [-SkipUiBuild] [-TestBuild]
#
# Produces src-tauri/gen/android/app/build/outputs/apk/universal/<profile>/ and copies a
# signed copy to .dsh-build/apk-out/ofdbox-reader-<version>-<abi>.apk (or
# ofdbox-reader-test-<version>-<abi>.apk for a test identity).
#
# -DebugBuild uses the Android debug key and always uses the test identity, even when -TestBuild
# is omitted. -TestBuild sets OFDBOX_TEST_BUILD for Gradle, which switches the applicationId to
# com.ofdbox.reader.test and the launcher label to OFDBox Reader Test, so a test APK can be
# installed next to the release app.
#
# Requirements:
#   - JDK 17 in JAVA_HOME, Android SDK in ANDROID_HOME, NDK in ANDROID_NDK_HOME
#     (all three are registered as user environment variables on this machine);
#   - the wasm32/NDK targets and the wasm-bindgen CLI for the UI artifact;
#   - the Tauri CLI as `cargo-tauri`: the Android Gradle build invokes `cargo tauri`;
#   - node/npm when the UI bundle has to be built (not needed with -SkipUiBuild);
#   - a signing keystore; pass one with -Keystore, otherwise the script creates
#     .dsh-build/apk-out/ofdbox-reader.keystore on first use (development key only).
#
# Pass -SkipUiBuild when ui/dist is already built (for example from a CI artifact);
# the wasm engine package under ui/src/engine/pkg must exist for the UI build.

[CmdletBinding()]
param(
    [string]$Target = 'aarch64',
    # Not named -Debug: CmdletBinding already reserves that common parameter.
    [switch]$DebugBuild,
    [switch]$SkipUiBuild,
    # Test identity (package and app name) so it installs alongside the release app.
    [switch]$TestBuild,
    [string]$Keystore,
    [string]$KeystorePassword = 'ofdbox-dev',
    [string]$KeyAlias = 'ofdbox'
)

$ErrorActionPreference = 'Stop'
# Local debug builds are test installs: keep them under the test identity so they never
# collide with a release app signed with another key.
$testIdentity = [bool]$TestBuild -or [bool]$DebugBuild
$root = Split-Path $PSScriptRoot -Parent
$outDir = Join-Path $root '.dsh-build/apk-out'
# The signing key lives outside the repository: a keystore must never be committed.
$keyDir = Join-Path $env:USERPROFILE '.ofdbox'

function Resolve-Tool([string]$name, [string]$envVar, [string]$fallback) {
    $value = [Environment]::GetEnvironmentVariable($envVar)
    if ($value -and (Test-Path $value)) { return $value }
    if ($fallback -and (Test-Path $fallback)) { return $fallback }
    throw "$name not found: set $envVar or install it"
}

# Native tools write warnings to stderr, which Windows PowerShell 5.1 turns into terminating
# errors while ErrorActionPreference is Stop.
function Invoke-Native([string]$label, [scriptblock]$command) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $command
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($LASTEXITCODE -ne 0) { throw "$label failed (exit $LASTEXITCODE)" }
}

$jdk = Resolve-Tool 'JDK' 'JAVA_HOME' 'C:\Users\zjy11\AppData\Local\Programs\jdk17'
$sdk = Resolve-Tool 'Android SDK' 'ANDROID_HOME' 'C:\Users\zjy11\AppData\Local\Programs\android-sdk'
$ndk = Resolve-Tool 'Android NDK' 'ANDROID_NDK_HOME' (Get-ChildItem (Join-Path $sdk 'ndk') -Directory |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName)

$buildTools = Get-ChildItem (Join-Path $sdk 'build-tools') -Directory |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
$zipalign = Join-Path $buildTools 'zipalign.exe'
$apksigner = Join-Path $buildTools 'apksigner.bat'

$env:JAVA_HOME = $jdk
$env:ANDROID_HOME = $sdk
$env:ANDROID_SDK_ROOT = $sdk
$env:ANDROID_NDK_HOME = $ndk
$env:NDK_HOME = $ndk
$env:PATH = "$jdk\bin;" + $env:PATH
# The schannel revocation check fails on this network ("CRL offline"), which aborts crate
# downloads during the cross-compile.
$env:CARGO_HTTP_CHECK_REVOKE = 'false'

New-Item -ItemType Directory -Force -Path $outDir | Out-Null

if (-not $Keystore) { New-Item -ItemType Directory -Force -Path $keyDir | Out-Null; $Keystore = Join-Path $keyDir 'ofdbox-reader.keystore' }
if (-not (Test-Path $Keystore)) {
    Write-Host "creating a development keystore at $Keystore"
    & (Join-Path $jdk 'bin/keytool.exe') -genkeypair -keystore $Keystore `
        -storepass $KeystorePassword -keypass $KeystorePassword -alias $KeyAlias `
        -keyalg RSA -keysize 2048 -validity 10000 `
        -dname 'CN=OFDBox Reader, O=OFDBox, C=CN'
    if ($LASTEXITCODE -ne 0) { throw 'keytool failed' }
}

# The UI bundle is embedded by tauri-build, so build it first. Drop any packaged artifacts
# that may have been copied into dist: they would be embedded too and double the APK size.
if (-not $SkipUiBuild) {
    # npm is not on PATH everywhere (it lives in a per-user install on this machine).
    $npm = $null
    $foundNpm = Get-Command npm.cmd -ErrorAction SilentlyContinue
    if ($foundNpm) { $npm = $foundNpm.Source }
    if (-not $npm) {
        $candidate = Join-Path $env:LOCALAPPDATA 'Programs/node-v22/npm.cmd'
        if (Test-Path $candidate) { $npm = $candidate }
    }
    if (-not $npm) { throw 'npm not found: put node on PATH or install it under %LOCALAPPDATA%\Programs' }
    $nodeDir = Split-Path $npm -Parent
    $env:PATH = "$nodeDir;" + $env:PATH

    Write-Host 'building the UI bundle'
    Push-Location (Join-Path $root 'ui')
    try {
        Get-ChildItem dist -Filter '*.apk' -ErrorAction SilentlyContinue | Remove-Item -Force
        Get-ChildItem dist -Filter '*.zip' -ErrorAction SilentlyContinue | Remove-Item -Force
        Invoke-Native 'npm run build' { & $npm run build }
    } finally {
        Pop-Location
    }
}

$previousTestBuild = $env:OFDBOX_TEST_BUILD
if ($testIdentity) {
    $env:OFDBOX_TEST_BUILD = '1'
} else {
    Remove-Item Env:OFDBOX_TEST_BUILD -ErrorAction SilentlyContinue
}

$buildArgs = @('tauri', 'android', 'build', '--apk')
if ($DebugBuild) { $buildArgs += '--debug' }
$buildArgs += @('--ci', '--target', $Target)
Write-Host "building the APK for $Target"
try {
    Push-Location $root
    try {
        Invoke-Native 'tauri android build' { & cargo @buildArgs }
    } finally {
        Pop-Location
    }
} finally {
    if ($null -eq $previousTestBuild) {
        Remove-Item Env:OFDBOX_TEST_BUILD -ErrorAction SilentlyContinue
    } else {
        $env:OFDBOX_TEST_BUILD = $previousTestBuild
    }
}

$profile = if ($DebugBuild) { 'debug' } else { 'release' }
$version = (Select-String -Path (Join-Path $root 'src-tauri/tauri.conf.json') -Pattern '"version"\s*:\s*"([^"]+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$prefix = if ($testIdentity) { 'ofdbox-reader-test' } else { 'ofdbox-reader' }
$final = Join-Path $outDir "$prefix-$version-$Target.apk"
$apkRoot = Join-Path $root "src-tauri/gen/android/app/build/outputs/apk"
$unsigned = Get-ChildItem $apkRoot -Recurse -Filter "*universal-$profile-unsigned.apk" |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $unsigned) {
    # A debug build is already signed with the debug key.
    $signed = Get-ChildItem $apkRoot -Recurse -Filter "*universal-$profile*.apk" |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $signed) { throw "no APK found under $apkRoot" }
    Copy-Item -Force $signed.FullName $final
    Write-Host "APK is already signed: $($signed.FullName)"
    Write-Host "copied APK: $final"
    exit 0
}

$aligned = Join-Path ([IO.Path]::GetTempPath()) "ofdbox-reader-aligned-$PID.apk"

& $zipalign -p -f 4 $unsigned.FullName $aligned
if ($LASTEXITCODE -ne 0) { throw 'zipalign failed' }
& $apksigner sign --ks $Keystore --ks-pass "pass:$KeystorePassword" --key-pass "pass:$KeystorePassword" `
    --out $final $aligned
if ($LASTEXITCODE -ne 0) { throw 'apksigner sign failed' }
Remove-Item -Force $aligned -ErrorAction SilentlyContinue
$certificate = & $apksigner verify --print-certs $final 2>&1
$certificate | Select-Object -First 2 | ForEach-Object { Write-Host $_ }

$size = [math]::Round((Get-Item $final).Length / 1MB, 1)
Write-Host "signed APK: $final ($size MB)"

exit 0
