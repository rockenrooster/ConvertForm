# Builds ConvertForm: the native libraries (vcpkg, first time or -Deps), ConvertForm.exe (also artifacts\ConvertForm.exe,
# the portable copy), ConvertForm-Setup.exe and its signed update manifest. Run from PowerShell 7.
#
#   .\build.ps1                       next build number (x.y.z.W+1)
#   .\build.ps1 -Version 0.2.0.0      that version
#   .\build.ps1 -NoIncrement          the version in VERSION as it is
#   .\build.ps1 -ExeOnly              ConvertForm.exe only (no installer)
#   .\build.ps1 -Deps                 (re)build the native libraries with vcpkg first
#   .\build.ps1 -SignOnly             sign artifacts\ConvertForm-Setup.exe's update manifest, nothing else
param(
    [string]$Version,
    [switch]$NoIncrement,
    [switch]$ExeOnly,
    [switch]$Deps,
    [switch]$SignOnly
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$root = $PSScriptRoot
$versionPath = Join-Path $root "VERSION"
$artifacts = Join-Path $root "artifacts"
$triplet = "x64-windows-static-release"
$installed = Join-Path $root "vcpkg_installed\$triplet"

function Run {
    & $args[0] @($args | Select-Object -Skip 1)
    if ($LASTEXITCODE -ne 0) { throw "$($args -join ' ') failed (exit code $LASTEXITCODE)" }
}

function Find-Vcpkg {
    foreach ($candidate in @($env:VCPKG_ROOT, (Join-Path (Split-Path $root -Parent) "vcpkg"), "C:\vcpkg")) {
        if ($candidate -and (Test-Path (Join-Path $candidate "vcpkg.exe"))) { return (Join-Path $candidate "vcpkg.exe") }
    }
    throw "vcpkg was not found: set VCPKG_ROOT."
}

function Write-SignedUpdateManifest([string]$Version, [string]$SetupPath, [string]$ManifestPath, [string]$SignaturePath) {
    $setup = Get-Item $SetupPath
    # Releases are tagged v<version>; the app accepts no other tag or asset name.
    $manifest = [ordered]@{
        schemaVersion = 1
        version = $Version
        tag = "v$Version"
        assetName = "ConvertForm-Setup.exe"
        downloadUrl = "https://github.com/rockenrooster/ConvertForm/releases/download/v$Version/ConvertForm-Setup.exe"
        sha256 = (Get-FileHash $SetupPath -Algorithm SHA256).Hash.ToLowerInvariant()
        sizeBytes = $setup.Length
        createdUtc = (Get-Date).ToUniversalTime().ToString("o")
    } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText($ManifestPath, $manifest, [Text.UTF8Encoding]::new($false))

    $key = $env:CONVERTFORM_UPDATE_SIGNING_PRIVATE_KEY_PEM
    $keyFile = Join-Path $root "keys\update-signing-private.pem"
    if ([string]::IsNullOrWhiteSpace($key) -and (Test-Path $keyFile)) { $key = Get-Content $keyFile -Raw }
    if ([string]::IsNullOrWhiteSpace($key)) {
        Remove-Item $ManifestPath, $SignaturePath -Force -ErrorAction SilentlyContinue
        if ($SignOnly) { throw "CONVERTFORM_UPDATE_SIGNING_PRIVATE_KEY_PEM (or keys\update-signing-private.pem) is required to sign." }
        Write-Warning "No signing key (keys\update-signing-private.pem): the signed update manifest was skipped."
        return
    }
    $rsa = [Security.Cryptography.RSA]::Create()
    try {
        $rsa.ImportFromPem($key)
        $signature = $rsa.SignData([IO.File]::ReadAllBytes($ManifestPath), [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
        [IO.File]::WriteAllBytes($SignaturePath, $signature)
    }
    finally { $rsa.Dispose() }

    # The key installed copies trust is the one compiled into the app: a manifest it would refuse is not published.
    $source = Get-Content (Join-Path $root "crates\cf-core\src\update\mod.rs") -Raw
    $match = [regex]::Match($source, 'PUBLIC_KEY_PEM: &str = "(-----BEGIN PUBLIC KEY-----[^"]+-----END PUBLIC KEY-----)"')
    if (!$match.Success) { throw "PUBLIC_KEY_PEM not found in crates\cf-core\src\update\mod.rs." }
    $public = [Security.Cryptography.RSA]::Create()
    try {
        $public.ImportFromPem($match.Groups[1].Value)
        $ok = $public.VerifyData([IO.File]::ReadAllBytes($ManifestPath), [IO.File]::ReadAllBytes($SignaturePath),
            [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    }
    finally { $public.Dispose() }
    if (!$ok) {
        Remove-Item $ManifestPath, $SignaturePath -Force -ErrorAction SilentlyContinue
        throw "The signing key is not the one the app trusts (crates\cf-core\src\update\mod.rs): installed copies would refuse this update."
    }
}

# ---------------------------------------------------------------------------------------------------------- version
$current = (Get-Content $versionPath -Raw).Trim()
if ($current -notmatch '^(\d+)\.(\d+)\.(\d+)\.(\d+)$') { throw "VERSION must be x.y.z.w" }
if ($Version) {
    if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') { throw "Version must be x.y.z.w" }
    $newVersion = $Version
}
elseif ($NoIncrement -or $ExeOnly -or $SignOnly) { $newVersion = $current }
else { $newVersion = "$($matches[1]).$($matches[2]).$($matches[3]).$([int]$matches[4] + 1)" }
[IO.File]::WriteAllText($versionPath, "$newVersion`n")

$setup = Join-Path $artifacts "ConvertForm-Setup.exe"
if ($SignOnly) {
    if (!(Test-Path $setup)) { throw "Build first: $setup is missing." }
    Write-SignedUpdateManifest -Version $newVersion -SetupPath $setup -ManifestPath "$setup.manifest.json" -SignaturePath "$setup.manifest.sig"
    Write-Host "Signed the update manifest for $newVersion" -ForegroundColor Green
    return
}

# ------------------------------------------------------------------------------------------------- native libraries
if ($Deps -or !(Test-Path (Join-Path $installed "share\ffmpeg\fftools-src\sources.txt"))) {
    $vcpkg = Find-Vcpkg
    # vcpkg's MSYS2 tools contain hard links: keep its downloads on a volume that has them (C:), whatever drive the
    # repository is on.
    if (!$env:VCPKG_DOWNLOADS) { $env:VCPKG_DOWNLOADS = Join-Path $env:LOCALAPPDATA "vcpkg\downloads" }
    # FFmpeg compiles with clang (in cl mode) when there is one: see vcpkg\ports\ffmpeg\portfile.cmake. The path stays
    # in a file the repository does not track.
    $clangFile = Join-Path $root "local-clang.txt"
    $clang = if ($env:CONVERTFORM_CLANG) { $env:CONVERTFORM_CLANG } else { (Get-Command clang.exe -ErrorAction SilentlyContinue).Source }
    if ($clang -and $env:CONVERTFORM_NO_CLANG -ne "1") { [IO.File]::WriteAllText($clangFile, $clang) } else { Remove-Item $clangFile -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Force $env:VCPKG_DOWNLOADS | Out-Null
    Push-Location $root
    # Build trees and packages inside the repository: the overlay triplet (vcpkg\triplets) trims this folder from
    # __FILE__, so the libraries carry no folder names of this PC.
    try {
        Run $vcpkg install --triplet $triplet "--x-install-root=$(Join-Path $root 'vcpkg_installed')" `
            "--x-buildtrees-root=$(Join-Path $root 'vcpkg_buildtrees')" "--x-packages-root=$(Join-Path $root 'vcpkg_packages')"
    }
    finally { Pop-Location }
}

# ------------------------------------------------------------------------------------------------------------ the exe
# From the repository root, where .cargo\config.toml (static C runtime) and rust-toolchain.toml are.
# Source paths the program keeps for panic messages are rewritten: no user folder of this PC goes out in the exe.
# (Added on the command line, merged with .cargo\config.toml's flags, so no path of this PC is in the repository.)
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
# The last matching mapping wins: the general one first.
$remaps = @(@($env:USERPROFILE, "~"), @($cargoHome, "cargo"), @($rustupHome, "rustup"), @($root, "ConvertForm")) |
    ForEach-Object { "'--remap-path-prefix=$($_[0])=$($_[1])'" }
$rustflags = "target.x86_64-pc-windows-msvc.rustflags=[$($remaps -join ', ')]"
Push-Location $root
try { Run cargo build --release --locked -p cf-app --config $rustflags }
finally { Pop-Location }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
$builtExe = Join-Path $targetDir "release\ConvertForm.exe"

# The exe must start on a clean Windows: no Visual C++ runtime DLLs.
$exeText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($builtExe))
if ($exeText -match '(?i)vcruntime\d+\.dll|msvcp\d+\.dll|api-ms-win-crt-') { throw "ConvertForm.exe links the C runtime dynamically; .cargo\config.toml was not applied." }
# Published as it is: it must not name this PC's user folder (a path kept for messages, a build tool's location).
foreach ($userPath in @($env:USERPROFILE, ($env:USERPROFILE -replace '\\', '/'))) {
    if ($exeText.IndexOf($userPath, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "ConvertForm.exe contains the path $($userPath)." }
}
$check = Start-Process $builtExe -ArgumentList "--self-check" -NoNewWindow -Wait -PassThru
if ($check.ExitCode -ne 0) { throw "ConvertForm.exe --self-check failed with exit code $($check.ExitCode)" }

New-Item -ItemType Directory -Force $artifacts | Out-Null
$portable = Join-Path $artifacts "ConvertForm.exe"
Copy-Item $builtExe $portable -Force
"$((Get-FileHash $portable -Algorithm SHA256).Hash.ToLowerInvariant())  ConvertForm.exe" | Set-Content "$portable.sha256"
$size = [math]::Round((Get-Item $portable).Length / 1MB, 1)
if ($ExeOnly) {
    Write-Host "Built ConvertForm.exe $newVersion ($size MB)" -ForegroundColor Green
    return
}

# ------------------------------------------------------------------------------------------------------ the installer
$manifest = "$setup.manifest.json"
$signature = "$setup.manifest.sig"
Remove-Item $setup, "$setup.sha256", $manifest, $signature -Force -ErrorAction SilentlyContinue
$iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
foreach ($candidate in (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"), (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")) {
    if (!$iscc -and (Test-Path $candidate)) { $iscc = $candidate }
}
if (!$iscc) {
    if ($env:GITHUB_ACTIONS -eq "true") { throw "Inno Setup 6 is required to build ConvertForm-Setup.exe." }
    Write-Warning "Inno Setup 6 not found; skipped ConvertForm-Setup.exe. The portable exe is $portable"
    return
}
Run $iscc /Q "/DAppVersion=$newVersion" "/DSourceExe=$builtExe" "/DOutputDir=$artifacts" (Join-Path $root "installer\ConvertForm.iss")
"$((Get-FileHash $setup -Algorithm SHA256).Hash.ToLowerInvariant())  ConvertForm-Setup.exe" | Set-Content "$setup.sha256"
Write-SignedUpdateManifest -Version $newVersion -SetupPath $setup -ManifestPath $manifest -SignaturePath $signature
Write-Host "Built $($newVersion): ConvertForm.exe $size MB, ConvertForm-Setup.exe $([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB" -ForegroundColor Green
