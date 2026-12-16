#Requires -Version 5.1
<#
.SYNOPSIS
Publish one release of ragflow-claude-mcp with signed assets, or add the Intel macOS archive to it.
.DESCRIPTION
For the spec .kiro/specs/agent-setup, task 6.1 (criteria 3.2, 3.3 and 11.6, component 10
of design.md). The steps of the owner are in RELEASE_SIGNING.md at the root. It runs
in the release environment of the repository, where the secret
RAGFLOW_MCP_RELEASE_SIGNING_KEY lives, and does what component 10 lists, in order:

  1. Read the secret, derive the public key and refuse a key that is not built into
     the binary (src/setup/release_keys.rs). Without the secret it fails before
     anything is read from GitHub and before any file changes.
  2. Refuse an archive whose program carries the marker of a build that trusts the
     throwaway key of the tests.
  3. Require a green run of the main CI ("Tests with Coverage") on the commit of the
     tag: the newest run for that commit decides. The end-to-end workflow
     (installer-e2e.yml) must be green as soon as it has a run for the commit; that
     workflow comes with a later task, so until it is on the default branch it is not
     required (see Assert-ReleaseEvidence).
  4. to 7. Sign each archive in place, render the two scripts, write and sign
     SHA256SUMS, verify every signature back: sign-release-assets.ps1 does it, on
     copies, so a failure changes nothing that was in the folder.
  8. Create the release with the notes of the entry of the version in CHANGELOG.md
     (-NotesFile, when the entry exists; GitHub generates them otherwise), or add the
     assets to the release that exists. The scripts and the archives go up first and
     SHA256SUMS and SHA256SUMS.sig last.

-SkipUpload does everything up to the upload and then lists the files with their sizes
and hashes: the rehearsal, and the proof that nothing was uploaded.

-AddIntelMac is the mode of the Intel macOS job of release.yml, which runs on demand
after the release: its folder holds the new archive beside the assets taken from the
published release. The published sums must be signed by the release key and every
published asset in the folder must match them (Assert-PublishedRelease); then the same
steps sign the new archive (the three signed ones are left as they are), render the
scripts again, now with the hash for Intel, make the sums and their signature again,
and upload everything with --clobber into the release that exists.

The private key is never a parameter and never printed: it comes from the environment,
see sign-release-assets.ps1. zipsign is the pinned 0.3.0 ($env:ZIPSIGN or PATH).
Rule of these scripts: they write only under the folder they are given and under the
temp folder of the user; every path handed to .NET is made absolute first, because
.NET resolves a relative path against the first directory of the process, not
against the location of PowerShell.

Adapted from mmhmem (scripts/publish-ci-release.ps1 of that project, Apache-2.0):
the order fail closed, evidence, then assets; Assert-CiReleaseTag; the green run that
is the newest for the commit. Differences: mmhmem publishes a draft from the artifacts
of the main CI and waits for a run that is still going; this script publishes at once
from the archives that release.yml built, and a run that is not completed is not green.
.PARAMETER Tag
The stable tag of the release (vMAJOR.MINOR.PATCH).
.PARAMETER RunId
Optional: the run of the main CI that is taken as the evidence instead of the newest
run for the commit.
.PARAMETER ArchiveDirectory
The folder with the archives (and, with -AddIntelMac, the published assets).
.PARAMETER DraftRevision
The commit of the tag, 40 hexadecimal characters: the commit the evidence is for.
.PARAMETER SkipUpload
Do everything but the upload, then list the files.
.PARAMETER AddIntelMac
Add the Intel macOS archive to the published release.
.PARAMETER KeysFile
The Rust source that lists the trusted public keys. Default: src/setup/release_keys.rs.
.PARAMETER NotesFile
The release notes: the entry of the version in CHANGELOG.md. Empty or missing means
that GitHub generates the notes.

  scripts/publish-release.ps1 -Tag v0.4.0 -ArchiveDirectory dist -DraftRevision <sha> -NotesFile notes.md -SkipUpload
#>
[CmdletBinding()]
param([string]$Tag,[string]$RunId,[string]$ArchiveDirectory,[string]$DraftRevision,[switch]$SkipUpload,[switch]$AddIntelMac,[string]$KeysFile,[string]$NotesFile)

