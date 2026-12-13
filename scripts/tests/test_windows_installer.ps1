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
    function Invoke-RestMethod($Uri) {
        ,@(@{ tag_name = 'host-v1.2.3'; draft = $false; prerelease = $false; assets = $fixtureAssets })
    }
    function Invoke-WebRequest([switch]$UseBasicParsing, $Uri, $OutFile) {
        if (($Uri -split '/')[-1] -notin $fixtureAssets.name) { throw "Unexpected download $Uri" }
        Copy-Item $payload $OutFile
    }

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
