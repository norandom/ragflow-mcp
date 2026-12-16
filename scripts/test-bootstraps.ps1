#Requires -Version 5.1
<#
.SYNOPSIS
Offline checks of the rendered one-line installers (install.ps1, install.sh).
.DESCRIPTION
No GitHub and no network beyond loopback. Four fake archives, packed as
release.yml packs them (the program and LICENSE, no folder around them), and
the rendered scripts are served from a local folder by a System.Net.HttpListener
in a background job, so nothing has to be installed for it. It proves that:
- the render embeds the tag, the base URL and the SHA-256 of each archive,
  writes LF-only UTF-8 without BOM (also from a template with CRLF, as Git on
  Windows checks it out) and refuses what it cannot fill, naming it, without
  partial output;
- install.ps1, through `irm | iex` under pwsh 7 and Windows PowerShell 5.1 on
  Windows, downloads the zip, checks the hash, unpacks it, starts the program
  with exactly `setup --bootstrap <tag>`, removes its temporary folder (also
  when the program fails) and returns the exit code of the program; a wrong
  hash, a 404 and a CPU without an archive end with the sentence and the code
  1 before the program runs;
- install.sh does the same under the POSIX shells installed, through
  test-bootstrap-sh.sh: by default on Linux and macOS (sh, bash, dash) and on
  Windows only when -PosixShells is passed, because Git Bash on some machines
  fails one fork in a hundred (cygheap child_copy) and the runner needs
  several hundred.
Shells that are not installed are reported and skipped. The programs are
stubs that write their arguments to a file and exit with the code of FAKE_EXIT:
a small Windows executable (compiled here) and a shell script.
The folder of the test is under the temp folder of the user; it is removed at
the end, together with the background job.
Ported from mmhmem (scripts/test-bootstraps.ps1 of that project, Apache-2.0)
for the spec .kiro/specs/agent-setup, task 6.2 (criteria 1.2, 1.3 and 1.4).
Differences: the local server is an HttpListener in a job instead of a Python
http.server, the archives are made here as mmhmem's package-release-archives.ps1
makes them, and on Windows the POSIX shells run only on request.
.PARAMETER PosixShells
The POSIX shells to run install.sh under: sh, bash and dash by default on
Linux and macOS; on Windows (Git Bash) only when passed.
.PARAMETER SkipWindows
Skips the checks of install.ps1.
.PARAMETER SkipPosix
Skips the checks of install.sh.
.EXAMPLE
  scripts/test-bootstraps.ps1
.EXAMPLE
  scripts/test-bootstraps.ps1 -PosixShells sh    (Windows: also install.sh under Git Bash)
.EXAMPLE
  scripts/test-bootstraps.ps1 -SkipPosix
