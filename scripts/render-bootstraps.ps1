#Requires -Version 5.1
<#
.SYNOPSIS
Render the one-line installers (install.ps1, install.sh) of one release.
.DESCRIPTION
Fills deploy/bootstrap/install.ps1.tmpl and install.sh.tmpl with the tag, the
base URL and the SHA-256 of each archive of the release. Placeholders look
like @@NAME@@ and are exactly:
  @@TAG@@  @@BASE_URL@@  @@SHA256_WINDOWS@@  @@SHA256_LINUX@@
  @@SHA256_MACOS_X86_64@@  @@SHA256_MACOS_AARCH64@@
The render refuses what it cannot fill and says which: an unknown placeholder,
a stray @@, a tag that is not a stable vMAJOR.MINOR.PATCH, a missing archive.
Nothing is written then (the files are written only after both scripts
rendered). The base URL defaults to the GitHub release download URL of the
tag. -BaseUrl exists only for tests and CI (the end-to-end job serves the same
rendered scripts from a local server); release publishing never passes it.

The archives are named as in .github/workflows/release.yml:
ragflow-claude-mcp-<version>-<target>.zip or .tar.gz, where <version> is the
tag without its v. The release has four targets and no other: Windows x86-64,
Linux x86-64, macOS Apple silicon and macOS Intel.

Run after the archives are signed (the hash is of the final bytes) and before
SHA256SUMS is made, so the sums cover the scripts. Output files are UTF-8
without BOM and LF-only, whatever the line endings of the templates in the
working copy are: Git on Windows may check them out with CRLF, and a shell
script with CRLF does not run.

Ported from mmhmem (scripts/render-bootstraps.ps1 of that project, Apache-2.0)
for the spec .kiro/specs/agent-setup, task 6.2 (criteria 1.2, 1.3 and 1.4).
mmhmem takes its targets from its package-release-archives.ps1; this
repository has no such script, so the four targets of release.yml are here.

  scripts/render-bootstraps.ps1 -ReleaseTag v0.4.0 -ArchiveDirectory dist -OutputDirectory dist
#>
[CmdletBinding()]
param([string]$ReleaseTag,[string]$ArchiveDirectory,[string]$OutputDirectory,[string]$BaseUrl)

$script:BootstrapBinary='ragflow-claude-mcp'
$script:BootstrapRepository='https://github.com/norandom/ragflow-mcp/releases/download'
# Placeholder -> Key of Get-BootstrapTargets (null = not a hash).
$script:BootstrapPlaceholders=[ordered]@{
    'TAG'=$null;'BASE_URL'=$null
    'SHA256_WINDOWS'='windows';'SHA256_LINUX'='linux'
    'SHA256_MACOS_X86_64'='macos-x86_64';'SHA256_MACOS_AARCH64'='macos-aarch64'
}
# Key -> Target, extension and Entry (the name of the binary inside the archive, beside LICENSE,
# with no folder around them, as release.yml packs them): the matrix of release.yml and its Intel job.
$script:BootstrapTargets=[ordered]@{
    'windows'=@{Target='x86_64-pc-windows-msvc';Extension='zip';Entry=($script:BootstrapBinary+'.exe')}
    'linux'=@{Target='x86_64-unknown-linux-gnu';Extension='tar.gz';Entry=$script:BootstrapBinary}
    'macos-aarch64'=@{Target='aarch64-apple-darwin';Extension='tar.gz';Entry=$script:BootstrapBinary}
    'macos-x86_64'=@{Target='x86_64-apple-darwin';Extension='tar.gz';Entry=$script:BootstrapBinary}
}
$script:BootstrapTemplates=[ordered]@{'install.sh'='install.sh.tmpl';'install.ps1'='install.ps1.tmpl'}

