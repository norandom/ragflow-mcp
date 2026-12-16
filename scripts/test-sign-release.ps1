#Requires -Version 5.1
<#
.SYNOPSIS
Offline checks of the release signing and of the publish script.
.DESCRIPTION
No GitHub, no network and no real key (spec .kiro/specs/agent-setup, task 6.1; criteria
3.2, 3.3 and 11.5). zipsign 0.3.0 must be installed (the command is $env:ZIPSIGN, a full
path, or zipsign on PATH; another version stops the test); gh is never the real one: a fake first on PATH answers gh run list
and gh run view from a file and writes every call to a log, and any other call, a
release upload included, fails and is logged.
Three archives are packed as release.yml packs them (the program and LICENSE, no folder
around them: a zip with Compress-Archive and two tar.gz with tar), from -Binary, or
from target/release of the repository when it is there, or from a stand-in made here.
The scripts run in a child PowerShell with the secret in the environment, so exit
codes, output and the order of the steps are the real ones. It proves that:
- the key pair has the shape of RELEASE_SIGNING.md (64 bytes, 88 characters in base64)
  and that a signing key is refused when it is not in the keys file, the committed
  src/setup/release_keys.rs included, whose list is empty today;
- without the secret, and with a key that is not built in, the publish script exits 1
  with one sentence before GitHub is asked anything and before a byte changes;
- with a LOOK-ALIKE keys file that lists the throwaway key the run succeeds: each
  archive verifies under its own context, SHA256SUMS.sig verifies, the two scripts
  carry the hashes of the SIGNED archives, the sums are sorted by file name and cover
  every asset but themselves, and a tampered archive does not verify;
- the steps that fail closed: the marker of an end-to-end build, a CI run that is not
  green, a gh that fails, a file that does not belong in the folder, a verify-back
  that fails (nothing changes in the folder), a bad tag or commit;
- the Intel macOS path (-AddIntelMac): the published sums must verify and every
  published asset must match them, the three signed archives stay byte for byte, the
  scripts and the sums are made again with the fourth archive.
Nothing is uploaded in any of the runs (-SkipUpload). Every path of the test is
absolute, built from the folder of the test under the temp folder of the user and from
$PSScriptRoot: .NET resolves a relative path against the first directory of the
process, not against the location of PowerShell, and a child process starts with the
folder of the test as its directory. Nothing is written outside those two places; the
folder of the test, the throwaway keys included, is removed at the end, in a finally.
Adapted from mmhmem (scripts/test-sign-release-assets.ps1 of that project,
Apache-2.0): the throwaway pairs A and B, the Rust key lists, the context and key
checks. Differences: the scripts run as processes against a fake gh, and the archives
are those of release.yml.
.PARAMETER Binary
The release binary to pack (it is copied, never run). Default: target/release of the
repository when it exists, else a stand-in.
.EXAMPLE
  scripts/test-sign-release.ps1
.EXAMPLE
  scripts/test-sign-release.ps1 -Binary target\release\ragflow-claude-mcp.exe