#>
[CmdletBinding()]
param([string[]]$PosixShells,[switch]$SkipWindows,[switch]$SkipPosix)
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'render-bootstraps.ps1')
Add-Type -AssemblyName System.IO.Compression   # before the folder of the test exists: nothing can fail after it
$onWindows=[Environment]::OSVersion.Platform -eq 'Win32NT'
$root=Join-Path ([IO.Path]::GetTempPath()) ('bootstraps-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$script:Failures=New-Object System.Collections.Generic.List[string]
$script:Checks=0
function Check([bool]$Condition,[string]$What) {
    $script:Checks++
    if (-not $Condition) {$script:Failures.Add($What);Write-Host "FAIL: $What"}
}
# The message of the refusal, or $null when the action did not refuse.
function Refusal([scriptblock]$Action) {try {& $Action | Out-Null} catch {return [string]$_.Exception.Message};return $null}
function Rejects([scriptblock]$Action) {return [bool](Refusal $Action)}

# ---- fixtures: an archive as release.yml makes it ---------------------------
# A minimal ustar writer and the .NET zip, so the archives do not depend on
# the tar and zip tools of the machine (the way of mmhmem's
# package-release-archives.ps1). The executable bit of the Unix program is set
# explicitly. Windows PowerShell 5.1 and PowerShell 7 compatible.
function ConvertTo-TarOctal([long]$Value,[int]$Width) {
    # Zero-padded octal filling Width-1 digits plus a NUL terminator.
    $text=[Convert]::ToString($Value,8).PadLeft($Width-1,'0')
    if ($text.Length -ne $Width-1) {throw 'Value too large for tar field'}
    return [Text.Encoding]::ASCII.GetBytes($text+"`0")
}
function New-TarEntry([string]$EntryName,[byte[]]$Content,[int]$Mode) {
    if ($EntryName.Length -eq 0 -or $EntryName.Length -gt 99 -or $EntryName -match '[/\\]') {throw 'Invalid tar entry name'}
    $header=New-Object byte[] 512
    function Set-Field([int]$Offset,[byte[]]$Bytes) {[Array]::Copy($Bytes,0,$header,$Offset,$Bytes.Length)}
    Set-Field 0 ([Text.Encoding]::ASCII.GetBytes($EntryName))
    Set-Field 100 (ConvertTo-TarOctal $Mode 8)
    Set-Field 108 (ConvertTo-TarOctal 0 8)
    Set-Field 116 (ConvertTo-TarOctal 0 8)
    Set-Field 124 (ConvertTo-TarOctal $Content.Length 12)
    Set-Field 136 (ConvertTo-TarOctal 0 12)
    for ($i=148;$i -lt 156;$i++) {$header[$i]=0x20}
    $header[156]=[byte][char]'0'
    Set-Field 257 ([Text.Encoding]::ASCII.GetBytes("ustar`0"+'00'))
    Set-Field 329 (ConvertTo-TarOctal 0 8)
    Set-Field 337 (ConvertTo-TarOctal 0 8)
    $sum=0;foreach ($b in $header) {$sum+=$b}
    Set-Field 148 ([Text.Encoding]::ASCII.GetBytes([Convert]::ToString($sum,8).PadLeft(6,'0')+"`0 "))
    $padding=(512-($Content.Length % 512)) % 512
    $stream=New-Object IO.MemoryStream
    $stream.Write($header,0,512)
    $stream.Write($Content,0,$Content.Length)
    $pad=New-Object byte[] $padding
    $stream.Write($pad,0,$pad.Length)
    return ,$stream.ToArray()
}
# An archive of a fake release, as release.yml makes it: the program under the name it has
# inside the archive (Entry), and LICENSE, with no folder around them.
function New-TestArchive([string]$Program,[string]$Name,[string]$License,[string]$Destination) {
    $items=@(
        [pscustomobject]@{Name=$Name;Path=$Program;Mode=0x1ED}          # 0755
        [pscustomobject]@{Name='LICENSE';Path=$License;Mode=0x1A4})     # 0644
    $file=New-Object IO.FileStream($Destination,[IO.FileMode]::Create,[IO.FileAccess]::Write)
    try {
        if ($Destination.EndsWith('.zip')) {
            $zip=New-Object IO.Compression.ZipArchive($file,[IO.Compression.ZipArchiveMode]::Create)
            try {
                foreach ($item in $items) {
                    $entry=$zip.CreateEntry($item.Name,[IO.Compression.CompressionLevel]::Optimal)
                    $entry.LastWriteTime=[DateTimeOffset]::new(1980,1,1,0,0,0,[TimeSpan]::Zero)
                    $bytes=[IO.File]::ReadAllBytes($item.Path)
                    $out=$entry.Open()
                    try {$out.Write($bytes,0,$bytes.Length)} finally {$out.Dispose()}
                }
            } finally {$zip.Dispose()}
        } else {
            $tar=New-Object IO.MemoryStream
            foreach ($item in $items) {
                $entry=New-TarEntry $item.Name ([IO.File]::ReadAllBytes($item.Path)) $item.Mode
                $tar.Write($entry,0,$entry.Length)
            }
            $end=New-Object byte[] 1024   # the two blocks that end a tar archive
            $tar.Write($end,0,$end.Length)
            $bytes=$tar.ToArray()
            $gzip=New-Object IO.Compression.GZipStream($file,[IO.Compression.CompressionLevel]::Optimal)
            try {$gzip.Write($bytes,0,$bytes.Length)} finally {$gzip.Dispose()}
        }
    } finally {$file.Dispose()}
}
# The names of the entries of an archive of the fixture, read back from its bytes.
function Get-TarEntryNames([string]$Path) {
    $file=[IO.File]::OpenRead($Path)
    try {
        $gzip=New-Object IO.Compression.GZipStream($file,[IO.Compression.CompressionMode]::Decompress)
        $tar=New-Object IO.MemoryStream
        try {$gzip.CopyTo($tar)} finally {$gzip.Dispose()}
    } finally {$file.Dispose()}
    $bytes=$tar.ToArray();$offset=0;$names=New-Object System.Collections.Generic.List[string]
    while ($offset+512 -le $bytes.Length -and $bytes[$offset] -ne 0) {
        $size=[Convert]::ToInt64(([Text.Encoding]::ASCII.GetString($bytes,$offset+124,11)).TrimEnd([char]0,' '),8)
        $names.Add([Text.Encoding]::ASCII.GetString($bytes,$offset,100).TrimEnd([char]0))
        $offset+=512+$size+((512-($size % 512)) % 512)
    }
    return ,$names.ToArray()
}
function Get-ZipEntryNames([string]$Path) {
    $file=[IO.File]::OpenRead($Path)
    try {
        $zip=New-Object IO.Compression.ZipArchive($file,[IO.Compression.ZipArchiveMode]::Read)
        try {return ,@($zip.Entries | ForEach-Object {$_.FullName})} finally {$zip.Dispose()}
    } finally {$file.Dispose()}
}

$tag='v1.2.3'
$server=$null
try {
    # ---- fixtures: a fake release --------------------------------------------
    $bin=Join-Path $root 'bin';New-Item -ItemType Directory -Path $bin | Out-Null
    $utf8=New-Object Text.UTF8Encoding($false)
    $license=Join-Path $bin 'LICENSE'
    [IO.File]::WriteAllText($license,"MIT License`n`nThe fake license of the test release $tag.`n",$utf8)
    $sources=@{}
    foreach ($key in @('linux','macos-x86_64','macos-aarch64')) {
        $text="#!/bin/sh`n# fake ragflow-claude-mcp for $key`n{ for a in `"`$@`"; do printf '%s\n' `"`$a`"; done; } > `"`$FAKE_LOG.args`"`nprintf '%s\n' `"`$0`" > `"`$FAKE_LOG.self`"`nif [ -t 0 ]; then echo tty; else echo notty; fi > `"`$FAKE_LOG.stdin`"`nexit `"`${FAKE_EXIT:-0}`"`n"
        $p=Join-Path $bin "ragflow-claude-mcp-$key"
        [IO.File]::WriteAllText($p,$text,$utf8);$sources[$key]=$p
    }
    # A real Windows executable: compiled by Windows PowerShell 5.1.
    $fakeExe=Join-Path $bin 'ragflow-claude-mcp.exe'
    if ($onWindows -and -not $SkipWindows) {
        $csharp=Join-Path $bin 'fake.cs'
        [IO.File]::WriteAllText($csharp,@'
using System;using System.IO;using System.Reflection;
public static class P{public static int Main(string[] a){
 string log=Environment.GetEnvironmentVariable("FAKE_LOG");
 File.WriteAllText(log+".args",string.Join("\n",a)+"\n");
 File.WriteAllText(log+".self",Assembly.GetExecutingAssembly().Location+"\n");
 string e=Environment.GetEnvironmentVariable("FAKE_EXIT");
 return string.IsNullOrEmpty(e)?0:int.Parse(e);}}
'@)
        $compile="Add-Type -Path '$csharp' -OutputAssembly '$fakeExe' -OutputType ConsoleApplication"
        $ErrorActionPreference='Continue'
        & powershell.exe -NoProfile -NonInteractive -Command $compile
        $ErrorActionPreference='Stop'
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $fakeExe)) {throw 'Could not compile the fake ragflow-claude-mcp.exe'}
    } else {
        [IO.File]::WriteAllText($fakeExe,'not a Windows executable: only hashed here',$utf8)   # hashed, never run
    }
    $sources['windows']=$fakeExe

    $site=Join-Path $root 'site'
    $dl=Join-Path $site "dl/$tag"
    $targets=Get-BootstrapTargets $tag
    New-Item -ItemType Directory -Path $dl | Out-Null
    foreach ($t in $targets) {New-TestArchive $sources[$t.Key] $t.Entry $license (Join-Path $dl $t.Archive)}
    New-Item -ItemType Directory -Path (Join-Path $site 'ok'),(Join-Path $site 'badhash'),(Join-Path $site 'missing'),(Join-Path $site 'dl/nope') | Out-Null
    # The fixtures are read back: each archive holds the binary under its entry name and LICENSE.
    foreach ($t in $targets) {
        $names=if ($t.Entry.EndsWith('.exe')) {Get-ZipEntryNames (Join-Path $dl $t.Archive)} else {Get-TarEntryNames (Join-Path $dl $t.Archive)}
        Check (($names -join ',') -ceq "$($t.Entry),LICENSE") "the fixture $($t.Archive) holds exactly $($t.Entry) and LICENSE, as release.yml packs it"
    }

    # ---- local server: an HttpListener in a background job --------------------
    $probe=New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback,0);$probe.Start()
    $port=$probe.LocalEndpoint.Port;$probe.Stop()
    $logPath=Join-Path $site 'server.log';[IO.File]::WriteAllText($logPath,'')
    $stopPath=Join-Path $site 'server.stop'   # created in finally: the signal for the server to end
    $server=Start-Job -ArgumentList $site,$port,$logPath,$stopPath -ScriptBlock {
        param($site,$port,$log,$stop)
        # Serves the files below $site on 127.0.0.1 and writes one line per request to the log:
        #   <UTC time> GET /path 200
        # It waits for a request in short slices and ends by itself when the file $stop appears:
        # a job blocked in GetContext() takes two minutes to stop.
        $types=@{'.ps1'='text/plain; charset=utf-8';'.sh'='text/plain; charset=utf-8';'.zip'='application/zip';'.gz'='application/gzip'}
        $listener=New-Object Net.HttpListener
        $listener.Prefixes.Add("http://127.0.0.1:$port/")
        $listener.Start()
        $writer=New-Object IO.StreamWriter((New-Object IO.FileStream($log,[IO.FileMode]::Create,[IO.FileAccess]::Write,[IO.FileShare]::ReadWrite)))
        $writer.AutoFlush=$true
        try {
            $pending=$listener.BeginGetContext($null,$null)
            while ($listener.IsListening -and -not (Test-Path -LiteralPath $stop)) {
                if (-not $pending.AsyncWaitHandle.WaitOne(500)) {continue}
                $context=$listener.EndGetContext($pending)
                $method=$context.Request.HttpMethod   # read it now: it is gone once the response is closed
                $path=[Uri]::UnescapeDataString($context.Request.Url.AbsolutePath)
                $status=200
                $response=$context.Response
                try {
                    # Only a file below the site: a path that climbs out of it is a 404.
                    $file=[IO.Path]::GetFullPath((Join-Path $site ($path.Trim('/') -replace '/','\')))
                    if (-not $file.StartsWith($site+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase) -or -not (Test-Path -LiteralPath $file -PathType Leaf)) {$status=404}
                    $bytes=if ($status -eq 200) {[IO.File]::ReadAllBytes($file)} else {New-Object byte[] 0}
                    $response.StatusCode=$status
                    $response.ContentType=[string]$types[[IO.Path]::GetExtension($file)]
                    $response.ContentLength64=$bytes.Length
                    $response.OutputStream.Write($bytes,0,$bytes.Length)
                    $response.Close()
                } catch {$status='error';try {$response.Abort()} catch {}}   # a client that hung up does not stop the server
                $writer.WriteLine("$([DateTime]::UtcNow.ToString('s')) $method $path $status")
                $pending=$listener.BeginGetContext($null,$null)
            }
        } finally {$listener.Close();$writer.Dispose()}
    }
    $up=$false
    for ($i=0;$i -lt 150 -and -not $up -and $server.State -ne 'Failed';$i++) {
        try {$c=New-Object Net.Sockets.TcpClient('127.0.0.1',$port);$c.Close();$up=$true} catch {Start-Sleep -Milliseconds 100}
    }
    if (-not $up) {throw "Local HTTP server did not start ($($server.State)): $($server.ChildJobs[0].JobStateInfo.Reason)"}
    function Read-ServerLines {
        $fs=[IO.File]::Open($logPath,'Open','Read','ReadWrite');$r=New-Object IO.StreamReader($fs)
        try {return @($r.ReadToEnd() -split "`n" | Where-Object {$_.Trim()})} finally {$r.Dispose()}
    }
    $base="http://127.0.0.1:$port/dl/$tag"

    # ---- renderer -----------------------------------------------------------
    $null=Write-RenderedBootstraps $tag $dl (Join-Path $site 'ok') $base
    foreach ($name in @('install.sh','install.ps1')) {
        $bytes=[IO.File]::ReadAllBytes((Join-Path $site "ok/$name"))
        $text=[Text.Encoding]::UTF8.GetString($bytes)
        Check ($text -notmatch '@@') "$name has no leftover placeholder"
        Check ($text -notmatch "`r") "$name is LF-only"
        Check ($bytes.Length -gt 2 -and $bytes[0] -ne 0xEF) "$name has no BOM"
        Check ($text.Contains("'$tag'")) "$name embeds the tag"
        Check ($text.Contains($base)) "$name embeds the base URL"
        # The name of the program contains "claude" (in Install-RagflowClaudeMcp too): without that name, no agent may be named.
        Check (($text -replace 'ragflow[-_]?claude[-_]?mcp','') -notmatch '(?i)claude|codex|opencode|antigravity|cursor') "$name names no agent"
        Check ($text -notmatch '(?i)\bparam\s*\(|getopts|\$args|\$@|--agents') "$name parses no options"
        Check ($text -notmatch 'PATH=|\$env:PATH|\.bashrc|\.profile|\.zshrc') "$name changes no PATH and no profile"
    }
    $sh=[IO.File]::ReadAllText((Join-Path $site 'ok/install.sh'))
    $ps=[IO.File]::ReadAllText((Join-Path $site 'ok/install.ps1'))
    foreach ($t in (Get-BootstrapTargets $tag)) {
        $h=(Get-FileHash -LiteralPath (Join-Path $dl $t.Archive) -Algorithm SHA256).Hash.ToLowerInvariant()
        $in=if ($t.Key -ceq 'windows') {$ps} else {$sh}
        Check $in.Contains($h) "script embeds the hash of $($t.Archive)"
    }
    Check ($sh -match 'setup --bootstrap "\$TAG"') 'install.sh calls setup --bootstrap <tag>'
    Check ($ps -match 'setup --bootstrap \$tag') 'install.ps1 calls setup --bootstrap <tag>'
    Check ($ps -notmatch '(?i)\btar(\.exe)?\b') 'install.ps1 never mentions tar'
    Check ($ps -match 'Expand-Archive' -and $ps -match 'UseBasicParsing' -and $ps -match 'Tls12') 'install.ps1 uses Expand-Archive, basic parsing and TLS 1.2'
    Check ($sh -match 'sha256sum' -and $sh -match 'shasum -a 256' -and $sh -match 'wget' -and $sh -match '/dev/tty') 'install.sh has sha256sum/shasum, wget and /dev/tty fallbacks'
    Check ($sh.Contains('x86_64-unknown-linux-gnu') -and $sh.Contains('aarch64-apple-darwin') -and $sh.Contains('x86_64-apple-darwin') -and $sh -notmatch 'musl|aarch64-unknown-linux') 'install.sh knows the three targets of release.yml, and no other'
    Check ($ps.Contains("'x86_64-pc-windows-msvc'")) 'install.ps1 knows the Windows target of release.yml'
    # Each script starts the entry that the archives of its platforms hold.
    $unixEntry=@($targets | Where-Object {$_.Key -cne 'windows'} | ForEach-Object {$_.Entry} | Select-Object -Unique)
    $winEntry=($targets | Where-Object {$_.Key -ceq 'windows'}).Entry
    Check ($unixEntry.Count -eq 1 -and $sh.Contains('$TMP_DIR/'+$unixEntry[0]+'" setup')) 'install.sh starts the entry that each tar.gz holds'
    Check ($ps.Contains("Join-Path `$temp '$winEntry'")) 'install.ps1 starts the entry that the zip holds'
    # Default base URL is the GitHub release URL of the tag.
    $null=Write-RenderedBootstraps $tag $dl (Join-Path $root 'default')
    Check ([IO.File]::ReadAllText((Join-Path $root 'default/install.ps1')).Contains("'https://github.com/norandom/ragflow-mcp/releases/download/$tag'")) 'default base URL is the GitHub release download URL'
    # Refusals: each names what it could not fill and leaves no partial output.
    Check (Rejects {Write-RenderedBootstraps $tag (Join-Path $root 'nowhere') (Join-Path $root 'x1')}) 'missing archives are refused'
    Check (-not (Test-Path (Join-Path $root 'x1'))) 'refusal leaves no partial output'
    $partial=Join-Path $root 'partial';Copy-Item $dl $partial -Recurse
    Remove-Item (Join-Path $partial "ragflow-claude-mcp-1.2.3-aarch64-apple-darwin.tar.gz")
    $m=Refusal {Write-RenderedBootstraps $tag $partial (Join-Path $root 'x2')}
    Check ($m -and $m.Contains('SHA256_MACOS_AARCH64')) 'one missing hash is refused and named'
    foreach ($badUrl in @("http://x/'; rm -rf ~; '",'ftp://x/y','http://a b/c','https://x/y/',"http://x/`$(id)")) {
        Check (Rejects {Write-RenderedBootstraps $tag $dl (Join-Path $root 'x3') $badUrl}) "unsafe base URL refused: $badUrl"
    }
    foreach ($badTag in @('v1.2','1.2.3','v1.2.3-rc1','main','v01.2.3')) {
        Check (Rejects {Write-RenderedBootstraps $badTag $dl (Join-Path $root 'x4')}) "bad tag refused: $badTag"
    }
    $tpl=Join-Path $root 'tpl';New-Item -ItemType Directory -Path $tpl | Out-Null
    $realTpl=Get-BootstrapTemplateDirectory
    function Get-BootstrapTemplateDirectory {$tpl}
    foreach ($n in @('install.sh.tmpl','install.ps1.tmpl')) {Copy-Item (Join-Path $realTpl $n) (Join-Path $tpl $n)}
    Add-Content -LiteralPath (Join-Path $tpl 'install.sh.tmpl') -Value '# @@MYSTERY@@'
    $m=Refusal {Write-RenderedBootstraps $tag $dl (Join-Path $root 'x5') $base}
    Check ([bool]$m) 'unknown placeholder is refused'
    Check (-not (Test-Path (Join-Path $root 'x5'))) 'unknown placeholder leaves no output (not even install.ps1)'
    Check ($m.Contains('@@MYSTERY@@')) 'the unknown placeholder is named'
    Copy-Item (Join-Path $realTpl 'install.sh.tmpl') (Join-Path $tpl 'install.sh.tmpl') -Force
    Add-Content -LiteralPath (Join-Path $tpl 'install.sh.tmpl') -Value '# a stray @@ marker'
    Check (Rejects {Write-RenderedBootstraps $tag $dl (Join-Path $root 'x6') $base}) 'stray @@ is refused'
    # A template checked out with CRLF (Git on Windows) still renders LF-only.
    foreach ($n in @('install.sh.tmpl','install.ps1.tmpl')) {
        $crlf=[IO.File]::ReadAllText((Join-Path $realTpl $n)).Replace("`r`n","`n").Replace("`n","`r`n")
        [IO.File]::WriteAllText((Join-Path $tpl $n),$crlf)
    }
    $null=Write-RenderedBootstraps $tag $dl (Join-Path $root 'crlf') $base
    foreach ($name in @('install.sh','install.ps1')) {
        $bytes=[IO.File]::ReadAllBytes((Join-Path $root "crlf/$name"))
        Check ((@($bytes | Where-Object {$_ -eq 13}).Count) -eq 0 -and $bytes[0] -ne 0xEF) "$name rendered from a CRLF template is LF-only, without BOM"
    }
    function Get-BootstrapTemplateDirectory {Join-Path (Split-Path -Parent $PSScriptRoot) 'deploy/bootstrap'}
    Write-Host "ok: fixtures and renderer ($($script:Checks) checks)"

    # ---- variants: wrong hash, 404 -----------------------------------------
    $zeros='0'*64
    $winHash=(Get-FileHash -LiteralPath (Join-Path $dl "ragflow-claude-mcp-1.2.3-x86_64-pc-windows-msvc.zip") -Algorithm SHA256).Hash.ToLowerInvariant()
    Copy-Item (Join-Path $site 'ok/*') (Join-Path $site 'badhash')
    foreach ($t in (Get-BootstrapTargets $tag)) {
        $h=(Get-FileHash -LiteralPath (Join-Path $dl $t.Archive) -Algorithm SHA256).Hash.ToLowerInvariant()
        foreach ($n in @('install.sh','install.ps1')) {
            $f=Join-Path $site "badhash/$n"
            [IO.File]::WriteAllText($f,[IO.File]::ReadAllText($f).Replace($h,$zeros),$utf8)
        }
    }
    $null=Write-RenderedBootstraps $tag $dl (Join-Path $site 'missing') "http://127.0.0.1:$port/dl/nope"

    # ---- Windows: irm | iex under pwsh 7 and powershell 5.1 -----------------
    # Runs `irm <variant>/install.ps1 | iex` in a fresh shell. TEMP points at a private folder of the
    # run, so "the temporary folder is removed" sees exactly what the installer left behind.
    function Invoke-Installer([string]$Shell,[string]$Variant,[int]$FakeExit,[string]$Pre,[string]$PathPrefix) {
        $ErrorActionPreference='Continue'   # Windows PowerShell 5.1 turns native stderr into errors under Stop
        $work=Join-Path $root ('run-'+[guid]::NewGuid().ToString('N'));$tmp=Join-Path $work 'tmp'
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        $set=@{TEMP=$tmp;TMP=$tmp;FAKE_LOG=(Join-Path $work 'fake');FAKE_EXIT="$FakeExit"}
        if ($PathPrefix) {$set['PATH']="$PathPrefix;$env:PATH"}
        $old=@{};foreach ($k in $set.Keys) {$old[$k]=[Environment]::GetEnvironmentVariable($k);[Environment]::SetEnvironmentVariable($k,$set[$k])}
        $before=@(Read-ServerLines).Count
        try {
            if (-not $Pre) {$Pre='$null'}
            # Only single quotes inside: the command line survives every way a shell quotes its arguments.
            $cmd="$Pre; try { irm 'http://127.0.0.1:$port/$Variant/install.ps1' | iex } catch { Write-Host ('CAUGHT: '+`$_.Exception.Message) }; exit `$LASTEXITCODE"
            $out=@(& $Shell -NoProfile -NonInteractive -Command $cmd 2>&1 | ForEach-Object {"$_"})
            $code=$LASTEXITCODE
        } finally {foreach ($k in $old.Keys) {[Environment]::SetEnvironmentVariable($k,$old[$k])}}
        return [pscustomobject]@{Code=$code;Out=($out -join "`n");Dir=$work;Tmp=$tmp;Requests=@(@(Read-ServerLines) | Select-Object -Skip $before)}
    }
    if (-not $onWindows -or $SkipWindows) {
        Write-Host "SKIP: no Windows checks (platform $([Environment]::OSVersion.Platform), SkipWindows=$SkipWindows)"
    } else {
        $shells=@()
        if (Get-Command pwsh -ErrorAction SilentlyContinue) {$shells+=,@('pwsh 7','pwsh')} else {Write-Host 'SKIP: pwsh not installed'}
        $shells+=,@('powershell 5.1','powershell.exe')
        $shim=Join-Path $root 'shim';New-Item -ItemType Directory -Path $shim | Out-Null
        [IO.File]::WriteAllText((Join-Path $shim 'tar.cmd'),"@echo off`r`necho called> `"%FAKE_LOG%.tarcalled`"`r`n")
        $zipRequest='GET /dl/'+[regex]::Escape("$tag/ragflow-claude-mcp-1.2.3-x86_64-pc-windows-msvc.zip")
        foreach ($entry in $shells) {
            $label=$entry[0];$exe=$entry[1]
            $start=$script:Checks
            foreach ($code in @(0,7)) {
                $r=Invoke-Installer $exe 'ok' $code '' $shim
                Check ($r.Code -eq $code) "$label passes exit code $code through (got $($r.Code)): $($r.Out)"
                Check ((Test-Path "$($r.Dir)/fake.args") -and ([IO.File]::ReadAllText("$($r.Dir)/fake.args") -ceq "setup`n--bootstrap`n$tag`n")) "$label calls exactly 'setup --bootstrap $tag'"
                Check ((Test-Path "$($r.Dir)/fake.self") -and ([IO.File]::ReadAllText("$($r.Dir)/fake.self").StartsWith($r.Tmp,[StringComparison]::OrdinalIgnoreCase))) "$label ran setup from the temp folder"
                Check (-not (Test-Path "$($r.Dir)/fake.tarcalled")) "$label never calls tar"
                Check (@(Get-ChildItem $r.Tmp -Force).Count -eq 0) "$label removed its temp folder (exit $code)"
                Check ($r.Out -match 'SHA-256 matches' -and $r.Out -match 'Installing ragflow-claude-mcp') "$label tells the user what it does and that it checked"
                Check (($r.Requests -join "`n") -match $zipRequest) "$label requested the Windows zip"
            }
            $r=Invoke-Installer $exe 'badhash' 0 '' $shim
            Check ($r.Code -eq 1) "$label hash mismatch exits with code 1 (got $($r.Code))"
            Check (-not (Test-Path "$($r.Dir)/fake.args")) "$label hash mismatch never runs setup"
            Check ($r.Out.Contains("expected SHA-256: $zeros") -and $r.Out -match "actual SHA-256:\s+$winHash") "$label hash mismatch shows expected and actual"
            Check ($r.Out -match 'Nothing was installed or changed') "$label hash mismatch says nothing changed"
            Check (@(Get-ChildItem $r.Tmp -Force).Count -eq 0) "$label hash mismatch removed the temp folder"
            $r=Invoke-Installer $exe 'missing' 0 '' $shim
            Check ($r.Code -eq 1 -and $r.Out -match 'download failed' -and $r.Out -match 'Nothing was installed') "$label 404 gives a plain message and exit code 1"
            Check (-not (Test-Path "$($r.Dir)/fake.args")) "$label 404 never runs setup"
            Check (@(Get-ChildItem $r.Tmp -Force).Count -eq 0) "$label 404 removed the temp folder"
            $r=Invoke-Installer $exe 'ok' 0 '$env:PROCESSOR_ARCHITECTURE=''ARM64''; $env:PROCESSOR_ARCHITEW6432=$null' $shim
            $archReq=@($r.Requests | Where-Object {$_ -match 'GET /dl/'})
            Check ($r.Code -eq 1 -and $r.Out -match 'does not have a download' -and $archReq.Count -eq 0) "$label unsupported CPU says so and downloads nothing"
            Check (-not (Test-Path "$($r.Dir)/fake.args") -and @(Get-ChildItem $r.Tmp -Force).Count -eq 0) "$label unsupported CPU changes nothing"
            Write-Host "ok: $label through irm | iex ($($script:Checks-$start) checks)"
        }
    }

    # ---- POSIX: sh, bash, dash (the system shells on Linux and macOS; Git Bash on Windows) ----
    $ErrorActionPreference='Continue'   # the shells under test write to stderr on purpose
    if ($SkipPosix) {Write-Host 'SKIP: POSIX checks skipped'}
    elseif ($onWindows -and -not $PosixShells) {
        Write-Host 'SKIP: POSIX checks on Windows run only with -PosixShells (Git Bash fails one fork in a hundred on some machines, and the runner needs several hundred); Linux and macOS run them by default'
    }
    elseif ($onWindows) {
        $gitCmd=Get-Command git -ErrorAction SilentlyContinue
        $gitBash=if ($gitCmd) {Join-Path (Split-Path -Parent (Split-Path -Parent $gitCmd.Source)) 'bin/bash.exe'} else {$null}
        if ($gitBash -and -not (Test-Path $gitBash)) {$gitBash=$null}
        if (-not $gitBash) {Write-Host 'SKIP: no Git Bash; POSIX checks not run'}
        else {
            function Get-BashLine([string]$Command) {   # retries Git Bash fork flakes
                for ($i=0;$i -lt 10;$i++) {
                    $o=@(& $gitBash -c $Command 2>$null | ForEach-Object {"$_"})
                    if ($LASTEXITCODE -eq 0 -and $o.Count) {return $o[0].Trim()}
                    Start-Sleep -Milliseconds 300
                }
                return ''
            }
            $sitePosix=Get-BashLine "cygpath -u '$site'"
            $rootPosix=Get-BashLine "cygpath -u '$root'"
            $runner=Get-BashLine "cygpath -u '$(Join-Path $PSScriptRoot 'test-bootstrap-sh.sh')'"
            foreach ($shellName in $PosixShells) {
                if ((Get-BashLine "command -v $shellName >/dev/null 2>&1 && echo yes") -ne 'yes') {Write-Host "SKIP: $shellName not available";continue}
                # TMPDIR keeps the folder of the runner below $root. The runner itself is POSIX sh; the
                # shell under test runs install.sh. Git Bash forks sometimes fail with 'Resource
                # temporarily unavailable' (cygheap child_copy); that is the host, not the script, so retry.
                for ($attempt=1;$attempt -le 10;$attempt++) {
                    $result=@(& $gitBash -c "TMPDIR='$rootPosix' sh '$runner' $shellName '$sitePosix' $port" 2>&1 | ForEach-Object {"$_"})
                    $code=$LASTEXITCODE
                    if ($code -eq 0 -or -not ($result -match 'child_copy|fork: retry|dofork')) {break}
                    Write-Host "  (Git Bash fork failure, retrying $attempt)"
                }
                $result | Where-Object {$_ -notmatch 'child_copy|dofork'} | ForEach-Object {Write-Host "  $_"}
                Check ($code -eq 0) "POSIX checks pass under $shellName"
            }
        }
    } else {
        if (-not $PosixShells) {$PosixShells=@('sh','bash','dash')}
        $runner=Join-Path $PSScriptRoot 'test-bootstrap-sh.sh'
        foreach ($shellName in $PosixShells) {
            if (-not (Get-Command $shellName -ErrorAction SilentlyContinue)) {Write-Host "SKIP: $shellName not available";continue}
            $result=@(& $shellName $runner $shellName $site $port 2>&1 | ForEach-Object {"$_"})
            $result | ForEach-Object {Write-Host "  $_"}
            Check ($LASTEXITCODE -eq 0) "POSIX checks pass under $shellName"
        }
    }
    $ErrorActionPreference='Stop'
}
finally {
    if ($server) {
        # The server ends by itself when the stop file appears (a blocked GetContext() takes two minutes to stop).
        try {[IO.File]::WriteAllText($stopPath,'')} catch {}
        if ($server.State -eq 'Running') {$server | Wait-Job -Timeout 15 | Out-Null}
        if ($server.State -eq 'Running') {Stop-Job $server -ErrorAction SilentlyContinue | Out-Null}
        Remove-Job $server -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 200
    for ($i=0;$i -lt 40 -and (Test-Path -LiteralPath $root);$i++) {
        Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $root) {Start-Sleep -Milliseconds 250}
    }
    if (Test-Path -LiteralPath $root) {Write-Host "Could not remove the folder of the test: $root"}
    else {Write-Host "Removed the folder of the test and its background job: $root"}
}
if ($script:Failures.Count) {Write-Host "$($script:Failures.Count) of $($script:Checks) checks FAILED";exit 1}
Write-Host "PASS: bootstraps render, verify, stop cleanly and pass setup's exit code ($($script:Checks) checks)"
exit 0   # explicit: $LASTEXITCODE still holds the code of the last child shell (1 when it refused)
