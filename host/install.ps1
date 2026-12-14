param([ValidateSet('install', 'update')][string]$Action = 'install')

$ErrorActionPreference = 'Stop'
$arch = $env:PROCESSOR_ARCHITEW6432
if (!$arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
if ($env:OS -ne 'Windows_NT' -or $arch -ne 'AMD64') {
    throw 'The Windows Host installer requires Windows x64.'
}

$repo = 'agent-helper/meerkat'
for ($page = 1; ; $page++) {
    $releases = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases?per_page=100&page=$page"
    $release = $releases | Where-Object {
        !$_.draft -and !$_.prerelease -and $_.tag_name -cmatch '^host-v[0-9]+\.[0-9]+\.[0-9]+$'
    } | Select-Object -First 1
    if ($release) { break }
    if ($releases.Count -lt 100) { throw 'No stable Host release found.' }
}
$tag = $release.tag_name
$version = $tag.Substring(6)
if ($Action -eq 'install' -and (Test-Path (Join-Path $env:LOCALAPPDATA 'Meerkat\host\bin\meerkat-host.exe'))) {
    if ((Read-Host "Host already installed. Update to $tag? [y/N]") -notin 'y', 'yes') { return }
    $Action = 'update'
}

$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString()))
try {
    $releaseKey = 'MCowBQYDK2VwAyEAnzFPUU9s7FNauJilJ3qrkStyDZ/R/M8W9DTGw9iY50Y='
    $openssl = Join-Path $env:ProgramFiles 'Git\usr\bin\openssl.exe'
    if (!(Test-Path -LiteralPath $openssl)) {
        $openssl = (Get-Command openssl.exe -CommandType Application -ErrorAction Stop).Source
    }
    $base = "https://github.com/$repo/releases/download/$tag"
    $keyFile = Join-Path $work.FullName 'key.der'
    $manifestFile = Join-Path $work.FullName 'meerkat-host-manifest.json'
    [IO.File]::WriteAllBytes($keyFile, [Convert]::FromBase64String($releaseKey))
    Invoke-WebRequest -UseBasicParsing -Uri "$base/meerkat-host-manifest.json" -OutFile $manifestFile
    Invoke-WebRequest -UseBasicParsing -Uri "$base/meerkat-host-manifest.json.sig" -OutFile "$manifestFile.sig"
    & $openssl pkeyutl -verify -pubin -keyform DER -inkey $keyFile -rawin -in $manifestFile -sigfile "$manifestFile.sig"
    if ($LASTEXITCODE -ne 0) { throw 'Host manifest signature verification failed. OpenSSL 3 or newer is required.' }
    $manifest = Get-Content -LiteralPath $manifestFile -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($manifest.version -cne $version) { throw 'Signed Host manifest does not match the release.' }
    foreach ($program in 'meerkat-host', 'meerkat-hook') {
        $name = "$program-$version-x86_64-pc-windows-msvc.exe"
        $assets = @($release.assets | Where-Object { $_.name -ceq $name })
        if ($assets.Count -ne 1 -or $assets[0].digest -cnotmatch '^sha256:[0-9a-f]{64}$') {
            throw "Missing release asset or SHA-256 digest for $name."
        }
        $file = Join-Path $work.FullName "$program.exe"
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$name" -OutFile $file
        $entries = @($manifest.assets | Where-Object { $_.name -ceq $name })
        $entry = $entries[0]
        if ($entries.Count -ne 1 -or $entry.target -cne 'x86_64-pc-windows-msvc' -or
            $entry.role -cne $program.Substring(8) -or $entry.size -ne (Get-Item -LiteralPath $file).Length) {
            throw "Signed Host asset metadata mismatch for $name."
        }
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
        if ($hash -cne $entry.sha256 -or $hash -cne $assets[0].digest.Substring(7)) {
            throw "SHA-256 verification failed for $name."
        }
    }
    $cli = Join-Path $work.FullName 'meerkat-host.exe'
    if ($Action -eq 'update') {
        & $cli upgrade
    } else {
        & $cli install-service --auto-start on
        if ($LASTEXITCODE -eq 0) { & $cli start }
    }
    if ($LASTEXITCODE -ne 0) { throw "Host command failed with exit code $LASTEXITCODE." }
} finally {
    Remove-Item -LiteralPath $work.FullName -Recurse -Force
}
