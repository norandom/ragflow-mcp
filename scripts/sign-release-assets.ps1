#Requires -Version 5.1
<#
.SYNOPSIS
Sign the assets of one release: the archives, SHA256SUMS and its signature.
.DESCRIPTION
For the spec .kiro/specs/agent-setup, task 6.1 (criteria 3.2 and 3.3, component 10 of
design.md). The steps of the owner are in RELEASE_SIGNING.md at the root.

-Tag names a stable release (vMAJOR.MINOR.PATCH) and -ArchiveDirectory the folder
with the archives that release.yml builds, ragflow-claude-mcp-<version>-<target>.zip
or .tar.gz, holding the program and LICENSE with no folder around them. Windows,
Linux and macOS arm64 must be there; the Intel macOS archive is there only when the
Intel job runs. Nothing else belongs in the folder but install.ps1, install.sh,
SHA256SUMS and SHA256SUMS.sig of an earlier run: anything else is refused.

The private key is never a parameter and never printed. The script reads the base64
text of the 64-byte key file that zipsign gen-key writes from the environment
variable RAGFLOW_MCP_RELEASE_SIGNING_KEY, the secret of the release environment on
GitHub (RELEASE_SIGNING.md, step 2). It decodes it into a temporary key file, derives
the public key with zipsign gen-key --extract and refuses a key whose public key is
not in -KeysFile (src/setup/release_keys.rs: the trusted keys as 0xNN bytes). That
list is empty today, so every key is refused until the owner adds the public key.

Then, in this order: refuse an archive whose program carries the marker of a build
that trusts the throwaway key of the tests; sign each archive in place with its file
name as the context; render install.ps1 and install.sh with the SHA-256 of the
signed archives; write SHA256SUMS (lower case, two spaces, the file name, sorted by
file name, LF, no BOM, covering every asset but itself and the signature); sign it as
SHA256SUMS.sig with the context SHA256SUMS; verify every signature back.

All of that happens on copies in a temporary folder. The folder gets the signed
files only after every signature verified, so a failure prints one sentence and
changes nothing that was there before.

Rule of these scripts: they write only under the folder they are given and under the
temp folder of the user ([IO.Path]::GetTempPath()). Every path handed to .NET is made
absolute first (Resolve-FullPath): .NET resolves a relative path against the first
directory of the process, not against the location of PowerShell.

zipsign is the pinned 0.3.0: the command is $env:ZIPSIGN, or zipsign on PATH.

Adapted from mmhmem (scripts/sign-release-assets.ps1 of that project, Apache-2.0):
Open-ReleaseSigning, Close-ReleaseSigning, Get-EmbeddedReleaseKeys, Invoke-Zipsign
and the two self-checks. Differences: there is no packaging script here, so the
archives are those of release.yml, and each one is unpacked to look for the marker;
the work is staged and copied back at the end; an archive that already verifies is
left as it is (zipsign signs a signed .tar.gz again by appending a second signature,
which changes the file); the bootstraps come from render-bootstraps.ps1 (task 6.2)
with one rule of its own, see Write-ReleaseBootstraps.

Direct use; the workflow runs publish-release.ps1, which uses these functions:
  scripts/sign-release-assets.ps1 -Tag v0.4.0 -ArchiveDirectory dist
.PARAMETER KeysFile
The Rust source that lists the trusted public keys. Default: src/setup/release_keys.rs.
#>
[CmdletBinding()]
param([string]$Tag,[string]$ArchiveDirectory,[string]$KeysFile)

$script:ZipsignVersion='0.3.0'
$script:SigningSecretVariable='RAGFLOW_MCP_RELEASE_SIGNING_KEY'
$script:RepositoryRoot=Split-Path -Parent $PSScriptRoot
$script:ReleaseKeysSource=Join-Path $script:RepositoryRoot 'src/setup/release_keys.rs'
$script:TemplateDirectory=Join-Path $script:RepositoryRoot 'deploy/bootstrap'
$script:SumsName='SHA256SUMS'
$script:SumsSignatureName='SHA256SUMS.sig'
# A build with the feature e2e-release-key trusts a throwaway key and carries this
# marker (src/setup/release_keys.rs, E2E_BUILD_MARKER); it must never be published.
$script:E2EBuildMarker='ragflow-mcp-e2e-release-key-build'
# The one archive a release may lack: the Intel job adds it after the release.
$script:OptionalTarget='macos-x86_64'
# The names of the targets, the entries of the archives and the templates: task 6.2.
# A dot-sourced script binds its param block in this scope, so the name both scripts
# have is passed through (the way publish-ci-release.ps1 of mmhmem does).
. (Join-Path $PSScriptRoot 'render-bootstraps.ps1') -ReleaseTag $Tag -ArchiveDirectory $ArchiveDirectory

