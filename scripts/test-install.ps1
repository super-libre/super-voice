# Tests which release install.ps1 picks, against made-up releases and with no
# network. The script runs from its text, as `irm | iex` and
# `[scriptblock]::Create` run it, and stops at its first download.
#
# Usage: powershell -NoProfile -File scripts\test-install.ps1
#        (or `just test-install-windows`)

$ErrorActionPreference = 'Stop'

$Script = [scriptblock]::Create((Get-Content -Raw (Join-Path $PSScriptRoot '..\install.ps1')))
$Installer = 'super-voice-install-x86_64-pc-windows-msvc.exe'
$Fallback = 'There is no stable release for Windows yet'
$Failures = 0

# The releases GitHub lists, and the URL the script went on to download.
$Releases = @()
$Downloaded = ''

# Both stand in for the cmdlets of the same name: a function comes first.
function Invoke-RestMethod { return $Releases }
function Invoke-WebRequest([switch]$UseBasicParsing, [string]$Uri, [string]$OutFile) {
    $script:Downloaded = $Uri
    throw 'the test ends here'
}

function New-Release([string]$Tag, [switch]$Windows) {
    $names = @('SHA256SUMS')
    if ($Windows) { $names += $Installer }
    [pscustomobject]@{
        tag_name = $Tag
        draft = $false
        prerelease = $Tag -like '*-*'
        assets = @($names | ForEach-Object {
            [pscustomobject]@{ name = $_; browser_download_url = "$Tag/$_" }
        })
    }
}

# Run install.ps1 with `$Arguments` over `$From`. `$Tag` is the release it must
# take, or empty when it must take none, and `$Says` is part of what it prints.
function Test-Install([string]$Name, $From, [string[]]$Arguments, [string]$Tag, [string]$Says, [string]$Never) {
    $script:Releases = $From
    $script:Downloaded = ''
    $output = (& $Script @Arguments 6>&1 | Out-String)
    $expected = if ($Tag) { "$Tag/$Installer" } else { '' }
    $wrong = @()
    if ($script:Downloaded -ne $expected) { $wrong += "took '$($script:Downloaded)', not '$expected'" }
    if ($Says -and -not $output.Contains($Says)) { $wrong += "does not say '$Says'" }
    if ($Never -and $output.Contains($Never)) { $wrong += "says '$Never'" }
    if ($wrong) {
        $script:Failures++
        Write-Host "  FAIL - ${Name}: $($wrong -join '; ')`n$output"
    } else {
        Write-Host "  ok   - $Name"
    }
}

# Where the script checks the processor, this may be PowerShell on another
# system.
$env:PROCESSOR_ARCHITECTURE = 'AMD64'

$onlyBeta = @((New-Release 'v0.4.0-beta.2' -Windows), (New-Release 'v0.4.0-beta.1' -Windows), (New-Release 'v0.3.0'))
$stable = @((New-Release 'v0.5.0-beta.1' -Windows), (New-Release 'v0.4.0' -Windows), (New-Release 'v0.3.0'))
$broken = @((New-Release 'v0.5.0-beta.1' -Windows), (New-Release 'v0.4.1'), (New-Release 'v0.4.0' -Windows))

Test-Install 'with no stable release for Windows, it takes the latest beta and says so' `
    $onlyBeta @() 'v0.4.0-beta.2' "$Fallback. Installing the latest beta, v0.4.0-beta.2."
Test-Install 'with a stable release for Windows, it takes that one' $stable @() 'v0.4.0' '' $Fallback
Test-Install 'a stable release that lost its Windows files is no reason for a beta' `
    $broken @() '' 'v0.4.1 ships no Windows installer' $Fallback
Test-Install '--stable never takes a beta' $onlyBeta @('--stable') '' 'v0.3.0 ships no Windows installer' $Fallback
Test-Install '--beta takes the latest beta' $stable @('--beta') 'v0.5.0-beta.1' '' $Fallback
Test-Install '--version takes the release it names' $onlyBeta @('--version=v0.4.0-beta.1') 'v0.4.0-beta.1' '' $Fallback
Test-Install '--version takes no other release' $onlyBeta @('--version=v0.3.0') '' 'v0.3.0 ships no Windows installer' $Fallback

if ($Failures) {
    Write-Host "$Failures failed"
    exit 1
}
Write-Host 'All passed'
