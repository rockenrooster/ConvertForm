# Packs the native libraries vcpkg built (vcpkg_installed\x64-windows-static-release: headers, static libraries without
# their debug information, pkg-config files and the exported ffmpeg program sources) into one zip for CI, and pins it in
# vcpkg\native.lock. Run after `build.ps1 -Deps` whenever vcpkg.json, vcpkg-configuration.json, an overlay port or the
# triplet changes, then upload the zip as the asset of a release tagged native-<hash> (not a v... tag: installed copies
# never see it as an update):
#
#   pwsh tools\native-bundle.ps1
#   gh release create native-<hash> artifacts\native-x64-windows-static-release-<hash>.zip --prerelease --title "Native libraries <hash>" --notes "For CI."
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$triplet = "x64-windows-static-release"
$installed = Join-Path $root "vcpkg_installed\$triplet"
if (!(Test-Path (Join-Path $installed "share\ffmpeg\fftools-src\sources.txt"))) { throw "Build the native libraries first: .\build.ps1 -Deps" }

# The bundle is named after what produced it: the manifest, the registry baseline, the overlay ports and triplet.
$inputs = @("vcpkg.json", "vcpkg-configuration.json" | ForEach-Object { Join-Path $root $_ }) + @(Get-ChildItem (Join-Path $root "vcpkg\ports"), (Join-Path $root "vcpkg\triplets") -Recurse -File | Sort-Object FullName | ForEach-Object FullName)
$sha = [Security.Cryptography.SHA256]::Create()
$all = New-Object IO.MemoryStream
foreach ($file in $inputs) { $bytes = [IO.File]::ReadAllBytes($file); $all.Write($bytes, 0, $bytes.Length) }
$hash = (($sha.ComputeHash($all.ToArray()) | ForEach-Object { $_.ToString("x2") }) -join "").Substring(0, 12)

$stage = Join-Path ([IO.Path]::GetTempPath()) "convertform-native-$hash"
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
$dest = Join-Path $stage $triplet
New-Item -ItemType Directory -Force (Join-Path $dest "lib") | Out-Null
Copy-Item (Join-Path $installed "include") $dest -Recurse
Copy-Item (Join-Path $installed "lib\pkgconfig") (Join-Path $dest "lib") -Recurse
New-Item -ItemType Directory -Force (Join-Path $dest "share\ffmpeg") | Out-Null
Copy-Item (Join-Path $installed "share\ffmpeg\fftools-src") (Join-Path $dest "share\ffmpeg") -Recurse

# Static libraries and objects without debug sections (llvm-objcopy handles COFF archives); about a tenth of the
# size, and no build tool's location (clang's debug information names the compiler's path).
$objcopy = (Get-Command llvm-objcopy.exe -ErrorAction SilentlyContinue).Source
if (!$objcopy) { throw "llvm-objcopy.exe is needed on PATH (LLVM or llvm-mingw)." }
foreach ($lib in Get-ChildItem (Join-Path $installed "lib") -Filter *.lib) {
    & $objcopy --strip-debug $lib.FullName (Join-Path $dest "lib\$($lib.Name)")
    if ($LASTEXITCODE -ne 0) { throw "llvm-objcopy failed on $($lib.Name)" }
}
foreach ($object in Get-ChildItem (Join-Path $dest "share\ffmpeg\fftools-src") -Recurse -Filter *.o) {
    & $objcopy --strip-debug $object.FullName
    if ($LASTEXITCODE -ne 0) { throw "llvm-objcopy failed on $($object.Name)" }
}

# Published as it is: nothing in it may name this PC's user folder.
foreach ($file in Get-ChildItem $stage -Recurse -File) {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file.FullName))
    foreach ($userPath in @($env:USERPROFILE, ($env:USERPROFILE -replace '\\', '/'))) {
        if ($text.IndexOf($userPath, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$($file.Name) contains the path $($userPath); rebuild the native libraries (build.ps1 -Deps)." }
    }
}

$artifacts = Join-Path $root "artifacts"
New-Item -ItemType Directory -Force $artifacts | Out-Null
$zip = Join-Path $artifacts "native-$triplet-$hash.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $dest -DestinationPath $zip -CompressionLevel Optimal
Remove-Item $stage -Recurse -Force
$zipHash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
$lock = [ordered]@{
    url = "https://github.com/rockenrooster/ConvertForm/releases/download/native-$hash/native-$triplet-$hash.zip"
    sha256 = $zipHash
    inputs = $hash
}
($lock | ConvertTo-Json) + "`n" | Set-Content (Join-Path $root "vcpkg\native.lock") -NoNewline
Write-Host "Made $zip ($([math]::Round((Get-Item $zip).Length / 1MB, 1)) MB). Upload it as release native-$hash; vcpkg\native.lock points at it."