# An absolute path for .NET: a relative one is taken from the location of PowerShell,
# never from the first directory of the process. An empty path stays empty.
function Resolve-FullPath([string]$Path) {
    if (-not $Path -or [IO.Path]::IsPathRooted($Path)) {return $Path}
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
}
function Get-ZipsignCommand {
    # The full path, never a bare name: a name is resolved again in a process this script
    # starts, and that process may have another PATH.
    $candidate=if ($env:ZIPSIGN) {$env:ZIPSIGN} else {'zipsign'}
    $command=Get-Command $candidate -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) {return $command.Source}
    return $candidate
}
# Runs a native command without letting a line on stderr become an error (Windows
# PowerShell makes it one under Stop). Returns Code and Text.
function Invoke-Native([string]$Command,[string[]]$Arguments) {
    $previous=$ErrorActionPreference
    $code=1
    try {
        $ErrorActionPreference='Continue';$global:LASTEXITCODE=1
        $output=& $Command @Arguments 2>&1
        $code=$LASTEXITCODE
    } finally {$ErrorActionPreference=$previous}
    return [pscustomobject]@{Code=$code;Text=(($output|ForEach-Object {$_.ToString()}) -join ' ')}
}
# Runs the pinned zipsign and returns what it printed; a non-zero exit is a refusal.
function Invoke-Zipsign([string[]]$Arguments) {
    if (-not (Get-Command (Get-ZipsignCommand) -ErrorAction SilentlyContinue)) {throw "zipsign was not found ($((Get-ZipsignCommand))); install it with: cargo install zipsign --version ""=$($script:ZipsignVersion)"" --locked. Nothing was changed."}
    $result=Invoke-Native (Get-ZipsignCommand) $Arguments
    if ($result.Code -ne 0) {throw "zipsign $($Arguments[0]) $($Arguments[1]) failed ($($result.Code)): $($result.Text). Nothing was changed."}
    return $result.Text
}
function Assert-ZipsignVersion {
    $version=(Invoke-Zipsign @('--version')).Trim()
    if ($version -cne "zipsign $($script:ZipsignVersion)") {throw "zipsign $($script:ZipsignVersion) is the pinned signing tool and this command printed '$version'. Nothing was changed."}
}
# The public keys built into the binary: the 0xNN bytes of RELEASE_PUBLIC_KEYS in
# release_keys.rs, as lowercase hex strings.
function Get-EmbeddedReleaseKeys([string]$Source=$script:ReleaseKeysSource) {
    $Source=Resolve-FullPath $Source
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {throw "Cannot read the release keys: $Source is missing. Nothing was changed."}
    # Comments go first: the module docs show the same declaration behind //!.
    $text=[regex]::Replace([IO.File]::ReadAllText($Source),'(?m)//.*$','')
    $block=[regex]::Match($text,'(?s)pub const RELEASE_PUBLIC_KEYS:\s*&\[\[u8;\s*32\]\]\s*=\s*&\[(.*?)\];')
    if (-not $block.Success) {throw "RELEASE_PUBLIC_KEYS was not found in $Source, so no signing key can be trusted. Nothing was changed."}
    $keys=@()
    foreach ($m in [regex]::Matches($block.Groups[1].Value,'\[([^\]]*)\]')) {
        $bytes=@([regex]::Matches($m.Groups[1].Value,'0x([0-9a-fA-F]{2})') | ForEach-Object {$_.Groups[1].Value.ToLowerInvariant()})
        if ($bytes.Count -ne 32) {throw "A key in RELEASE_PUBLIC_KEYS of $Source is not 32 bytes written as 0xNN values. Nothing was changed."}
        $keys+=($bytes -join '')
    }
    return $keys
}
# Fails closed unless the secret is the base64 text of a 64-byte key file, the pinned
# zipsign is installed and the public key of that file is built into the binary.
# Returns KeyFile, PublicKeyFile and PublicKeyHex; the files live in $Directory.
function Open-ReleaseSigning([string]$Directory,[string]$KeysFile=$script:ReleaseKeysSource) {
    $name=$script:SigningSecretVariable
    $KeysFile=Resolve-FullPath $KeysFile
    $Directory=Resolve-FullPath $Directory
    $secret=[Environment]::GetEnvironmentVariable($name)
    if (-not $secret -or -not $secret.Trim()) {throw "${name} is not set, so nothing can be signed: it is the secret of the release environment on GitHub (RELEASE_SIGNING.md, step 2). Nothing was changed."}
    $bytes=$null
    try {$bytes=[Convert]::FromBase64String($secret.Trim())} catch {$bytes=$null}
    if ($null -eq $bytes) {throw "${name} is not the base64 text of a key file. Nothing was changed."}
    if ($bytes.Length -ne 64) {throw "${name} must hold the base64 text of the 64-byte key file that zipsign gen-key writes. Nothing was changed."}
    $trusted=@(Get-EmbeddedReleaseKeys $KeysFile)
    if (-not $trusted.Count) {throw "$(Split-Path -Leaf $KeysFile) lists no release key, so no signing key can be trusted until the public key is added there (RELEASE_SIGNING.md, step 3). Nothing was changed."}
    Assert-ZipsignVersion
    New-Item -ItemType Directory -Path $Directory -Force | Out-Null
    $state=[pscustomobject]@{KeyFile=(Join-Path $Directory ('signing-'+[guid]::NewGuid().ToString('N')+'.key'));PublicKeyFile=(Join-Path $Directory ('signing-'+[guid]::NewGuid().ToString('N')+'.pub'));PublicKeyHex=''}
    try {
        [IO.File]::WriteAllBytes($state.KeyFile,$bytes)
        [Array]::Clear($bytes,0,$bytes.Length)
        if ([Environment]::OSVersion.Platform -ne 'Win32NT') {
            $null=& chmod 600 $state.KeyFile
            if ($LASTEXITCODE -ne 0) {throw 'The temporary key file could not be protected. Nothing was changed.'}
        }
        $null=Invoke-Zipsign @('gen-key','--extract',$state.KeyFile,$state.PublicKeyFile,'--force')
        $state.PublicKeyHex=((([IO.File]::ReadAllBytes($state.PublicKeyFile)) | ForEach-Object {$_.ToString('x2')}) -join '')
        if ($state.PublicKeyHex.Length -ne 64) {throw 'zipsign did not derive a 32-byte public key from the key file. Nothing was changed.'}
        if ($state.PublicKeyHex -cnotin $trusted) {throw "The signing key is not one of the release keys built into the binary ($KeysFile), so the programs in use would refuse this release. Nothing was changed."}
    } catch {Close-ReleaseSigning $state;throw}
    return $state
}
# Overwrites the key file with zeros and removes both files of the state.
function Close-ReleaseSigning($State) {
    if (-not $State) {return}
    foreach ($path in @($State.KeyFile,$State.PublicKeyFile)) {
        if ($path -and (Test-Path -LiteralPath $path)) {
            try {[IO.File]::WriteAllBytes($path,(New-Object byte[] 64))} catch {}
            Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
        }
    }
}
function Get-ArchiveKind([string]$Path) {
    if ($Path -like '*.zip') {return 'zip'}
    if ($Path -like '*.tar.gz') {return 'tar'}
    throw "Not a release archive: $Path. Nothing was changed."
}
# True when the archive verifies with the public key under its context.
function Test-ReleaseArchiveSignature([string]$Archive,[string]$PublicKeyFile,[string]$ContextName) {
    if (-not $ContextName) {$ContextName=Split-Path -Leaf $Archive}
    if (-not (Test-Path -LiteralPath $Archive -PathType Leaf)) {return $false}
    $result=Invoke-Native (Get-ZipsignCommand) @('verify',(Get-ArchiveKind $Archive),'--quiet','--context',$ContextName,$Archive,$PublicKeyFile)
    return ($result.Code -eq 0)
}
# True when the signature is a valid detached signature of the sums under the context.
function Test-ReleaseSumsSignature([string]$Sums,[string]$Signature,[string]$PublicKeyFile) {
    if (-not (Test-Path -LiteralPath $Signature -PathType Leaf)) {return $false}
    $result=Invoke-Native (Get-ZipsignCommand) @('verify','separate','--quiet','--context',$script:SumsName,$Sums,$Signature,$PublicKeyFile)
    return ($result.Code -eq 0)
}
# Only a stable tag names a release (criterion 3.1).
function Assert-StableTag([string]$Value) {
    if ($Value -cnotmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {throw "Only a stable tag vMAJOR.MINOR.PATCH can be published; '$Value' is not one. Nothing was changed."}
}
# The archives of the release in $Directory, in the order of the targets of task 6.2:
# Windows, Linux, macOS arm64 (required) and Intel macOS (on demand, so -RequireIntelMac
# decides). Anything else in the folder but the assets of an earlier run is refused, so
# only what is understood gets signed.
function Get-ReleaseArchives([string]$Tag,[string]$Directory,[switch]$RequireIntelMac) {
    Assert-StableTag $Tag
    $Directory=Resolve-FullPath $Directory
    if (-not (Test-Path -LiteralPath $Directory -PathType Container)) {throw "The archive folder $Directory does not exist. Nothing was changed."}
    $targets=@(Get-BootstrapTargets $Tag)
    $known=[string[]]@($targets | ForEach-Object {$_.Archive})+@('install.ps1','install.sh',$script:SumsName,$script:SumsSignatureName)
    foreach ($entry in @(Get-ChildItem -LiteralPath $Directory -Force)) {
        if ($entry.PSIsContainer -or $entry.Name -cnotin $known) {throw "Unexpected in the archive folder: $($entry.Name); only the archives of $Tag and the assets of the release belong there. Nothing was changed."}
    }
    $archives=@()
    foreach ($target in $targets) {
        $path=Join-Path $Directory $target.Archive
        $there=Test-Path -LiteralPath $path -PathType Leaf
        if (-not $there -and ($RequireIntelMac -or $target.Key -cne $script:OptionalTarget)) {throw "The archive $($target.Archive) is missing from $Directory. Nothing was changed."}
        $archives+=[pscustomobject]@{Key=$target.Key;Name=$target.Archive;Path=$path;Entry=$target.Entry;Kind=(Get-ArchiveKind $path);There=$there}
    }
    return $archives
}
# Unpacks one archive into a temporary folder and refuses a program with the marker of
# an end-to-end build (criterion 11.5); the archive must hold its program beside
# LICENSE, as release.yml packs it.
function Assert-ArchiveIsReleasable($Archive,[string]$UnpackDirectory) {
    $name=$Archive.Name
    if (Test-Path -LiteralPath $UnpackDirectory) {Remove-Item -LiteralPath $UnpackDirectory -Recurse -Force}
    New-Item -ItemType Directory -Path $UnpackDirectory | Out-Null
    if ($Archive.Kind -ceq 'zip') {
        try {Expand-Archive -LiteralPath $Archive.Path -DestinationPath $UnpackDirectory}
        # The reason of the system is dropped on purpose: one plain sentence is enough.
        catch {throw "Cannot unpack ${name}: the archive is damaged. Nothing was changed."}
    }
    else {
        $result=Invoke-Native 'tar' @('-xzf',$Archive.Path,'-C',$UnpackDirectory)
        if ($result.Code -ne 0) {throw "Cannot unpack ${name}: tar failed ($($result.Code)). Nothing was changed."}
    }
    if (-not (Test-Path -LiteralPath (Join-Path $UnpackDirectory $Archive.Entry) -PathType Leaf)) {throw "The archive $name does not hold the program $($Archive.Entry) beside LICENSE, as release.yml packs it. Nothing was changed."}
    $latin1=[Text.Encoding]::GetEncoding(28591)
    foreach ($file in Get-ChildItem -LiteralPath $UnpackDirectory -File -Recurse) {
        if ($latin1.GetString([IO.File]::ReadAllBytes($file.FullName)).IndexOf($script:E2EBuildMarker,[StringComparison]::Ordinal) -ge 0) {throw "Refusing to publish ${name}: its program is an end-to-end build that trusts a throwaway release key. Nothing was changed."}
    }
    Remove-Item -LiteralPath $UnpackDirectory -Recurse -Force
}
# install.ps1 and install.sh with the SHA-256 of the SIGNED archives of $Directory.
# Adapted from Write-RenderedBootstraps (render-bootstraps.ps1, task 6.2): the same
# placeholders, templates and LF-only output without BOM. One difference: the Intel
# macOS archive comes from a job that runs after the release, so a release without it
# renders install.sh with an empty hash for Intel, and an Intel Mac is then refused at
# the download; that job renders the scripts again. The other three are required, as
# in render-bootstraps.ps1. Returns the names written, in the order of the templates.
function Write-ReleaseBootstraps([string]$Tag,[string]$Directory,[string]$OutputDirectory) {
    $targets=@(Get-BootstrapTargets $Tag)
    $values=@{'TAG'=$Tag;'BASE_URL'="$script:BootstrapRepository/$Tag"}
    foreach ($name in $script:BootstrapPlaceholders.Keys) {
        $key=$script:BootstrapPlaceholders[$name]
        if (-not $key) {continue}
        $target=@($targets | Where-Object {$_.Key -ceq $key})[0]
        $path=Join-Path $Directory $target.Archive
        if (Test-Path -LiteralPath $path -PathType Leaf) {$values[$name]=(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()}
        elseif ($key -cne $script:OptionalTarget) {throw "Cannot fill @@$name@@: the archive $($target.Archive) is missing from $Directory. Nothing was changed."}
        else {$values[$name]=''}
    }
    $rendered=[ordered]@{}
    # In the order of the design: install.ps1, then install.sh, whatever the order of the
    # table of render-bootstraps.ps1. That is the order of the listing and of the upload.
    foreach ($output in @('install.ps1','install.sh')) {
        $templatePath=Join-Path $script:TemplateDirectory $script:BootstrapTemplates[$output]
        if (-not (Test-Path -LiteralPath $templatePath -PathType Leaf)) {throw "Missing template: $templatePath. Nothing was changed."}
        # LF whatever the working copy holds: Git on Windows checks the template out with CRLF.
        $text=[IO.File]::ReadAllText($templatePath).Replace("`r`n","`n")
        $rendered[$output]=Expand-BootstrapTemplate $output $text $values
    }
    New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
    foreach ($output in $rendered.Keys) {[IO.File]::WriteAllText((Join-Path $OutputDirectory $output),$rendered[$output],(New-Object Text.UTF8Encoding($false)))}
    return [string[]]@($rendered.Keys)
}
# SHA256SUMS over $Names: lower case, two spaces, the file name, sorted by file name,
# LF, no BOM, a final newline. Returns its path.
function Write-ReleaseSums([string]$Directory,[string[]]$Names) {
    # A copy: PowerShell hands this function the caller's own array, and the order of the
    # upload is the order the caller built.
    $sorted=[string[]]$Names.Clone()
    [Array]::Sort($sorted,[StringComparer]::Ordinal)
    if (-not $sorted.Count) {throw "There is no asset to hash. Nothing was changed."}
    $lines=foreach ($name in $sorted) {
        if ($name -cmatch '[\\/\s]' -or $name -ceq $script:SumsName -or $name -ceq $script:SumsSignatureName) {throw "Invalid asset name: $name. Nothing was changed."}
        if (-not (Test-Path -LiteralPath (Join-Path $Directory $name) -PathType Leaf)) {throw "Missing asset: $name. Nothing was changed."}
        (Get-FileHash -LiteralPath (Join-Path $Directory $name) -Algorithm SHA256).Hash.ToLowerInvariant()+'  '+$name
    }
    $path=Join-Path $Directory $script:SumsName
    [IO.File]::WriteAllText($path,(($lines -join "`n")+"`n"),(New-Object Text.UTF8Encoding($false)))
    return $path
}
# The lines of a SHA256SUMS, as Hash and Name; anything else in the file is refused.
function Read-ReleaseSums([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {throw "${script:SumsName} is missing. Nothing was changed."}
    $lines=@()
    foreach ($line in ([IO.File]::ReadAllText($Path) -split "`n")) {
        if ($line -ceq '') {continue}
        if ($line -cmatch '^([0-9a-f]{64})  (\S+)$') {$lines+=[pscustomobject]@{Hash=$Matches[1];Name=$Matches[2]}}
        else {throw "A line of ${script:SumsName} is not a checksum line: $line. Nothing was changed."}
    }
    return $lines
}
# The detached signature of the sums, with SHA256SUMS as its context.
function Write-ReleaseSumsSignature([string]$Directory,$Signing) {
    $sums=Join-Path $Directory $script:SumsName
    $signature=Join-Path $Directory $script:SumsSignatureName
    if (-not (Test-Path -LiteralPath $sums -PathType Leaf)) {throw "${script:SumsName} must exist before it is signed. Nothing was changed."}
    $null=Invoke-Zipsign @('sign','separate','--context',$script:SumsName,'--force','--output',$signature,$sums,$Signing.KeyFile)
    if (-not (Test-ReleaseSumsSignature $sums $signature $Signing.PublicKeyFile)) {throw "The signature of ${script:SumsName} does not verify with the release key. Nothing was changed."}
    return $signature
}
# Step 7: every signature verified back, and every line of the sums hashed again.
function Assert-SignedAssets([string]$Directory,$Archives,$Signing) {
    foreach ($archive in $Archives) {
        $path=Join-Path $Directory $archive.Name
        if ((Test-Path -LiteralPath $path -PathType Leaf) -and -not (Test-ReleaseArchiveSignature $path $Signing.PublicKeyFile $archive.Name)) {throw "The signature of $($archive.Name) does not verify with the release key. Nothing was changed."}
    }
    $sums=Join-Path $Directory $script:SumsName
    if (-not (Test-ReleaseSumsSignature $sums (Join-Path $Directory $script:SumsSignatureName) $Signing.PublicKeyFile)) {throw "The signature of ${script:SumsName} does not verify with the release key. Nothing was changed."}
    foreach ($line in (Read-ReleaseSums $sums)) {
        $path=Join-Path $Directory $line.Name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -cne $line.Hash) {throw "$($line.Name) does not match its line in ${script:SumsName}. Nothing was changed."}
    }
}
# Steps 4 to 7 of component 10, on copies in a temporary folder; the folder gets the
# signed files only after every signature verified (step 7). An archive that verifies
# already is left as it is. Returns the assets in the order of the upload: the two
# scripts, the archives, SHA256SUMS, SHA256SUMS.sig.
function Publish-SignedAssets([string]$Tag,[string]$ArchiveDirectory,$Archives,$Signing) {
    $ArchiveDirectory=Resolve-FullPath $ArchiveDirectory
    $root=Join-Path ([IO.Path]::GetTempPath()) ('ragflow-sign-'+[guid]::NewGuid().ToString('N'))
    $stage=Join-Path $root 'stage'
    New-Item -ItemType Directory -Path $stage -Force | Out-Null
    try {
        foreach ($archive in $Archives) {
            if ($archive.There) {Copy-Item -LiteralPath $archive.Path -Destination (Join-Path $stage $archive.Name)}
        }
        foreach ($archive in $Archives) {
            $staged=Join-Path $stage $archive.Name
            if (-not $archive.There) {continue}
            if (Test-ReleaseArchiveSignature $staged $Signing.PublicKeyFile $archive.Name) {continue}
            $null=Invoke-Zipsign @('sign',$archive.Kind,$staged,$Signing.KeyFile,'--context',$archive.Name,'--force')
            if (-not (Test-ReleaseArchiveSignature $staged $Signing.PublicKeyFile $archive.Name)) {throw "The signature of $($archive.Name) does not verify with the release key. Nothing was changed."}
        }
        $bootstraps=@(Write-ReleaseBootstraps $Tag $stage $stage)
        $names=[string[]]@(@($bootstraps)+@($Archives | Where-Object {$_.There} | ForEach-Object {$_.Name}))
        $null=Write-ReleaseSums $stage $names
        $null=Write-ReleaseSumsSignature $stage $Signing
        Assert-SignedAssets $stage $Archives $Signing
        $assets=[string[]]@($names)+@($script:SumsName,$script:SumsSignatureName)
        foreach ($name in $assets) {
            $source=Join-Path $stage $name
            $destination=Join-Path $ArchiveDirectory $name
            [IO.File]::Copy($source,$destination,$true)
            if ((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -cne (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash) {throw "The signed $name could not be written into $ArchiveDirectory; run the script again once the folder is writable."}
        }
        return $assets
    } finally {Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue}
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference='Stop'
    try {
        if (-not $Tag -or -not $ArchiveDirectory) {throw 'Tag and ArchiveDirectory are required. Nothing was changed.'}
        if (-not $KeysFile) {$KeysFile=$script:ReleaseKeysSource}
        $root=Join-Path ([IO.Path]::GetTempPath()) ('ragflow-sign-'+[guid]::NewGuid().ToString('N'))
        $signing=$null
        try {
            $signing=Open-ReleaseSigning (Join-Path $root 'key') $KeysFile
            $archives=@(Get-ReleaseArchives $Tag $ArchiveDirectory)
            foreach ($archive in $archives) {
                if ($archive.There) {Assert-ArchiveIsReleasable $archive (Join-Path $root ('unpack-'+$archive.Key))}
            }
            $assets=@(Publish-SignedAssets $Tag $ArchiveDirectory $archives $signing)
        } finally {
            Close-ReleaseSigning $signing
            Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
        }
        Write-Host "Signed the archives of $Tag and wrote $(($assets) -join ', ') in $ArchiveDirectory"
    } catch {
        [Console]::Error.WriteLine(($_.Exception.Message -replace '\s+',' '))
        exit 1
    }
}
