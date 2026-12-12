# Makes ConvertForm's update-signing key pair, ONCE. The private key goes to keys\ (git-ignored) and into the GitHub
# environment secret CONVERTFORM_UPDATE_SIGNING_PRIVATE_KEY_PEM; the public key is compiled into the app
# (crates\cf-core\src\update\mod.rs). Installed copies trust only that public key: never replace the pair.
$ErrorActionPreference = "Stop"
$keys = Join-Path (Split-Path $PSScriptRoot -Parent) "keys"
$private = Join-Path $keys "update-signing-private.pem"
$public = Join-Path $keys "update-signing-public.pem"
if ((Test-Path $private) -or (Test-Path $public)) { throw "A signing key exists already in $keys. It must never be replaced." }
New-Item -ItemType Directory -Force $keys | Out-Null
$rsa = [Security.Cryptography.RSA]::Create(3072)
try {
    [IO.File]::WriteAllText($private, $rsa.ExportPkcs8PrivateKeyPem() + "`n")
    [IO.File]::WriteAllText($public, $rsa.ExportSubjectPublicKeyInfoPem() + "`n")
}
finally { $rsa.Dispose() }
Write-Host "Made $private and $public. Put the public key in crates\cf-core\src\update\mod.rs (PUBLIC_KEY_PEM)."
