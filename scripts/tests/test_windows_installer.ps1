# Run in Windows PowerShell with local release fixtures and a dummy Host.
$ErrorActionPreference = 'Stop'
$installer = Join-Path $PSScriptRoot '../../host/install.ps1'
$fixture = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
$originalLocal = $env:LOCALAPPDATA
try {
    $env:LOCALAPPDATA = $fixture.FullName
    $env:MEERKAT_TEST_CALLS = Join-Path $fixture.FullName 'calls'
    $payload = Join-Path $fixture.FullName 'payload.exe'
    $source = Join-Path $fixture.FullName 'Program.cs'
    @'
using System;
using System.IO;
class Program {
    static int Main(string[] args) {
        if (!File.Exists(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "meerkat-hook.exe"))) return 1;
        File.AppendAllText(Environment.GetEnvironmentVariable("MEERKAT_TEST_CALLS"), String.Join(" ", args) + "\n");
        return 0;
    }
}
'@ | Set-Content $source
    $compiler = Join-Path ([Runtime.InteropServices.RuntimeEnvironment]::GetRuntimeDirectory()) 'csc.exe'
    & $compiler /nologo "/out:$payload" $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not build test Host.' }

    $digest = 'sha256:' + (Get-FileHash $payload).Hash.ToLowerInvariant()
    $fixtureAssets = foreach ($program in 'meerkat-host', 'meerkat-hook') {
        @{ name = "$program-1.2.3-x86_64-pc-windows-msvc.exe"; digest = $digest }
    }
    # Only the temporary installer trusts this disposable test key.
    $openssl = Join-Path $env:ProgramFiles 'Git\usr\bin\openssl.exe'
    $private = Join-Path $fixture.FullName 'test.pem'
    $public = Join-Path $fixture.FullName 'public.der'
    & $openssl genpkey -algorithm Ed25519 -out $private
    if ($LASTEXITCODE) { throw 'Could not generate fixture key.' }
    & $openssl pkey -in $private -pubout -outform DER -out $public
    if ($LASTEXITCODE) { throw 'Could not export fixture key.' }
    $testKey = [Convert]::ToBase64String([IO.File]::ReadAllBytes($public))
    $scriptText = Get-Content -LiteralPath $installer -Raw
    $installer = Join-Path $fixture.FullName 'install.ps1'
    ($scriptText -replace '(?m)^    \$releaseKey = .*', "    `$releaseKey = '$testKey'") | Set-Content $installer
    $signedAssets = foreach ($asset in $fixtureAssets) {
        @{ name = $asset.name; sha256 = $digest.Substring(7); target = 'x86_64-pc-windows-msvc'
           role = $asset.name.Substring(8, 4); size = (Get-Item $payload).Length }
    }
    $fixtureManifest = Join-Path $fixture.FullName 'fixture.json'
    @{ version = '1.2.3'; protocol_revision = 1; assets = $signedAssets } |
        ConvertTo-Json -Depth 5 | Set-Content -Encoding Ascii $fixtureManifest
    & $openssl pkeyutl -sign -inkey $private -rawin -in $fixtureManifest -out "$fixtureManifest.sig"
    if ($LASTEXITCODE) { throw 'Could not sign fixture.' }

    function Invoke-RestMethod($Uri) {
        ,@(@{ tag_name = 'host-v1.2.3'; draft = $false; prerelease = $false; assets = $fixtureAssets })
    }
    function Invoke-WebRequest([switch]$UseBasicParsing, $Uri, $OutFile) {
        if ($Uri.EndsWith('/meerkat-host-manifest.json')) { Copy-Item $fixtureManifest $OutFile; return }
        if ($Uri.EndsWith('/meerkat-host-manifest.json.sig')) { Copy-Item "$fixtureManifest.sig" $OutFile; return }
        if (($Uri -split '/')[-1] -notin $fixtureAssets.name) { throw "Unexpected download $Uri" }
        Copy-Item $payload $OutFile
    }

    $originalManifest = [IO.File]::ReadAllBytes($fixtureManifest)
    Add-Content -Encoding Ascii $fixtureManifest ' '
    try {
        & $installer update
        throw 'Accepted a tampered manifest.'
    } catch {
        if ($_.Exception.Message -notlike 'Host manifest signature verification failed.*') { throw }
    }
    if (Test-Path $env:MEERKAT_TEST_CALLS) { throw 'Ran the Host with an invalid signature.' }
    [IO.File]::WriteAllBytes($fixtureManifest, $originalManifest)

    & $installer
    & $installer update
    if ((Get-Content $env:MEERKAT_TEST_CALLS -Raw) -cne "install-service --auto-start on`nstart`nupgrade`n") {
        throw 'Unexpected Host commands.'
    }
    Remove-Item $env:MEERKAT_TEST_CALLS
    $fixtureAssets[1].digest = 'sha256:' + ('0' * 64)
    try {
        & $installer update
        throw 'Accepted a corrupted hook.'
    } catch {
        if ($_.Exception.Message -notlike 'SHA-256 verification failed for meerkat-hook-*') { throw }
    }
    if (Test-Path $env:MEERKAT_TEST_CALLS) { throw 'Ran the Host before verifying its hook.' }
} finally {
    $env:LOCALAPPDATA = $originalLocal
    Remove-Item Env:MEERKAT_TEST_CALLS -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $fixture.FullName -Recurse -Force
}