function Assert-BootstrapTag([string]$Value) {
    if ($Value -cnotmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {throw "Refusing tag '$Value': the archives are named after a stable tag vMAJOR.MINOR.PATCH, never a pre-release, a branch or a checkout"}
}
# The archives of a release: Key, Target, Archive and Entry, named as release.yml names them.
function Get-BootstrapTargets([string]$ReleaseTag) {
    Assert-BootstrapTag $ReleaseTag
    $version=$ReleaseTag.Substring(1)   # the tag without its v
    return @($script:BootstrapTargets.Keys | ForEach-Object {
        $t=$script:BootstrapTargets[$_]
        [pscustomobject]@{Key=$_;Target=$t.Target;Archive="$script:BootstrapBinary-$version-$($t.Target).$($t.Extension)";Entry=$t.Entry}
    })
}

function Get-BootstrapTemplateDirectory {Join-Path (Split-Path -Parent $PSScriptRoot) 'deploy/bootstrap'}

function Expand-BootstrapTemplate([string]$Name,[string]$Text,[hashtable]$Values) {
    foreach ($m in [regex]::Matches($Text,'@@([^@\s]*)@@')) {
        if (-not $Values.ContainsKey($m.Groups[1].Value)) {throw "$Name has a placeholder the render cannot fill: $($m.Value)"}
    }
    foreach ($key in $Values.Keys) {$Text=$Text.Replace("@@$key@@",[string]$Values[$key])}
    $left=[regex]::Match($Text,'@@[^@\s]*@@|@@')
    if ($left.Success) {throw "$Name still contains a placeholder after rendering: $($left.Value)"}
    return $Text
}
# Returns the names of the written scripts (install.sh, install.ps1).
function Write-RenderedBootstraps([string]$ReleaseTag,[string]$ArchiveDirectory,[string]$OutputDirectory,[string]$BaseUrl) {
    $targets=Get-BootstrapTargets $ReleaseTag
    if (-not $BaseUrl) {$BaseUrl="$script:BootstrapRepository/$ReleaseTag"}
    # The value lands inside single-quoted script strings: allow only plain URL characters.
    if ($BaseUrl -cnotmatch '^https?://[A-Za-z0-9._~:/-]+[A-Za-z0-9_~-]$') {throw "Refusing base URL '$BaseUrl': only http and https, written with plain URL characters, are allowed"}
    $values=@{'TAG'=$ReleaseTag;'BASE_URL'=$BaseUrl}
    foreach ($name in $script:BootstrapPlaceholders.Keys) {
        $key=$script:BootstrapPlaceholders[$name]
        if (-not $key) {continue}
        $target=@($targets | Where-Object {$_.Key -ceq $key})[0]
        $path=Join-Path $ArchiveDirectory $target.Archive
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {throw "Cannot fill @@$name@@: the archive $($target.Archive) is missing from $ArchiveDirectory"}
        $hash=(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($hash -cnotmatch '^[0-9a-f]{64}$') {throw "Cannot fill @@$name@@: bad hash for $($target.Archive)"}
        $values[$name]=$hash
    }
    $templateDirectory=Get-BootstrapTemplateDirectory
    $rendered=[ordered]@{}
    foreach ($output in $script:BootstrapTemplates.Keys) {
        $templatePath=Join-Path $templateDirectory $script:BootstrapTemplates[$output]
        if (-not (Test-Path -LiteralPath $templatePath -PathType Leaf)) {throw "Missing template: $templatePath"}
        # LF whatever the working copy holds: Git on Windows checks the template out with CRLF.
        $text=[IO.File]::ReadAllText($templatePath).Replace("`r`n","`n")
        $rendered[$output]=Expand-BootstrapTemplate $output $text $values
    }
    # Write only after every script rendered, so a failure leaves no partial output.
    New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
    foreach ($output in $rendered.Keys) {
        [IO.File]::WriteAllText((Join-Path $OutputDirectory $output),$rendered[$output],(New-Object Text.UTF8Encoding($false)))
    }
    return ,[string[]]@($rendered.Keys)
}
if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference='Stop'
    if (-not $ReleaseTag -or -not $ArchiveDirectory -or -not $OutputDirectory) {throw 'ReleaseTag, ArchiveDirectory and OutputDirectory are required'}
    $names=Write-RenderedBootstraps $ReleaseTag $ArchiveDirectory $OutputDirectory $BaseUrl
    Write-Host "Rendered $($names -join ', ') into $OutputDirectory"
}
