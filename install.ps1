# Super Voice Installation Bootstrap for Windows
#
# Documented entry point, in PowerShell:
#
#   irm https://raw.githubusercontent.com/super-libre/super-voice/main/install.ps1 | iex
#
# It takes the latest stable release, or the latest beta while no stable one
# is out for Windows. `iex` passes no flags on, so naming a channel or a
# version takes the longer form:
#
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/super-libre/super-voice/main/install.ps1))) --beta
#
# Windows' counterpart of install.sh. Like it on Linux, it is deliberately
# tiny: it resolves the requested release, downloads the release's
# `super-voice-install-x86_64-pc-windows-msvc.exe`, checks it against the
# release's SHA256SUMS, and runs it. All installer logic lives in that
# program, which checks the release's tarball the same way, then installs
# Super Voice for this user alone, with no admin rights:
#
#   - its programs in %LOCALAPPDATA%\Programs\super-voice, which goes on the
#     user's Path, so `voice` runs in any new terminal
#   - a Start menu shortcut to the app
#   - the task that starts the service when the user signs in, and again if
#     it stops
#   - an entry in Apps & features, whose Uninstall removes all of it
#
# Then this starts the app, and puts `voice` on this terminal's Path too.
#
# Flags consumed here:
#   --beta / --stable / --channel=<name>   Pick the release channel
#   --version=<tag>                        Pin a release tag
# Everything else is passed through to the installer.
#
# GITHUB_API_BASE points it, and the installer, at another GitHub API: an
# https one, or one on this machine (http://127.0.0.1:<port>), which is how a
# release built locally is installed before it is published. GITHUB_TOKEN, if
# set, lifts GitHub's rate limits, as in install.sh.

$ErrorActionPreference = 'Stop'

function Write-Info([string]$Message) { Write-Host "[INFO] $Message" -ForegroundColor Green }
function Write-Failure([string]$Message) { Write-Host "[ERROR] $Message" -ForegroundColor Red }

$Repo = 'super-libre/super-voice'
$Triple = 'x86_64-pc-windows-msvc'
$Installer = "super-voice-install-$Triple.exe"

# The GitHub API to ask: GITHUB_API_BASE when it is https, or http on this
# machine, as the installer accepts it; else GitHub's own.
function Get-ApiBase {
    $base = $env:GITHUB_API_BASE
    if (-not $base) { return 'https://api.github.com' }
    $base = $base.TrimEnd('/')
    if ($base -match '^https://' -or $base -match '^http://(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$') {
        return $base
    }
    Write-Failure "Ignoring GITHUB_API_BASE=${base}: it is neither https nor on this machine."
    return 'https://api.github.com'
}

# A tag's version, as a key that sorts in semver order: the release itself
# after its prereleases, numeric identifiers by value. $null for a tag that
# is not a version.
function Get-VersionKey([string]$Tag) {
    if ($Tag -notmatch '^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$') { return $null }
    $key = '{0:D10}.{1:D10}.{2:D10}' -f [long]$Matches[1], [long]$Matches[2], [long]$Matches[3]
    $pre = $Matches[4]
    if (-not $pre) { return "$key.1" }
    $key += '.0'
    foreach ($id in $pre.Split('.')) {
        if ($id -match '^\d+$') { $key += '.0{0:D10}' -f [long]$id } else { $key += ".1$id" }
    }
    return $key
}

# The release to install from GitHub's list: the pinned tag, or the highest
# version of the channel. A draft never; a prerelease on the beta channel
# only.
function Select-Release($Releases, [string]$Channel, [string]$Pin) {
    if ($Pin) { return $Releases | Where-Object { $_.tag_name -eq $Pin } | Select-Object -First 1 }
    $best = $null
    $bestKey = $null
    foreach ($release in $Releases) {
        if ($release.draft -or ($Channel -ne 'beta' -and $release.prerelease)) { continue }
        $key = Get-VersionKey $release.tag_name
        if (-not $key) { continue }
        # Ordinal: a culture's order may skip the dots.
        if (-not $bestKey -or [string]::CompareOrdinal($key, $bestKey) -gt 0) {
            $best = $release
            $bestKey = $key
        }
    }
    return $best
}

function Get-Asset($Release, [string]$Name) {
    $Release.assets | Where-Object { $_.name -eq $Name } | Select-Object -First 1
}

# Whether a stable release has a Windows installer yet.
function Test-StableForWindows($Releases) {
    foreach ($release in $Releases) {
        if ($release.draft -or $release.prerelease) { continue }
        if (Get-Asset $release $Installer) { return $true }
    }
    return $false
}