#>
[CmdletBinding()]
param([string]$Binary)
$ErrorActionPreference='Stop'
$script:RepositoryRoot=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'sign-release-assets.ps1')
Add-Type -AssemblyName System.IO.Compression   # before the folder of the test exists: nothing can fail after it
$script:OnWindows=[Environment]::OSVersion.Platform -eq 'Win32NT'
$script:Failures=New-Object System.Collections.Generic.List[string]
$script:Checks=0
$script:Outputs=New-Object System.Collections.Generic.List[string]   # everything the children printed
$script:ReleaseTag='v0.4.0'
$script:Revision='1234abcd'*5   # 40 hexadecimal characters: the commit of the tag
$script:CiWorkflow='.github/workflows/tests.yml'
$script:E2EWorkflow='.github/workflows/installer-e2e.yml'
function Check([bool]$Condition,[string]$What) {
    $script:Checks++
    if (-not $Condition) {$script:Failures.Add($What);Write-Host "FAIL: $What"}
}
function Get-Sha([string]$Path) {(Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()}
# The files of a folder with their hashes, to prove that nothing changed.
function Get-FolderHashes([string]$Folder) {
    $hashes=[ordered]@{}
    foreach ($file in @(Get-ChildItem -LiteralPath $Folder -File -Force | Sort-Object Name)) {$hashes[$file.Name]=Get-Sha $file.FullName}
    return $hashes
}
function Get-FolderState([string]$Folder) {return (@((Get-FolderHashes $Folder).GetEnumerator() | ForEach-Object {"$($_.Key)  $($_.Value)"}) -join "`n")}
# Runs a native command and tells whether it exited 0.
function Test-Native([string]$Command,[string[]]$Arguments) {
    $previous=$ErrorActionPreference
    try {$ErrorActionPreference='Continue';$global:LASTEXITCODE=1;$null=& $Command @Arguments 2>&1;$code=$LASTEXITCODE} finally {$ErrorActionPreference=$previous}
    return ($code -eq 0)
}
function Invoke-NativeText([string]$Command,[string[]]$Arguments) {
    $previous=$ErrorActionPreference
    try {$ErrorActionPreference='Continue';$global:LASTEXITCODE=1;$o=& $Command @Arguments 2>&1;$code=$LASTEXITCODE} finally {$ErrorActionPreference=$previous}
    return [pscustomobject]@{Code=$code;Text=(($o|ForEach-Object {$_.ToString()}) -join ' ')}
}
# One of the scripts in a child PowerShell, with the given environment: exit code,
# stdout and stderr are the real ones. An empty value removes the variable.
function Invoke-Child([string]$Name,[string[]]$Arguments,[hashtable]$Environment) {
    $start=New-Object Diagnostics.ProcessStartInfo
    $start.FileName=(Get-Process -Id $PID).Path
    $all=[string[]]@((Join-Path $script:RepositoryRoot "scripts/$Name"))+$Arguments
    $start.Arguments='-NoProfile -ExecutionPolicy Bypass -File '+(($all | ForEach-Object {'"'+$_+'"'}) -join ' ')
    $start.WorkingDirectory=$script:Root   # a child writes nowhere but the folder of the test, whatever the process directory of this one
    if ($PSVersionTable.PSEdition -eq 'Desktop') {$start.Arguments='-OutputFormat Text '+$start.Arguments}   # plain text errors, not CLIXML
    $start.UseShellExecute=$false
    $start.RedirectStandardOutput=$true
    $start.RedirectStandardError=$true
    $start.CreateNoWindow=$true
    foreach ($key in $Environment.Keys) {
        if ($null -eq $Environment[$key]) {$start.EnvironmentVariables.Remove($key)}
        else {$start.EnvironmentVariables[$key]=[string]$Environment[$key]}
    }
    $process=New-Object Diagnostics.Process
    $process.StartInfo=$start
    $null=$process.Start()
    $out=$process.StandardOutput.ReadToEndAsync()
    $err=$process.StandardError.ReadToEnd()
    $process.WaitForExit()
    $result=[pscustomobject]@{Code=$process.ExitCode;Out=$out.Result;Err=(@($err -split "`r?`n" | Where-Object {$_ -cne ''}) -join "`n")}
    $process.Dispose()
    $script:Outputs.Add($result.Out)
    $script:Outputs.Add($result.Err)
    return $result
}
function Assert-Refused($Result,[string]$Pattern,[string]$What) {
    Check ($Result.Code -eq 1) "${What}: exit code 1 (got $($Result.Code))"
    $lines=@($Result.Err -split "`n" | Where-Object {$_ -cne ''})
    Check ($lines.Count -eq 1) "${What}: one sentence on stderr (got $($lines.Count)): $($Result.Err)"
    Check ([bool]($Result.Err -cmatch $Pattern)) "${What}: the sentence matches '$Pattern' (got: $($Result.Err))"
    Check ($Result.Out.Trim() -ceq '') "${What}: nothing on stdout ($($Result.Out.Trim()))"
}
function Assert-Succeeded($Result,[string]$What) {
    Check ($Result.Code -eq 0) "${What}: exit code 0 (got $($Result.Code)): $($Result.Err)"
    Check ($Result.Err.Trim() -ceq '') "${What}: nothing on stderr: $($Result.Err)"
}
function Assert-Log([string]$Log,[string[]]$Expected,[string]$What) {
    Check ((Get-GhLog $Log) -join "`n" -ceq ($Expected -join "`n")) "${What}: gh was asked for exactly $($Expected.Count) call(s) (got: $((Get-GhLog $Log) -join ' ; '))"
}
function Get-GhLog([string]$Log) {
    if (-not (Test-Path -LiteralPath (Join-Path $script:Root $Log))) {return @()}
    return @(Get-Content -LiteralPath (Join-Path $script:Root $Log) | Where-Object {$_ -cne ''})
}
function Assert-FileShape([string]$Path,[string]$What) {
    $bytes=[IO.File]::ReadAllBytes($Path)
    Check ($bytes.Length -gt 0 -and $bytes[0] -ne 0xEF) "$What has no BOM"
    Check (@($bytes | Where-Object {$_ -eq 13}).Count -eq 0) "$What has LF only"
    Check ($bytes[-1] -eq 10) "$What ends with a newline"
}
# The sentence of a refusal, or $null when the action did not refuse.
function Get-Refusal([scriptblock]$Action) {try {$null=& $Action} catch {return [string]$_.Exception.Message};return $null}

$script:Root=Join-Path ([IO.Path]::GetTempPath()) ('sign-release-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $script:Root | Out-Null
try {
    # ---- the tools and the throwaway keys ---------------------------------------
    $script:RealZipsign=Get-ZipsignCommand
    $version=Invoke-NativeText $script:RealZipsign @('--version')
    # Nothing below can run without the pinned tool: stop here, with the way out.
    if (-not ($version.Code -eq 0 -and $version.Text.Trim() -ceq 'zipsign 0.3.0')) {throw "zipsign 0.3.0 was not found: '$($script:RealZipsign)' printed '$($version.Text.Trim())'. Set ZIPSIGN to the full path of zipsign 0.3.0 (cargo install zipsign --version ""=0.3.0"" --locked)."}
    Check $true "zipsign 0.3.0 is installed at $($script:RealZipsign)"
    if (-not (Test-Native 'tar' @('--version'))) {throw 'tar was not found: the archives of release.yml are packed with it'}
    $keys=Join-Path $script:Root 'keys'
    New-Item -ItemType Directory -Path $keys | Out-Null
    # Pair A signs, pair B is a foreign key.
    foreach ($pair in @(@('a','release'),@('b','foreign'))) {
        $made=Invoke-NativeText $script:RealZipsign @('gen-key',(Join-Path $keys "$($pair[0]).key"),(Join-Path $keys "$($pair[0]).pub"))
        if ($made.Code -ne 0) {throw "zipsign gen-key failed: $($made.Text)"}
    }
    $secret=[Convert]::ToBase64String([IO.File]::ReadAllBytes((Join-Path $keys 'a.key')))
    $hexA=((([IO.File]::ReadAllBytes((Join-Path $keys 'a.pub'))) | ForEach-Object {$_.ToString('x2')}) -join '')
    $hexB=((([IO.File]::ReadAllBytes((Join-Path $keys 'b.pub'))) | ForEach-Object {$_.ToString('x2')}) -join '')
    Check ((Get-Item (Join-Path $keys 'a.key')).Length -eq 64 -and $secret.Length -eq 88) 'the key file has 64 bytes, 88 characters in base64 (RELEASE_SIGNING.md, step 2)'
    Check ((Get-Item (Join-Path $keys 'a.pub')).Length -eq 32 -and $hexA.Length -eq 64) 'the public key has 32 bytes'
    $extract=Invoke-NativeText $script:RealZipsign @('gen-key','--extract','--force',(Join-Path $keys 'a.key'),(Join-Path $keys 'check.pub'))
    Check ($extract.Code -eq 0 -and (Get-Sha (Join-Path $keys 'a.pub')) -ceq (Get-Sha (Join-Path $keys 'check.pub'))) 'gen-key --extract derives the same public key'
    # The Rust lists, as RELEASE_SIGNING.md prints the line in step 3.
    function Get-RustKeyList([string[]]$Hex,[string]$Comment) {return "pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[`n    // $Comment`n"+((@($Hex) | ForEach-Object {$h=$_; '    ['+((0..31|ForEach-Object {'0x'+$h.Substring($_*2,2)}) -join ', ')+'],'}) -join "`n")+"`n];`n"}
    $ours=Join-Path $keys 'ours.rs'
    [IO.File]::WriteAllText($ours,(Get-RustKeyList @($hexA) 'the throwaway key of the test'))
    $theirs=Join-Path $keys 'theirs.rs'
    [IO.File]::WriteAllText($theirs,(Get-RustKeyList @($hexB) 'another key'))
    $two=Join-Path $keys 'two.rs'
    [IO.File]::WriteAllText($two,(Get-RustKeyList @($hexB,$hexA) 'two keys'))
    $docs=Join-Path $keys 'docs.rs'
    [IO.File]::WriteAllText($docs,"//! pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[`n//!     [0x00, 0x01, /* ... 32 bytes ... */ 0x1f],`n//! ];`n`n"+(Get-RustKeyList @($hexA) 'after the example of the module docs'))
    $short=Join-Path $keys 'short.rs'
    [IO.File]::WriteAllText($short,"pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[`n    [0x00, 0x01],`n];`n")
    $none=Join-Path $keys 'none.rs'
    [IO.File]::WriteAllText($none,'pub const OTHER: u8 = 0;')
    # ---- the parser of the keys file ----------------------------------------------
    Check (@(Get-EmbeddedReleaseKeys $ours).Count -eq 1 -and @(Get-EmbeddedReleaseKeys $ours)[0] -ceq $hexA) 'one key is read from the keys file'
    Check ((@(Get-EmbeddedReleaseKeys $two) -join ',') -ceq "$hexB,$hexA") 'a list of two keys keeps its order'
    Check (@(Get-EmbeddedReleaseKeys $docs).Count -eq 1 -and @(Get-EmbeddedReleaseKeys $docs)[0] -ceq $hexA) 'the example in the module docs is never read as a key'
    Check ($null -eq (Get-Refusal {Get-EmbeddedReleaseKeys (Join-Path $script:RepositoryRoot 'src/setup/release_keys.rs')})) 'the committed src/setup/release_keys.rs parses (its list is empty until the owner adds the key)'
    Check ((Get-Refusal {Get-EmbeddedReleaseKeys $short}) -cmatch '32 bytes') 'a key that is not 32 bytes is refused'
    Check ((Get-Refusal {Get-EmbeddedReleaseKeys $none}) -cmatch 'was not found') 'a file without RELEASE_PUBLIC_KEYS is refused'
    Check ((Get-Refusal {Get-EmbeddedReleaseKeys (Join-Path $keys 'missing.rs')}) -cmatch 'is missing') 'a missing keys file is refused'

    # ---- the archives, as release.yml packs them --------------------------------
    $packUnix=Join-Path $script:Root 'pack-unix'
    $packWin=Join-Path $script:Root 'pack-win'
    $packMarker=Join-Path $script:Root 'pack-marker'
    New-Item -ItemType Directory -Path $packUnix,$packWin,$packMarker | Out-Null
    if (-not $Binary) {
        $candidate=Join-Path $script:RepositoryRoot ('target/release/ragflow-claude-mcp'+$(if ($script:OnWindows) {'.exe'} else {''}))
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {$Binary=$candidate}
    }
    if ($Binary) {
        Write-Host "Packing a copy of $Binary"
        Copy-Item -LiteralPath $Binary -Destination (Join-Path $packUnix 'ragflow-claude-mcp')
        Copy-Item -LiteralPath $Binary -Destination (Join-Path $packWin 'ragflow-claude-mcp.exe')
    } else {
        Write-Host 'Packing a stand-in program (no -Binary and no target/release)'
        $bytes=New-Object byte[] (1MB)
        (New-Object Random 20261216).NextBytes($bytes)
        [IO.File]::WriteAllBytes((Join-Path $packUnix 'ragflow-claude-mcp'),$bytes)
        [IO.File]::WriteAllBytes((Join-Path $packWin 'ragflow-claude-mcp.exe'),$bytes)
    }
    Copy-Item -LiteralPath (Join-Path $script:RepositoryRoot 'LICENSE') -Destination $packUnix
    Copy-Item -LiteralPath (Join-Path $script:RepositoryRoot 'LICENSE') -Destination $packWin
    [IO.File]::WriteAllText((Join-Path $packMarker 'ragflow-claude-mcp'),"an end-to-end program: ragflow-mcp-e2e-release-key-build`n")
    Copy-Item -LiteralPath (Join-Path $script:RepositoryRoot 'LICENSE') -Destination $packMarker
    $targets=@(Get-BootstrapTargets $script:ReleaseTag)
    $names=@{}   # Key -> the name of the archive
    foreach ($target in $targets) {$names[$target.Key]=$target.Archive}
    function New-Archive([string]$Folder,[string]$Key,[string]$Pack) {
        $name=$names[$Key]
        $path=Join-Path $Folder $name
        if ([IO.Path]::GetExtension($name) -ceq '.zip') {Compress-Archive -Path (Join-Path $Pack 'ragflow-claude-mcp.exe'),(Join-Path $Pack 'LICENSE') -DestinationPath $path}
        else {
            $packed=Invoke-NativeText 'tar' @('-czf',$path,'-C',$Pack,'ragflow-claude-mcp','LICENSE')
            if ($packed.Code -ne 0) {throw "tar could not pack ${path}: $($packed.Text)"}
        }
    }
    # Three archives, as the build jobs hand them over: Windows, Linux, macOS arm64.
    function New-Fixture([string]$Folder) {
        New-Item -ItemType Directory -Path $Folder -Force | Out-Null
        foreach ($key in 'windows','linux','macos-aarch64') {New-Archive $Folder $key $(if ($key -ceq 'windows') {$packWin} else {$packUnix})}
    }
    # ---- the fake gh and the fake zipsign --------------------------------------
    # gh answers run list and run view from runs.json and writes every call to a log;
    # anything else, an upload included, fails. zipsign is the real one, told to fail
    # on one command by SIGN_TEST_ZIPSIGN_FAIL.
    $shim=Join-Path $script:Root 'shim'
    New-Item -ItemType Directory -Path $shim | Out-Null
    $gh=@'
param([Parameter(ValueFromRemainingArguments=$true)][string[]]$A)
if ($env:SIGN_TEST_GH_LOG) {[IO.File]::AppendAllText($env:SIGN_TEST_GH_LOG,(($A -join ' ')+"`n"))}
if ($env:SIGN_TEST_GH_FAIL) {[Console]::Error.WriteLine($env:SIGN_TEST_GH_FAIL);exit 1}
$state=$null
if ($env:SIGN_TEST_GH_RUNS) {$state=(ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($env:SIGN_TEST_GH_RUNS)) | Where-Object {$null -ne $_})}
if ($A[0] -ceq 'run' -and $A[1] -ceq 'list') {
    $workflow=$A[[Array]::IndexOf($A,'--workflow')+1]
    $runs=$null
    if ($state) {$runs=$state.PSObject.Properties[$workflow]}
    if (-not $runs) {
        # What gh answers for a workflow that is not on the default branch.
        if ($workflow -ceq '.github/workflows/installer-e2e.yml') {[Console]::Error.WriteLine('HTTP 404: workflow .github/workflows/installer-e2e.yml not found on the default branch');exit 1}
        [Console]::Out.WriteLine('[]');exit 0
    }
    [Console]::Out.WriteLine((ConvertTo-Json -InputObject @($runs.Value) -Compress -Depth 5));exit 0
}
if ($A[0] -ceq 'run' -and $A[1] -ceq 'view' -and $state) {
    foreach ($property in $state.PSObject.Properties) {foreach ($run in @($property.Value)) {if ("$($run.databaseId)" -ceq $A[2]) {[Console]::Out.WriteLine((ConvertTo-Json -InputObject $run -Compress -Depth 5));exit 0}}}
}
[Console]::Error.WriteLine("sign test: gh $($A -join ' ') was called");exit 1
'@
    $zip=@'
param([Parameter(ValueFromRemainingArguments=$true)][string[]]$A)
if ($env:SIGN_TEST_ZIPSIGN_FAIL -and $A.Count -gt 0 -and $A[0] -ceq $env:SIGN_TEST_ZIPSIGN_FAIL) {[Console]::Error.WriteLine("sign test: zipsign $($A[0]) was made to fail");exit 1}
& $env:SIGN_TEST_REAL_ZIPSIGN @A
exit $LASTEXITCODE
'@
    [IO.File]::WriteAllText((Join-Path $shim 'gh-fake.ps1'),$gh+"`n",(New-Object Text.UTF8Encoding($false)))
    [IO.File]::WriteAllText((Join-Path $shim 'zipsign-fake.ps1'),$zip+"`n",(New-Object Text.UTF8Encoding($false)))
    $engine=(Get-Process -Id $PID).Path
    if ($script:OnWindows) {
        # cmd reads a batch file in the code page of the machine: ASCII only, so the
        # engine is named by its file name and the script by %~dp0.
        $leaf=Split-Path -Leaf $engine
        [IO.File]::WriteAllText((Join-Path $shim 'gh.cmd'),"@echo off`r`n$leaf -NoProfile -ExecutionPolicy Bypass -File ""%~dp0gh-fake.ps1"" %*`r`n",[Text.Encoding]::ASCII)
        [IO.File]::WriteAllText((Join-Path $shim 'zipsign.cmd'),"@echo off`r`n$leaf -NoProfile -ExecutionPolicy Bypass -File ""%~dp0zipsign-fake.ps1"" %*`r`n",[Text.Encoding]::ASCII)
    } else {
        [IO.File]::WriteAllText((Join-Path $shim 'gh'),"#!/bin/sh`nexec ""$engine"" -NoProfile -File ""$shim/gh-fake.ps1"" ""`$@""`n",(New-Object Text.UTF8Encoding($false)))
        [IO.File]::WriteAllText((Join-Path $shim 'zipsign'),"#!/bin/sh`nexec ""$engine"" -NoProfile -File ""$shim/zipsign-fake.ps1"" ""`$@""`n",(New-Object Text.UTF8Encoding($false)))
        $null=& chmod 755 (Join-Path $shim 'gh') (Join-Path $shim 'zipsign')
    }
    $fakeZipsign=Join-Path $shim $(if ($script:OnWindows) {'zipsign.cmd'} else {'zipsign'})
    # The run id is a real one: it does not fit an int.
    $runsFile=Join-Path $script:Root 'runs.json'
    function New-Run([string]$Conclusion,[string]$Status='completed',[long]$Id=49889826544) {return @{databaseId=$Id;conclusion=$Conclusion;status=$Status;workflowName='Tests with Coverage';headSha=$script:Revision;url="https://github.com/norandom/ragflow-mcp/actions/runs/$Id"}}
    function Set-Runs([hashtable]$Runs) {[IO.File]::WriteAllText($runsFile,(ConvertTo-Json -InputObject $Runs -Compress -Depth 6),(New-Object Text.UTF8Encoding($false)))}
    $green=@{$script:CiWorkflow=@((New-Run 'success'))}
    $fields='databaseId,conclusion,status,workflowName,headSha,url'
    $listCi="run list --commit $($script:Revision) --workflow $($script:CiWorkflow) --limit 100 --json $fields"
    $listE2e="run list --commit $($script:Revision) --workflow $($script:E2EWorkflow) --limit 100 --json $fields"
    $secretName='RAGFLOW_MCP_RELEASE_SIGNING_KEY'
    function Get-ChildEnvironment([string]$Log) {
        $separator=$(if ($script:OnWindows) {';'} else {':'})
        # The secret is unset unless a case sets it.
        return @{'PATH'="$shim$separator$env:PATH";'ZIPSIGN'=$script:RealZipsign;'SIGN_TEST_GH_LOG'=(Join-Path $script:Root $Log);'SIGN_TEST_GH_RUNS'=$runsFile;'SIGN_TEST_REAL_ZIPSIGN'=$script:RealZipsign;$secretName=$null;'SIGN_TEST_GH_FAIL'=$null;'SIGN_TEST_ZIPSIGN_FAIL'=$null}
    }
    # publish-release.ps1 and sign-release-assets.ps1 as the workflow runs them, minus the upload.
    function Invoke-Publish([string]$Folder,[string]$Log,[string[]]$More,[hashtable]$Override) {
        $environment=Get-ChildEnvironment $Log
        foreach ($key in $Override.Keys) {$environment[$key]=$Override[$key]}
        return (Invoke-Child 'publish-release.ps1' (@('-Tag',$script:ReleaseTag,'-ArchiveDirectory',$Folder,'-DraftRevision',$script:Revision,'-SkipUpload')+$More) $environment)
    }
    function Invoke-Sign([string]$Folder,[string]$Log,[string[]]$More,[hashtable]$Override) {
        $environment=Get-ChildEnvironment $Log
        foreach ($key in $Override.Keys) {$environment[$key]=$Override[$key]}
        return (Invoke-Child 'sign-release-assets.ps1' (@('-Tag',$script:ReleaseTag,'-ArchiveDirectory',$Folder)+$More) $environment)
    }
    function Get-Fresh([string]$Name) {$folder=Join-Path $script:Root $Name;Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue;New-Fixture $folder;return $folder}
    $withSecret=@{$secretName=$secret}

    # ---- the signing script on its own ------------------------------------------
    $dist=Join-Path $script:Root 'dist'
    New-Fixture $dist
    $original=Get-FolderState $dist
    $unsigned=Get-FolderHashes $dist
    $r=Invoke-Sign $dist 'sign-1.log' @() @{}
    Assert-Refused $r "$secretName is not set" 'the signing script without the secret'
    Check ((Get-FolderState $dist) -ceq $original) 'the signing script without the secret changed nothing'
    $r=Invoke-Sign $dist 'sign-2.log' @() $withSecret
    Assert-Refused $r 'release_keys\.rs lists no release key' 'the signing script with the committed keys file, whose list is empty'
    $r=Invoke-Sign $dist 'sign-3.log' @('-KeysFile',$theirs) $withSecret
    Assert-Refused $r 'not one of the release keys built into the binary' 'the signing script with a key that is not in the keys file'
    Check ((Get-FolderState $dist) -ceq $original) 'the refused runs of the signing script changed nothing'
    $withMarker=Join-Path $script:Root 'with-marker'
    New-Fixture $withMarker
    New-Archive $withMarker 'macos-x86_64' $packMarker
    $markerState=Get-FolderState $withMarker
    $r=Invoke-Sign $withMarker 'sign-4.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'an end-to-end build that trusts a throwaway release key' 'the signing script with the marker in an archive'
    Check ((Get-FolderState $withMarker) -ceq $markerState) 'the marker changed nothing'
    $preRelease=Get-ChildEnvironment 'sign-5.log';$preRelease[$secretName]=$secret
    $r=Invoke-Child 'sign-release-assets.ps1' @('-Tag','v0.4.0-rc1','-ArchiveDirectory',$dist,'-KeysFile',$ours) $preRelease
    Assert-Refused $r 'Only a stable tag vMAJOR\.MINOR\.PATCH can be published' 'the signing script with a pre-release tag'

    # ---- publish: fail closed, in the order of the design ------------------------
    $r=Invoke-Publish $dist 'pub-1.log' @() @{}
    Assert-Refused $r "$secretName is not set" 'publish without the secret'
    Assert-Log 'pub-1.log' @() 'publish without the secret: GitHub was not asked'
    Check ((Get-FolderState $dist) -ceq $original) 'publish without the secret changed nothing'
    $r=Invoke-Publish $dist 'pub-2.log' @() $withSecret
    Assert-Refused $r 'release_keys\.rs lists no release key' 'publish with the committed keys file'
    Assert-Log 'pub-2.log' @() 'publish with the committed keys file: GitHub was not asked'
    $r=Invoke-Publish $dist 'pub-3.log' @('-KeysFile',$theirs) $withSecret
    Assert-Refused $r 'not one of the release keys built into the binary' 'publish with a key that is not in the keys file'
    Assert-Log 'pub-3.log' @() 'publish with a key that is not built in: GitHub was not asked'
    Check ((Get-FolderState $dist) -ceq $original) 'the archives are byte for byte what they were after every refused publish'
    # Step 2 comes before step 3: the marker is refused before GitHub is asked.
    $r=Invoke-Publish $withMarker 'pub-4.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'an end-to-end build that trusts a throwaway release key' 'publish with the marker in an archive'
    Assert-Log 'pub-4.log' @() 'the marker is refused before GitHub is asked'
    Check ((Get-FolderState $withMarker) -ceq $markerState) 'the marker changed nothing in publish'
    foreach ($badTag in 'v0.4','0.4.0','v0.4.0-rc1') {
        $environment=Get-ChildEnvironment 'pub-tag.log';$environment[$secretName]=$secret
        $r=Invoke-Child 'publish-release.ps1' @('-Tag',$badTag,'-ArchiveDirectory',$dist,'-DraftRevision',$script:Revision,'-SkipUpload','-KeysFile',$ours) $environment
        Assert-Refused $r 'Only a stable tag vMAJOR\.MINOR\.PATCH can be published' "publish with the tag $badTag"
    }
    $environment=Get-ChildEnvironment 'pub-rev.log';$environment[$secretName]=$secret
    $r=Invoke-Child 'publish-release.ps1' @('-Tag',$script:ReleaseTag,'-ArchiveDirectory',$dist,'-DraftRevision','abc','-SkipUpload','-KeysFile',$ours) $environment
    Assert-Refused $r 'DraftRevision must be the commit of the tag' 'publish with a commit that is not a SHA'
    Assert-Log 'pub-rev.log' @() 'a bad commit is refused before GitHub is asked'
    # A file that does not belong in the folder, and a missing archive.
    $stale=Join-Path $dist "$($names['windows']).sha256"
    [IO.File]::WriteAllText($stale,'stale')
    $r=Invoke-Publish $dist 'pub-5.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'Unexpected in the archive folder: .*\.sha256' 'publish with a stale checksum file in the folder'
    Remove-Item -LiteralPath $stale
    $incomplete=Join-Path $script:Root 'incomplete'
    New-Fixture $incomplete
    Remove-Item -LiteralPath (Join-Path $incomplete $names['linux'])
    $r=Invoke-Publish $incomplete 'pub-6.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r ([regex]::Escape("The archive $($names['linux']) is missing from")) 'publish with a missing archive'
    Assert-Log 'pub-6.log' @() 'a missing archive is refused before GitHub is asked'

    # ---- publish: the evidence on GitHub -------------------------------------------
    Set-Runs @{$script:CiWorkflow=@()}
    $r=Invoke-Publish $dist 'pub-ci-1.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'has no run for commit' 'publish without a run of the main CI'
    Assert-Log 'pub-ci-1.log' @($listCi) 'the main CI was asked for once'
    Set-Runs @{$script:CiWorkflow=@((New-Run 'failure'))}
    $r=Invoke-Publish $dist 'pub-ci-2.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'ended with failure' 'publish with a red run of the main CI'
    Set-Runs @{$script:CiWorkflow=@((New-Run 'success' 'in_progress'))}
    $r=Invoke-Publish $dist 'pub-ci-3.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'is still in_progress' 'publish while the main CI is still running'
    # The newest run decides, whichever way gh lists them.
    Set-Runs @{$script:CiWorkflow=@((New-Run 'success' 'completed' 1),(New-Run 'failure' 'completed' 2))}
    $r=Invoke-Publish $dist 'pub-ci-4.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'ended with failure' 'publish with an older green run and a newer red one'
    $r=Invoke-Publish $dist 'pub-ci-5.log' @('-KeysFile',$ours) @{'SIGN_TEST_GH_FAIL'='gh is down';$secretName=$secret}
    Assert-Refused $r 'GitHub CLI failed \(1\) on gh run list: gh is down' 'publish when gh fails'
    Check ((Get-FolderState $dist) -ceq $original) 'the archives are byte for byte what they were after every refused publish'
    # The end-to-end workflow is required as soon as it has a run; it is not on the
    # default branch yet (gh answers 404), and a workflow that never ran is no run.
    Set-Runs @{$script:CiWorkflow=@((New-Run 'success'));$script:E2EWorkflow=@()}
    $r=Invoke-Publish $dist 'pub-e2e-1.log' @('-KeysFile',$ours) $withSecret
    Assert-Succeeded $r 'publish while the end-to-end workflow exists but never ran'
    Assert-Log 'pub-e2e-1.log' @($listCi,$listE2e) 'the publish asked GitHub for the two runs and nothing else'
    $e2e=@{databaseId=49889826545;conclusion='failure';status='completed';workflowName='installer-e2e';headSha=$script:Revision;url='https://github.com/norandom/ragflow-mcp/actions/runs/49889826545'}
    $signed=Get-FolderState $dist
    Set-Runs @{$script:CiWorkflow=@((New-Run 'success'));$script:E2EWorkflow=@($e2e)}
    $r=Invoke-Publish $dist 'pub-e2e-2.log' @('-KeysFile',$ours) $withSecret
    Assert-Refused $r 'The newest run of the installer end-to-end workflow .* ended with failure' 'publish with a red end-to-end run'
    Check ((Get-FolderState $dist) -ceq $signed) 'a red end-to-end run changed nothing'
    $r=Invoke-Publish $dist 'pub-e2e-3.log' @('-KeysFile',$ours,'-RunId','49889826544') $withSecret
    Assert-Refused $r 'The newest run of the installer end-to-end workflow .* ended with failure' 'publish with -RunId while the end-to-end run is red'
    Check ((Get-FolderState $dist) -ceq $signed) '-RunId changed nothing while the end-to-end run is red'

    # ---- the signed release: what the folder holds ---------------------------------
    $pubA=Join-Path $keys 'a.pub'
    $pubB=Join-Path $keys 'b.pub'
    $z=$script:RealZipsign
    $signed=@{}
    foreach ($key in 'windows','linux','macos-aarch64') {
        $name=$names[$key]
        $path=Join-Path $dist $name
        $kind=$(if ($key -ceq 'windows') {'zip'} else {'tar'})
        $signed[$key]=Get-Sha $path
        Check ($signed[$key] -cne $unsigned[$name]) "$name is signed (its bytes changed)"
        Check (Test-Native $z @('verify',$kind,'--quiet','--context',$name,$path,$pubA)) "$name verifies with the release key under its own name"
        Check (-not (Test-Native $z @('verify',$kind,'--quiet','--context','another-name',$path,$pubA))) "$name does not verify under another context"
        Check (-not (Test-Native $z @('verify',$kind,'--quiet','--context',$name,$path,$pubB))) "$name does not verify with another key"
    }
    $sums=Join-Path $dist 'SHA256SUMS'
    $signature=Join-Path $dist 'SHA256SUMS.sig'
    Assert-FileShape $sums 'SHA256SUMS'
    Check ((Get-Item -LiteralPath $signature).Length -eq 80) 'SHA256SUMS.sig has the 80 bytes of a detached signature of zipsign'
    Check (Test-Native $z @('verify','separate','--quiet','--context','SHA256SUMS',$sums,$signature,$pubA)) 'SHA256SUMS.sig verifies with zipsign verify separate'
    Check (-not (Test-Native $z @('verify','separate','--quiet','--context','SHA256SUMS',$sums,$signature,$pubB))) 'SHA256SUMS.sig does not verify with another key'
    Check (-not (Test-Native $z @('verify','separate','--quiet','--context','another',$sums,$signature,$pubA))) 'SHA256SUMS.sig does not verify under another context'
    # The sums: sorted by file name, covering every asset but themselves.
    $lines=@([IO.File]::ReadAllText($sums) -split "`n" | Where-Object {$_ -cne ''})
    $sumNames=[string[]]@($lines | ForEach-Object {if ($_ -cmatch '^([0-9a-f]{64})  (\S+)$') {$Matches[2]} else {'not a checksum line: '+$_}})
    Check (@($lines | Where-Object {$_ -cnotmatch '^[0-9a-f]{64}  \S+$'}).Count -eq 0) 'every line of SHA256SUMS is a lowercase hash, two spaces and a file name'
    $want=[string[]]@('install.ps1','install.sh')+@('windows','linux','macos-aarch64' | ForEach-Object {$names[$_]})
    [Array]::Sort($want,[StringComparer]::Ordinal)
    Check (($sumNames -join "`n") -ceq ($want -join "`n")) 'SHA256SUMS is sorted by file name and covers the two scripts and the three archives'
    Check (@($sumNames | Where-Object {$_ -ceq 'SHA256SUMS' -or $_ -ceq 'SHA256SUMS.sig'}).Count -eq 0) 'SHA256SUMS does not list itself or its signature'
    foreach ($line in $lines) {
        $null=$line -cmatch '^([0-9a-f]{64})  (\S+)$'
        Check ($Matches[1] -ceq (Get-Sha (Join-Path $dist $Matches[2]))) "the line of $($Matches[2]) in SHA256SUMS is the hash of the file"
    }
    # The scripts carry the hashes of the SIGNED archives.
    foreach ($scriptFile in 'install.ps1','install.sh') {Assert-FileShape (Join-Path $dist $scriptFile) $scriptFile}
    $ps1=[IO.File]::ReadAllText((Join-Path $dist 'install.ps1'))
    Check ($ps1.Contains("'$($signed['windows'])'")) 'install.ps1 carries the SHA-256 of the signed Windows archive'
    Check ($ps1.Contains("'$($script:ReleaseTag)'")) 'install.ps1 carries the tag'
    $sh=[IO.File]::ReadAllText((Join-Path $dist 'install.sh'))
    Check ($sh.Contains("SHA256_LINUX_X86_64='$($signed['linux'])'")) 'install.sh carries the SHA-256 of the signed Linux archive'
    Check ($sh.Contains("SHA256_MACOS_AARCH64='$($signed['macos-aarch64'])'")) 'install.sh carries the SHA-256 of the signed macOS arm64 archive'
    Check ($sh.Contains("SHA256_MACOS_X86_64=''")) 'install.sh has an empty hash for Intel macOS, whose archive is not in the release'
    Check ($sh.Contains("TAG='$($script:ReleaseTag)'") -and $sh.Contains("BASE_URL='https://github.com/norandom/ragflow-mcp/releases/download/$($script:ReleaseTag)'")) 'install.sh carries the tag and the base URL of the release'
    # The listing of the dry run is checked below, once the end-to-end run is green.
    # A second run changes no byte.
    $e2eGreen=@{databaseId=49889826545;conclusion='success';status='completed';workflowName='installer-e2e';headSha=$script:Revision;url='https://github.com/norandom/ragflow-mcp/actions/runs/49889826545'}
    Set-Runs @{$script:CiWorkflow=@((New-Run 'success'));$script:E2EWorkflow=@($e2eGreen)}
    $state=Get-FolderState $dist
    $r=Invoke-Publish $dist 'pub-again.log' @('-KeysFile',$two) $withSecret
    Assert-Succeeded $r 'publish again, with a keys file that lists two keys'
    Check ((Get-FolderState $dist) -ceq $state) 'a second run changes no byte: an archive that verifies is left as it is'
    # The listing of the dry run: sizes and hashes, the sums and the signature last.
    $r=Invoke-Publish $dist 'pub-dry.log' @('-KeysFile',$ours) $withSecret
    Assert-Succeeded $r 'the dry run with the two runs green'
    $items=@($r.Out -split "`r?`n" | Where-Object {$_ -cmatch '^(\S+)  (\d+) bytes  sha256 ([0-9a-f]{64})$'} | ForEach-Object {[pscustomobject]@{Name=$Matches[1];Length=[long]$Matches[2];Hash=$Matches[3]}})
    $order=@('install.ps1','install.sh')+@('windows','linux','macos-aarch64' | ForEach-Object {$names[$_]})+@('SHA256SUMS','SHA256SUMS.sig')
    Check (($items.Name -join ',') -ceq ($order -join ',')) "the dry run lists the assets in the order of the upload, the sums and the signature last (got: $($items.Name -join ', '); expected: $($order -join ', '))"
    foreach ($item in $items) {
        Check ((Get-Sha (Join-Path $dist $item.Name)) -ceq $item.Hash -and (Get-Item -LiteralPath (Join-Path $dist $item.Name)).Length -eq $item.Length) "the listing has the size and the hash of $($item.Name)"
    }
    Check ($r.Out.Contains('Dry run: nothing was uploaded to GitHub')) 'the dry run says that nothing was uploaded'
    $r=Invoke-Publish $dist 'pub-runid.log' @('-KeysFile',$ours,'-RunId','49889826544') $withSecret
    Assert-Succeeded $r 'publish with -RunId naming the green run of the main CI'
    Assert-Log 'pub-runid.log' @("run view 49889826544 --json $fields",$listE2e) '-RunId asks gh run view, then the end-to-end workflow'
    Check (-not [bool](@($script:Outputs | Where-Object {$_ -and $_.Contains($secret)}).Count)) 'the secret was never printed by any run'

    # ---- a signing or a verify-back that fails changes nothing -----------------------
    foreach ($step in 'sign','verify') {
        $fresh=Get-Fresh 'fresh'
        $state=Get-FolderState $fresh
        $r=Invoke-Publish $fresh "pub-fail-$step.log" @('-KeysFile',$ours) @{$secretName=$secret;'ZIPSIGN'=$fakeZipsign;'SIGN_TEST_ZIPSIGN_FAIL'=$step}
        Assert-Refused $r $(if ($step -ceq 'sign') {'zipsign sign zip failed'} else {'does not verify with the release key'}) "publish when zipsign $step fails"
        Check ((Get-FolderState $fresh) -ceq $state) "a zipsign $step failure changed nothing in the folder: the work is done on copies"
        Assert-Log "pub-fail-$step.log" @($listCi,$listE2e) "a zipsign $step failure comes after the evidence"
    }
    # ---- a tampered archive does not verify ---------------------------------------------
    $tampered=Join-Path $script:Root 'tampered'
    New-Item -ItemType Directory -Path $tampered | Out-Null
    $linux=$names['linux']
    Copy-Item -LiteralPath (Join-Path $dist $linux) -Destination $tampered
    $bytes=[IO.File]::ReadAllBytes((Join-Path $tampered $linux))
    $middle=[int]($bytes.Length/2)
    $bytes[$middle]=$bytes[$middle] -bxor 1
    [IO.File]::WriteAllBytes((Join-Path $tampered $linux),$bytes)
    Check (-not (Test-Native $z @('verify','tar','--quiet','--context',$linux,(Join-Path $tampered $linux),$pubA))) 'a tampered archive does not verify'
    Check (-not (Test-ReleaseArchiveSignature (Join-Path $tampered $linux) $pubA $linux)) 'and the script sees that it does not verify'
    Copy-Item -LiteralPath $sums -Destination $tampered
    [IO.File]::AppendAllText((Join-Path $tampered 'SHA256SUMS'),('0'*64)+"  extra.txt`n")
    Check (-not (Test-Native $z @('verify','separate','--quiet','--context','SHA256SUMS',(Join-Path $tampered 'SHA256SUMS'),$signature,$pubA))) 'a changed SHA256SUMS does not verify against its signature'

    # ---- the Intel macOS path: the fourth archive joins the published release ----------
    $intelName=$names['macos-x86_64']
    # The folder of the job: what gh release download brings down, and the new archive.
    function New-IntelFolder([string]$Name) {
        $folder=Join-Path $script:Root $Name
        New-Item -ItemType Directory -Path $folder -Force | Out-Null
        Copy-Item -Path (Join-Path $dist '*') -Destination $folder
        New-Archive $folder 'macos-x86_64' $packUnix
        return $folder
    }
    $folder=New-IntelFolder 'intel-nosig'
    Remove-Item -LiteralPath (Join-Path $folder 'SHA256SUMS.sig')
    $state=Get-FolderState $folder
    $r=Invoke-Publish $folder 'intel-1.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Refused $r 'SHA256SUMS and SHA256SUMS\.sig are missing from' 'the Intel path without the published signature'
    Check ((Get-FolderState $folder) -ceq $state) 'nothing changed in the Intel path without the published signature'
    $folder=New-IntelFolder 'intel-tampered'
    $bytes=[IO.File]::ReadAllBytes((Join-Path $folder $names['windows']))
    $bytes[100000]=$bytes[100000] -bxor 1
    [IO.File]::WriteAllBytes((Join-Path $folder $names['windows']),$bytes)
    $state=Get-FolderState $folder
    $r=Invoke-Publish $folder 'intel-2.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Refused $r ([regex]::Escape($names['windows'])+' differs from the published SHA256SUMS') 'the Intel path with a tampered published archive'
    Check ((Get-FolderState $folder) -ceq $state) 'nothing changed with a tampered published archive'
    $folder=New-IntelFolder 'intel-foreign'
    $re_signed=Invoke-NativeText $z @('sign','separate','--context','SHA256SUMS','--force','--output',(Join-Path $folder 'SHA256SUMS.sig'),(Join-Path $folder 'SHA256SUMS'),(Join-Path $keys 'b.key'))
    Check ($re_signed.Code -eq 0) 'the foreign key could sign the sums copy'
    $state=Get-FolderState $folder
    $r=Invoke-Publish $folder 'intel-3.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Refused $r 'is not a signature of SHA256SUMS by the release key' 'the Intel path with a published signature of another key'
    Check ((Get-FolderState $folder) -ceq $state) 'nothing changed with a published signature of another key'
    $folder=New-IntelFolder 'intel-none'
    Remove-Item -LiteralPath (Join-Path $folder $intelName)
    $r=Invoke-Publish $folder 'intel-4.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Refused $r ([regex]::Escape("The archive $intelName is missing from")) 'the Intel path without the Intel archive'
    # The real one.
    $ok=New-IntelFolder 'intel-ok'
    $publishedThree=@{}
    foreach ($key in 'windows','linux','macos-aarch64') {$publishedThree[$key]=Get-Sha (Join-Path $ok $names[$key])}
    $unsignedIntel=Get-Sha (Join-Path $ok $intelName)
    Check (-not (Test-ReleaseArchiveSignature (Join-Path $ok $intelName) $pubA $intelName)) 'the new Intel archive is not signed before the run'
    $r=Invoke-Publish $ok 'intel-ok.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Succeeded $r 'the Intel macOS path with -AddIntelMac'
    Assert-Log 'intel-ok.log' @($listCi,$listE2e) 'the Intel path asked GitHub for the two runs and nothing else'
    foreach ($key in 'windows','linux','macos-aarch64') {Check ((Get-Sha (Join-Path $ok $names[$key])) -ceq $publishedThree[$key]) "$($names[$key]) is still the published archive, byte for byte: it was not signed again"}
    $intelHash=Get-Sha (Join-Path $ok $intelName)
    Check ($intelHash -cne $unsignedIntel) 'the Intel archive is signed'
    Check (Test-Native $z @('verify','tar','--quiet','--context',$intelName,(Join-Path $ok $intelName),$pubA)) 'the Intel archive verifies under its own name'
    $sh=[IO.File]::ReadAllText((Join-Path $ok 'install.sh'))
    Check ($sh.Contains("SHA256_MACOS_X86_64='$intelHash'")) 'install.sh is rendered again, with the hash of the signed Intel archive'
    $lines=@([IO.File]::ReadAllText((Join-Path $ok 'SHA256SUMS')) -split "`n" | Where-Object {$_ -cne ''})
    $sumNames=[string[]]@($lines | ForEach-Object {$_.Substring(66)})
    $want=[string[]]@('install.ps1','install.sh')+@('windows','linux','macos-aarch64','macos-x86_64' | ForEach-Object {$names[$_]})
    [Array]::Sort($want,[StringComparer]::Ordinal)
    Check (($sumNames -join "`n") -ceq ($want -join "`n")) 'SHA256SUMS is made again over the two scripts and the four archives, sorted by file name'
    foreach ($line in $lines) {Check ($line.Substring(0,64) -ceq (Get-Sha (Join-Path $ok $line.Substring(66)))) "the line of $($line.Substring(66)) is the hash of the file"}
    Check (Test-Native $z @('verify','separate','--quiet','--context','SHA256SUMS',(Join-Path $ok 'SHA256SUMS'),(Join-Path $ok 'SHA256SUMS.sig'),$pubA)) 'the new SHA256SUMS.sig verifies'
    $items=@($r.Out -split "`r?`n" | Where-Object {$_ -cmatch '^(\S+)  (\d+) bytes  sha256 '})
    Check (($items.Count -eq 8) -and (@($items)[0].StartsWith('install.ps1  ')) -and (@($items)[1].StartsWith('install.sh  ')) -and (@($items)[6].StartsWith('SHA256SUMS  ')) -and (@($items)[7].StartsWith('SHA256SUMS.sig  '))) 'the listing has the two scripts, the four archives, then the sums and the signature'
    $state=Get-FolderState $ok
    $r=Invoke-Publish $ok 'intel-again.log' @('-KeysFile',$ours,'-AddIntelMac') $withSecret
    Assert-Succeeded $r 'the Intel path a second time (the published sums list the Intel archive already)'
    Check ((Get-FolderState $ok) -ceq $state) 'a second Intel run changes no byte'

    # ---- nothing left behind ---------------------------------------------------------------
    $left=@(Get-ChildItem -LiteralPath ([IO.Path]::GetTempPath()) -Directory -Filter 'ragflow-*' | Where-Object {$_.Name -cmatch '^ragflow-(sign|publish)-'})
    Check ($left.Count -eq 0) "no temporary folder of the scripts was left in the temp folder ($($left.Count))"
} finally {
    Remove-Item -LiteralPath $script:Root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:Failures.Count) {Write-Host "$($script:Failures.Count) of $($script:Checks) checks FAILED";exit 1}
Write-Host "$($script:Checks) checks passed"
exit 0