# The functions of the signing, and through them those of render-bootstraps.ps1. A
# dot-sourced script binds its param block in this scope, so the shared names are
# passed through (the way publish-ci-release.ps1 of mmhmem does).
. (Join-Path $PSScriptRoot 'sign-release-assets.ps1') -Tag $Tag -ArchiveDirectory $ArchiveDirectory -KeysFile $KeysFile

$script:CiWorkflow='.github/workflows/tests.yml'
$script:CiName='Tests with Coverage'
# The end-to-end job comes with a later task of the spec.
$script:InstallerE2EWorkflow='.github/workflows/installer-e2e.yml'
$script:RunFields='databaseId,conclusion,status,workflowName,headSha,url'

function Invoke-Gh([string[]]$Arguments) {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {throw 'The GitHub CLI (gh) was not found. Nothing was changed.'}
    return (Invoke-Native 'gh' $Arguments)
}
# A gh call that must succeed: a non-zero exit is a refusal with the text of the tool.
function Invoke-GhChecked([string[]]$Arguments) {
    $result=Invoke-Gh $Arguments
    if ($result.Code -ne 0) {throw "GitHub CLI failed ($($result.Code)) on gh $($Arguments[0]) $($Arguments[1]): $($result.Text). Nothing was changed."}
    return $result.Text
}
# The objects of the JSON that gh printed; an empty list gives no object.
function Read-GhJson([string]$Text) {
    try {$parsed=ConvertFrom-Json -InputObject $Text -ErrorAction Stop} catch {throw "Could not read the answer of GitHub CLI: $Text. Nothing was changed."}
    return @($parsed | Where-Object {$null -ne $_})
}
# The runs of one workflow for one commit, newest first: the newest run decides, so an
# older green run cannot hide a newer red one. A run id does not fit an int.
function Get-WorkflowRuns([string]$Workflow,[string]$Revision,[switch]$AllowMissingWorkflow) {
    $result=Invoke-Gh @('run','list','--commit',$Revision,'--workflow',$Workflow,'--limit','100','--json',$script:RunFields)
    if ($result.Code -ne 0) {
        # A workflow that is not on the default branch yet: no run, not an error.
        if ($AllowMissingWorkflow -and $result.Text -cmatch 'HTTP 404') {return @()}
        throw "GitHub CLI failed ($($result.Code)) on gh run list: $($result.Text). Nothing was changed."
    }
    return @(Read-GhJson $result.Text | Where-Object {$_.headSha -ceq $Revision} | Sort-Object { [long]$_.databaseId } -Descending)
}
function Assert-GreenRun($Run,[string]$What) {
    if ($Run.status -cne 'completed') {throw "The newest run of $What for the release commit ($($Run.url)) is still $($Run.status), so the release is blocked. Nothing was changed."}
    if ($Run.conclusion -cne 'success') {throw "The newest run of $What for the release commit ($($Run.url)) ended with $($Run.conclusion), so the release is blocked. Nothing was changed."}
}
# Step 3 (criterion 11.6): the main CI must be green on the commit of the tag, and the
# end-to-end workflow as soon as it has a run for that commit. That workflow comes with
# a later task of the spec: until it is on the default branch, gh answers 404 and no
# run is not a failure here. From then on a missing run must refuse as well: drop
# -AllowMissingWorkflow when installer-e2e.yml is in place.
function Assert-ReleaseEvidence([string]$Revision,[string]$RequestedRun) {
    if ($RequestedRun) {
        if ($RequestedRun -cnotmatch '^[1-9][0-9]*$') {throw 'RunId must be the id of a workflow run. Nothing was changed.'}
        $ci=@(Read-GhJson (Invoke-GhChecked @('run','view',$RequestedRun,'--json',$script:RunFields)))[0]
        if ($ci.workflowName -cne $script:CiName) {throw "Run $RequestedRun is not a run of the main CI ($($script:CiName)). Nothing was changed."}
    } else {
        $runs=@(Get-WorkflowRuns $script:CiWorkflow $Revision)
        if (-not $runs.Count) {throw "The main CI ($($script:CiName)) has no run for commit $Revision, so the release is not proven. Nothing was changed."}
        $ci=$runs[0]
    }
    if ($ci.headSha -cne $Revision) {throw "Run $($ci.databaseId) of the main CI is for commit $($ci.headSha), not for $Revision. Nothing was changed."}
    Assert-GreenRun $ci 'the main CI'
    $e2e=@(Get-WorkflowRuns $script:InstallerE2EWorkflow $Revision -AllowMissingWorkflow)
    if ($e2e.Count) {Assert-GreenRun $e2e[0] 'the installer end-to-end workflow'}
}
# Step 2: every archive is unpacked and its program looked at.
function Assert-ArchivesAreReleasable($Archives,[string]$Root) {
    foreach ($archive in $Archives) {
        if ($archive.There) {Assert-ArchiveIsReleasable $archive (Join-Path $Root ('unpack-'+$archive.Key))}
    }
}
function Assert-MatchesPublished($Published,[string]$Name,[string]$Directory) {
    $path=Join-Path $Directory $Name
    if (-not $Published.ContainsKey($Name)) {throw "The published ${script:SumsName} has no line for $Name. Nothing was changed."}
    if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -cne $Published[$Name]) {throw "$Name differs from the published ${script:SumsName}, so nothing is added to that release. Nothing was changed."}
}
# The Intel macOS job adds its archive to a release that is published. The published
# sums must carry the signature of the release key and every published asset in the
# folder must match them, so nothing is added to a release that was changed; and every
# line of the published sums must have its file in the folder, so nothing is dropped.
function Assert-PublishedRelease([string]$Directory,$Archives,[string]$PublicKeyFile) {
    $Directory=Resolve-FullPath $Directory
    $sums=Join-Path $Directory $script:SumsName
    $signature=Join-Path $Directory $script:SumsSignatureName
    if (-not (Test-Path -LiteralPath $sums -PathType Leaf) -or -not (Test-Path -LiteralPath $signature -PathType Leaf)) {throw "The published ${script:SumsName} and ${script:SumsSignatureName} are missing from ${Directory}: take the assets of the release first. Nothing was changed."}
    if (-not (Test-ReleaseSumsSignature $sums $signature $PublicKeyFile)) {throw "The published ${script:SumsSignatureName} is not a signature of ${script:SumsName} by the release key, so nothing is added to that release. Nothing was changed."}
    $published=New-Object 'Collections.Generic.Dictionary[string,string]' ([StringComparer]::Ordinal)
    foreach ($line in (Read-ReleaseSums $sums)) {
        if ($published.ContainsKey($line.Name)) {throw "The published ${script:SumsName} lists $($line.Name) twice. Nothing was changed."}
        $published.Add($line.Name,$line.Hash)
    }
    foreach ($name in [string[]]@($published.Keys)) {
        if ($name -cnotin [string[]]@(@($Archives | ForEach-Object {$_.Name})+@('install.ps1','install.sh'))) {throw "The published ${script:SumsName} lists $name, which is not in $Directory, so it would be dropped. Nothing was changed."}
    }
    foreach ($archive in $Archives) {
        if ($archive.Key -cne $script:OptionalTarget) {Assert-MatchesPublished $published $archive.Name $Directory}
    }
    foreach ($name in 'install.ps1','install.sh') {Assert-MatchesPublished $published $name $Directory}
}
# Step 8: create the release with the notes of the version, or add to the one that
# exists. The scripts and the archives go up first and SHA256SUMS and SHA256SUMS.sig
# last. -Add uploads into the release that exists, with --clobber.
function Send-Release([string]$Tag,[string]$Directory,[string[]]$Assets,[string]$NotesFile,[bool]$Add) {
    $Directory=Resolve-FullPath $Directory
    $NotesFile=Resolve-FullPath $NotesFile
    $first=[string[]]@($Assets | Where-Object {$_ -cne $script:SumsName -and $_ -cne $script:SumsSignatureName} | ForEach-Object {Join-Path $Directory $_})
    $view=Invoke-Gh @('release','view',$Tag)
    if ($view.Code -eq 0) {$null=Invoke-GhUpload (@('release','upload',$Tag)+$first+@('--clobber'))}
    else {
        if ($Add) {throw "There is no release $Tag to add the Intel macOS archive to ($($view.Text)). Nothing was changed."}
        $create=[string[]]@('release','create',$Tag)+$first+@('--verify-tag','--title',$Tag)
        if ($NotesFile -and (Test-Path -LiteralPath $NotesFile -PathType Leaf) -and ([IO.File]::ReadAllText($NotesFile).Trim())) {$create+=@('--notes-file',$NotesFile)} else {$create+=@('--generate-notes')}
        $null=Invoke-GhUpload $create
    }
    $null=Invoke-GhUpload @('release','upload',$Tag,(Join-Path $Directory $script:SumsName),'--clobber')
    $null=Invoke-GhUpload @('release','upload',$Tag,(Join-Path $Directory $script:SumsSignatureName),'--clobber')
}
# An upload that fails leaves the signed assets in the folder: a new run uploads what
# is missing, so this is the one refusal that does not say that nothing changed.
function Invoke-GhUpload([string[]]$Arguments) {
    $result=Invoke-Gh $Arguments
    if ($result.Code -ne 0) {throw "GitHub CLI failed ($($result.Code)) on gh $($Arguments[0]) $($Arguments[1]): $($result.Text); the signed assets are still in the folder, and a new run uploads what is missing."}
    return $result.Text
}
# The files that would be uploaded, in the order of the upload.
function Write-AssetListing([string]$Directory,[string[]]$Assets) {
    foreach ($name in $Assets) {
        $path=Join-Path $Directory $name
        Write-Host ("{0}  {1} bytes  sha256 {2}" -f $name,(Get-Item -LiteralPath $path).Length,(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant())
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference='Stop'
    try {
        Assert-StableTag $Tag
        if (-not $ArchiveDirectory) {throw 'ArchiveDirectory is required. Nothing was changed.'}
        if ($DraftRevision -cnotmatch '^[0-9a-f]{40}$') {throw 'DraftRevision must be the commit of the tag, 40 hexadecimal characters. Nothing was changed.'}
        # Absolute from here on: nothing is written outside this folder and the temp folder.
        $ArchiveDirectory=Resolve-FullPath $ArchiveDirectory
        $NotesFile=Resolve-FullPath $NotesFile
        if (-not $KeysFile) {$KeysFile=$script:ReleaseKeysSource}
        $root=Join-Path ([IO.Path]::GetTempPath()) ('ragflow-publish-'+[guid]::NewGuid().ToString('N'))
        $signing=$null
        try {
            # 1. The key. Without the secret nothing is read from GitHub and nothing changes.
            $signing=Open-ReleaseSigning (Join-Path $root 'key') $KeysFile
            # 2. The archives and the programs in them.
            $archives=@(Get-ReleaseArchives $Tag $ArchiveDirectory -RequireIntelMac:$AddIntelMac)
            # The Intel job adds to a release that is published: that release is verified before
            # any archive of the folder is unpacked, so a changed asset gets its own sentence.
            if ($AddIntelMac) {Assert-PublishedRelease $ArchiveDirectory $archives $signing.PublicKeyFile}
            Assert-ArchivesAreReleasable $archives $root
            # 3. The evidence on GitHub.
            Assert-ReleaseEvidence $DraftRevision $RunId
            # 4. to 7. The signing, on copies; the folder changes only when all of it verified.
            $assets=@(Publish-SignedAssets $Tag $ArchiveDirectory $archives $signing)
        } finally {
            Close-ReleaseSigning $signing
            Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
        }
        # 8. The release. The key is gone before anything is uploaded.
        if ($SkipUpload) {
            Write-AssetListing $ArchiveDirectory $assets
            Write-Host "Dry run: nothing was uploaded to GitHub; the files above are ready in $ArchiveDirectory."
        } else {
            Send-Release $Tag $ArchiveDirectory $assets $NotesFile ([bool]$AddIntelMac)
            Write-Host "Published $Tag with $(($assets) -join ', ')"
        }
    } catch {
        [Console]::Error.WriteLine(($_.Exception.Message -replace '\s+',' '))
        exit 1
    }
}