function Install-SuperVoice([string[]]$Arguments) {
    $channel = 'stable'
    $named = ''
    $version = ''
    $passthrough = @()
    foreach ($arg in $Arguments) {
        switch -Regex ($arg) {
            '^--beta$' { $channel = 'beta'; $named = 'beta' }
            '^--stable$' { $channel = 'stable'; $named = 'stable' }
            '^--channel=(.*)$' { $channel = $Matches[1]; $named = $Matches[1] }
            '^--version=(.*)$' { $version = $Matches[1] }
            default { $passthrough += $arg }
        }
    }
    if ($channel -notin 'stable', 'beta') {
        Write-Failure "Unknown channel '$channel': expected 'stable' or 'beta'."
        return 1
    }
    if (-not [Environment]::Is64BitOperatingSystem -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        Write-Failure "Super Voice's Windows release is for x86-64 only, not $env:PROCESSOR_ARCHITECTURE."
        return 1
    }

    $headers = @{ Accept = 'application/vnd.github+json' }
    if ($env:GITHUB_TOKEN) { $headers.Authorization = "Bearer $env:GITHUB_TOKEN" }
    $api = Get-ApiBase
    try {
        $releases = Invoke-RestMethod -UseBasicParsing -Headers $headers -Uri "$api/repos/$Repo/releases?per_page=100"
    } catch {
        Write-Failure "Could not list $Repo's releases: $($_.Exception.Message)"
        return 1
    }
    $release = Select-Release @($releases) $channel $version
    # Windows' first releases are betas. The installer is not passed `--beta`
    # for one taken here: it would save that the user asked for betas.
    if (-not $named -and -not $version -and -not (Test-StableForWindows @($releases))) {
        $beta = Select-Release @($releases) 'beta' ''
        if (Get-Asset $beta $Installer) {
            Write-Info "There is no stable release for Windows yet. Installing the latest beta, $($beta.tag_name)."
            $release = $beta
        }
    }
    if (-not $release) {
        if ($version) { Write-Failure "There is no release $version." }
        else { Write-Failure "Could not resolve a $channel release for $Repo." }
        return 1
    }
    $tag = $release.tag_name
    $installerAsset = Get-Asset $release $Installer
    $sumsAsset = Get-Asset $release 'SHA256SUMS'
    if (-not $installerAsset -or -not $sumsAsset) {
        Write-Failure "Release $tag ships no Windows installer. Drop --version= to take the latest $channel release."
        return 1
    }

    $temp = Join-Path ([IO.Path]::GetTempPath()) ('super-voice-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        $exe = Join-Path $temp $Installer
        try {
            Invoke-WebRequest -UseBasicParsing -Uri $installerAsset.browser_download_url -OutFile $exe
            $sums = (Invoke-WebRequest -UseBasicParsing -Uri $sumsAsset.browser_download_url).Content
        } catch {
            Write-Failure "Download failed: $($_.Exception.Message)"
            return 1
        }
        if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
        $line = $sums -split "`n" | ForEach-Object { $_.Trim() } |
            Where-Object { ($_ -split '\s+', 2)[1] -replace '^\*', '' -eq $Installer } |
            Select-Object -First 1
        if (-not $line) {
            Write-Failure "The release's SHA256SUMS does not list $Installer. Not running it."
            return 1
        }
        $expected = ($line -split '\s+', 2)[0]
        $actual = (Get-FileHash -Algorithm SHA256 -Path $exe).Hash
        if ($actual -ne $expected) {
            Write-Failure "$Installer does not match the release's SHA256SUMS. Not running it."
            return 1
        }
        # Signing is not decided yet. When the release's programs are signed,
        # the installer's signature is checked here too
        # (Get-AuthenticodeSignature), before it runs.

        Write-Info "Launching installer for $tag ($Triple)"
        $extra = @("--version=$tag")
        if ($channel -eq 'beta') { $extra += '--beta' }
        $env:SUPER_VOICE_INSTALL_CHANNEL = $named
        # To the screen: in the function's output it would be taken for its
        # result. The installer logs to stderr. When this script's output is
        # redirected, Windows PowerShell turns each of those lines into an
        # error, which 'Stop' would end the install on, so its exit code
        # alone says whether it failed.
        $ErrorActionPreference = 'Continue'
        try {
            & $exe @extra @passthrough | Out-Host
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = 'Stop'
        }
        Remove-Item Env:\SUPER_VOICE_INSTALL_CHANNEL -ErrorAction SilentlyContinue
        if ($code -ne 0) { return $code }
    } finally {
        Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue
    }

    $dir = Join-Path $env:LOCALAPPDATA 'Programs\super-voice'
    if (($env:Path -split ';') -notcontains $dir) { $env:Path = "$env:Path;$dir" }
    $app = Join-Path $dir 'super-voice-app.exe'
    $running = Get-Process -Name 'super-voice-app' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $app }
    if (-not $running -and (Test-Path $app)) { Start-Process -FilePath $app -WorkingDirectory $dir }
    Write-Info 'Super Voice is installed. Run `voice --help` to start, or open Super Voice from the Start menu.'
    return 0
}

$code = Install-SuperVoice $args
if ($code -ne 0) {
    # `irm | iex` runs in the user's own PowerShell, which exiting would
    # close: only a script run from its file exits.
    if ($MyInvocation.MyCommand.CommandType -eq 'ExternalScript') { exit $code }
    Write-Failure 'Super Voice was not installed.'
}
