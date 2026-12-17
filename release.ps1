# Publishes a release from this machine: builds and checks it (build.ps1: the exe, its self-check, the installer and
# the signed update manifest), moves CHANGELOG.md's "Unreleased" notes under the version, commits, tags v<version>,
# pushes, and creates the GitHub release with the installer, the portable exe and the update manifest.
#
#   .\release.ps1                         next build number (x.y.z.W+1)
#   .\release.ps1 -Version 0.2.0.0        that version
#   .\release.ps1 -AllowNew docs\x.md     files git does not know yet that go in on purpose; any other new file stops it
#   .\release.ps1 -CommitMessage "..."    the release commit's message (default "Release v<version>")
param(
    [ValidatePattern('^\d+\.\d+\.\d+\.\d+$')]
    [string]$Version,
    [string[]]$AllowNew = @(),
    [string]$CommitMessage
)

$ErrorActionPreference = "Stop"

function RunGit {
    & git @args
    if ($LASTEXITCODE -ne 0) { throw "git $($args -join ' ') failed" }
}

Push-Location $PSScriptRoot
try {
    $branch = (git branch --show-current).Trim()
    if (!$branch) { throw "Not on a branch." }
    if (!(git remote get-url origin 2>$null)) { throw "No git remote named origin." }
    # The repository is public, and a commit carries its author's name and email: only GitHub's private address and
    # the GitHub login go out.
    $email = git config user.email
    if ($email -notmatch '^\d+\+(?<login>[^@]+)@users\.noreply\.github\.com$') {
        throw "git user.email is not a users.noreply.github.com address. Set it for this repository: git config user.email <id>+<login>@users.noreply.github.com"
    }
    $login = $matches.login
    if ((git config user.name) -ne $login) { throw "git user.name is not the GitHub login. Set it for this repository: git config user.name $login" }

    # A file nobody meant to publish (a test picture, a settings copy, a key) must not go out unseen.
    $allowed = @($AllowNew | ForEach-Object { ($_ -replace '\\', '/') -replace '^\./', '' })
    $new = @(git ls-files --others --exclude-standard)
    $unasked = @($new | Where-Object { $_ -notin $allowed })
    if ($unasked) { throw "New files would be published: $($unasked -join ', '). Add them to .gitignore, delete them, or name them with -AllowNew." }
    # Nor an edit nobody committed: the release commit takes only what the release itself changes.
    $edited = @(git status --porcelain --untracked-files=no | ForEach-Object { $_.Substring(3) })
    if ($edited) { throw "Uncommitted changes would be published: $($edited -join ', '). Commit or stash them first." }

    if (!$Version) {
        $current = (Get-Content VERSION -Raw).Trim()
        if ($current -notmatch '^(\d+)\.(\d+)\.(\d+)\.(\d+)$') { throw "VERSION must be x.y.z.w" }
        $Version = "$($matches[1]).$($matches[2]).$($matches[3]).$([int]$matches[4] + 1)"
    }
    $tag = "v$Version"
    if (git tag --list $tag) { throw "Tag $tag exists already." }
    if (git ls-remote --tags origin "refs/tags/$tag") { throw "Remote tag $tag exists already." }

    # The tests CI runs, before anything is changed or tagged.
    cargo test --locked --workspace
    if ($LASTEXITCODE -ne 0) { throw "The tests failed: nothing was released." }

    # The notes: CHANGELOG.md's Unreleased section becomes this version's.
    $changelog = Get-Content CHANGELOG.md -Raw
    $section = [regex]::Match($changelog, "(?ms)^## Unreleased\s*\r?\n(.*?)(?=^## |\z)")
    if (!$section.Success -or !$section.Groups[1].Value.Trim()) { throw "CHANGELOG.md has no notes under '## Unreleased'." }
    $notes = $section.Groups[1].Value.Trim()
    # The heading is the version alone: installed copies read the notes of the versions after theirs from it.
    $changelog = $changelog.Remove($section.Index, $section.Length).Insert($section.Index, "## Unreleased`n`n## $Version`n`n$notes`n`n")
    [IO.File]::WriteAllText((Join-Path $PSScriptRoot "CHANGELOG.md"), $changelog, [Text.UTF8Encoding]::new($false))

    & .\build.ps1 -Version $Version
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "build.ps1 failed." }
    foreach ($file in "ConvertForm-Setup.exe", "ConvertForm-Setup.exe.sha256", "ConvertForm-Setup.exe.manifest.json", "ConvertForm-Setup.exe.manifest.sig", "ConvertForm.exe", "ConvertForm.exe.sha256") {
        if (!(Test-Path (Join-Path "artifacts" $file))) { throw "artifacts\$file is missing: nothing was released." }
    }

    RunGit add -A
    git diff --cached --quiet
    if ($LASTEXITCODE -eq 1) {
        $message = if ($CommitMessage) { $CommitMessage } else { "Release $tag" }
        RunGit commit -q -m $message
    }
    # Every commit about to go out, not only this one: one made with another git setup may carry a private address.
    $upstream = git rev-parse --abbrev-ref --symbolic-full-name '@{u}' 2>$null
    if ($LASTEXITCODE -ne 0) { $upstream = $null }
    $range = if ($upstream) { "$upstream..HEAD" } else { "HEAD" }
    $people = @(git log $range --format="%ae%n%ce%n%an%n%cn")
    if ($LASTEXITCODE -ne 0) { throw "git log $range failed: the commits to push could not be checked." }
    $private = @($people | Sort-Object -Unique | Where-Object { $_ -and $_ -ne $email -and $_ -ne $login })
    if ($private) { throw "Names or addresses other than $login and its noreply address are in the commits to push: $($private -join ', ')." }
    RunGit push -u origin $branch
    RunGit tag $tag
    RunGit push origin $tag

    $notesFile = Join-Path ([IO.Path]::GetTempPath()) "convertform-release-notes.md"
    $body = "$notes`n`n**Install:** download ConvertForm-Setup.exe and run it (no administrator rights needed); installed copies update themselves. **Portable:** ConvertForm.exe runs from anywhere."
    [IO.File]::WriteAllText($notesFile, $body, [Text.UTF8Encoding]::new($false))
    $assets = @("ConvertForm-Setup.exe", "ConvertForm-Setup.exe.sha256", "ConvertForm-Setup.exe.manifest.json", "ConvertForm-Setup.exe.manifest.sig", "ConvertForm.exe", "ConvertForm.exe.sha256") | ForEach-Object { Join-Path "artifacts" $_ }
    & gh release create $tag @assets --verify-tag --title "ConvertForm $Version" --notes-file $notesFile
    if ($LASTEXITCODE -ne 0) { throw "gh release create failed: the tag is pushed; create the release by hand or run gh again." }
    Remove-Item $notesFile -ErrorAction SilentlyContinue
    Write-Host "Released $tag." -ForegroundColor Green
}
finally {
    Pop-Location
}
