<#
.SYNOPSIS
    Git-source updater for a user-local 4nd3r_4r_sp3ll Windows installation.

.DESCRIPTION
    Checks for updates, fast-forwards the source git checkout (never force-pulling,
    resetting, or stashing), rebuilds vpaint-app in release mode, and swaps the
    installed vpaint.exe safely (even while 4nd3r_4r_sp3ll is running). Settings in
    %APPDATA%\vpaint\settings.json are never read or modified.

.EXAMPLE
    .\update.ps1 -Check
    .\update.ps1 -Check -NoPull
    .\update.ps1
    .\update.ps1 -NoPull
    .\update.ps1 -FullRelease
    .\update.ps1 -PruneCache
    .\update.ps1 -Rollback
    .\update.ps1 -Run
#>
[CmdletBinding()]
param(
    [switch]$Check,
    [switch]$NoPull,
    [switch]$Force,
    [switch]$FullRelease,
    [switch]$PruneCache,
    [switch]$Rollback,
    [switch]$Run,
    [string]$Prefix = '',
    [string]$Source = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Fail {
    param(
        [string]$Message,
        [int]$ExitCode = 1
    )
    [Console]::Error.WriteLine("Error: $Message")
    exit $ExitCode
}

function Assert-NotAdministrator {
    try {
        $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
        $principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
        if ($principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)) {
            Fail 'Refusing to run as Administrator. 4nd3r_4r_sp3ll installs user-local.'
        }
    } catch {
        # Non-Windows PowerShell hosts do not expose WindowsPrincipal; ignore there.
    }
}

function Format-RedactedText {
    param([string]$Text)
    if ([string]::IsNullOrEmpty($Text)) {
        return ''
    }
    $redacted = [regex]::Replace($Text, '([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@\s]+@', '$1[redacted]@')
    $redacted = [regex]::Replace($redacted, '(ghp_|github_pat_|gho_|ghu_|ghs_|ghr_|glpat-)[A-Za-z0-9_]+', '$1[redacted]')
    return $redacted
}

function Assert-NoReparsePoint {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) {
        Fail 'Refusing empty path.'
    }
    if (Test-Path -LiteralPath $Path) {
        $attrs = [System.IO.File]::GetAttributes($Path)
        if (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            Fail "Refusing to follow symlink or junction: '$Path'."
        }
    }
}

function Assert-SafeBuildProfile {
    param([string]$ProfileName)
    if ($ProfileName -ne 'release' -and $ProfileName -ne 'release-fast') {
        Fail "Refusing unsupported build profile '$ProfileName' (allowed: release, release-fast)." 2
    }
}

function Get-FileSha256 {
    param([string]$Path)
    Assert-NoReparsePoint -Path $Path
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    $hash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -match '^[0-9a-f]{64}$') {
        return $hash
    }
    return $null
}

$script:UpdateLockDir = $null
function Acquire-UpdateLock {
    param([string]$InstallDir)
    Assert-NoReparsePoint -Path $InstallDir
    if (-not (Test-Path -LiteralPath $InstallDir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    }
    $lockDir = Join-Path $InstallDir '.update.lockdir'
    Assert-NoReparsePoint -Path $lockDir
    if (Test-Path -LiteralPath $lockDir -PathType Leaf) {
        Fail "Lock path exists and is not a directory: '$lockDir'."
    }
    try {
        New-Item -ItemType Directory -Path $lockDir -ErrorAction Stop | Out-Null
    } catch {
        Fail "Another update appears to be in progress. If no update is running, remove the empty directory '$lockDir' and retry."
    }
    $script:UpdateLockDir = $lockDir
}

function Release-UpdateLock {
    if (-not [string]::IsNullOrWhiteSpace($script:UpdateLockDir) -and
        (Test-Path -LiteralPath $script:UpdateLockDir -PathType Container)) {
        $attrs = [System.IO.File]::GetAttributes($script:UpdateLockDir)
        if (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
            Remove-Item -LiteralPath $script:UpdateLockDir -Force -ErrorAction SilentlyContinue
        }
    }
    $script:UpdateLockDir = $null
}

function Test-PathIsInside {
    param(
        [string]$Child,
        [string]$Parent
    )
    if ([string]::IsNullOrEmpty($Child) -or [string]::IsNullOrEmpty($Parent)) {
        return $false
    }
    $childNorm = $Child.Replace('/', '\').TrimEnd('\')
    $parentNorm = $Parent.Replace('/', '\').TrimEnd('\')
    if ([string]::Equals($childNorm, $parentNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $true
    }
    return $childNorm.StartsWith(($parentNorm + '\'), [System.StringComparison]::OrdinalIgnoreCase)
}

function Resolve-SafePrefix {
    param([string]$RawPrefix)
    if ([string]::IsNullOrWhiteSpace($RawPrefix)) {
        Fail 'Refusing empty or whitespace installation prefix.' 2
    }
    if ($RawPrefix -match '[\r\n]') {
        Fail 'Refusing unsafe installation prefix containing newline characters.' 2
    }
    if ($RawPrefix.IndexOf('settings.json', [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        Fail 'Refusing unsafe installation prefix containing settings.json.' 2
    }
    try {
        $full = [System.IO.Path]::GetFullPath($RawPrefix)
    } catch {
        Fail "Invalid installation prefix '$RawPrefix': $($_.Exception.Message)" 2
    }
    $root = [System.IO.Path]::GetPathRoot($full)
    $normalized = $full.TrimEnd('\', '/')
    $normRoot = if ([string]::IsNullOrEmpty($root)) { '' } else { $root.TrimEnd('\', '/') }
    if ([string]::IsNullOrWhiteSpace($normalized) -or
        [string]::Equals($normalized, $normRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        Fail "Refusing unsafe installation prefix (drive root): '$full'." 2
    }
    Assert-NoReparsePoint -Path $normalized
    if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) {
        $settingsDir = [System.IO.Path]::GetFullPath((Join-Path $env:APPDATA 'vpaint')).TrimEnd('\', '/')
        if (Test-PathIsInside -Child $normalized -Parent $settingsDir) {
            Fail "Refusing to use a prefix inside the settings directory ('$settingsDir')." 2
        }
    }
    return $normalized
}

function Read-TrimmedFile {
    param([string]$Path)
    Assert-NoReparsePoint -Path $Path
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    $content = [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
    $trimmed = $content.TrimStart([char]0xFEFF).Trim()
    if ([string]::IsNullOrEmpty($trimmed)) {
        return $null
    }
    return $trimmed
}

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Content
    )
    Assert-NoReparsePoint -Path $Path
    $encoding = New-Object System.Text.UTF8Encoding $false
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
}

function Write-StatusReport {
    param(
        [string]$InstalledCommit,
        [string]$SourceCommit,
        [string]$UpstreamCommit,
        [string]$SourceState,
        [string]$Status,
        [string]$CommitsBehind = 'unknown'
    )
    Write-Output "installed_commit: $InstalledCommit"
    Write-Output "source_commit: $SourceCommit"
    Write-Output "upstream_commit: $UpstreamCommit"
    Write-Output "source_state: $SourceState"
    Write-Output "commits_behind: $CommitsBehind"
    Write-Output "status: $Status"
}

function Invoke-GitCapture {
    param(
        [string]$RepoDir,
        [string[]]$GitArgs,
        [switch]$NoPrompt
    )
    $prevPref = $ErrorActionPreference
    $prevPrompt = $env:GIT_TERMINAL_PROMPT
    $ErrorActionPreference = 'Continue'
    try {
        if ($NoPrompt) {
            $env:GIT_TERMINAL_PROMPT = '0'
        }
        $output = & git -C $RepoDir @GitArgs 2>$null
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
        if ($NoPrompt) {
            $env:GIT_TERMINAL_PROMPT = $prevPrompt
        }
    }
    $lines = if ($null -eq $output) { @() } else { @($output) }
    return [pscustomobject]@{
        ExitCode = $code
        Lines    = $lines
    }
}

function Invoke-GitWithErr {
    param(
        [string]$RepoDir,
        [string[]]$GitArgs,
        [switch]$NoPrompt
    )
    $prevPref = $ErrorActionPreference
    $prevPrompt = $env:GIT_TERMINAL_PROMPT
    $ErrorActionPreference = 'Continue'
    try {
        if ($NoPrompt) {
            $env:GIT_TERMINAL_PROMPT = '0'
        }
        $output = & git -C $RepoDir @GitArgs 2>&1 | ForEach-Object { [string]$_ }
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
        if ($NoPrompt) {
            $env:GIT_TERMINAL_PROMPT = $prevPrompt
        }
    }
    $text = if ($null -eq $output) { '' } else { @($output) -join "`n" }
    return [pscustomobject]@{
        ExitCode = $code
        Output   = $text
    }
}

function Assert-GitCheckout {
    param([string]$RepoDir)
    $gitCmd = Get-Command git -ErrorAction SilentlyContinue
    if ($null -eq $gitCmd) {
        Fail 'git was not found in PATH.'
    }
    if (-not (Test-Path -LiteralPath (Join-Path $RepoDir '.git'))) {
        Fail "Source directory '$RepoDir' is not a git checkout."
    }
    $inside = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-parse', '--is-inside-work-tree')
    if ($inside.ExitCode -ne 0 -or (($inside.Lines | Select-Object -First 1) -as [string]) -ne 'true') {
        Fail "Source directory '$RepoDir' is not a git work tree."
    }
    $bare = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-parse', '--is-bare-repository')
    if ($bare.ExitCode -ne 0 -or (($bare.Lines | Select-Object -First 1) -as [string]) -eq 'true') {
        Fail "Source directory '$RepoDir' is a bare repository and cannot be updated."
    }
}

function Test-DirtyWorktree {
    param([string]$RepoDir)
    $status = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('status', '--porcelain', '--untracked-files=normal')
    if ($status.ExitCode -ne 0) {
        Fail 'Could not inspect git working tree status.'
    }
    $nonEmpty = @($status.Lines | Where-Object { -not [string]::IsNullOrWhiteSpace([string]$_) })
    return $nonEmpty.Count
}

function Assert-SafeRemoteUrl {
    param(
        [string]$RepoDir,
        [string]$RemoteName
    )
    $urlRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('remote', 'get-url', $RemoteName)
    if ($urlRes.ExitCode -ne 0) {
        Fail "Remote '$RemoteName' is not configured."
    }
    $url = ([string]($urlRes.Lines | Select-Object -First 1)).Trim()
    if ([string]::IsNullOrEmpty($url) -or
        ($url -match '[\r\n]') -or
        $url.StartsWith('-') -or
        $url.StartsWith('ext::', [System.StringComparison]::OrdinalIgnoreCase) -or
        $url.StartsWith('ext+', [System.StringComparison]::OrdinalIgnoreCase)) {
        Fail "Refusing unsafe remote URL for '$RemoteName'."
    }
    if ($url.StartsWith('http://', [System.StringComparison]::OrdinalIgnoreCase) -or
        $url.StartsWith('git://', [System.StringComparison]::OrdinalIgnoreCase)) {
        Fail "Refusing unencrypted remote URL for '$RemoteName'. Use https:// or ssh://."
    }
}

function Get-CommitsBehind {
    param(
        [string]$RepoDir,
        [string]$InstalledCommit,
        [psobject]$Comparison
    )
    $target = if ($Comparison.SourceState -eq 'behind' -and $Comparison.UpstreamCommit -ne 'none') {
        $Comparison.UpstreamCommit
    } else {
        $Comparison.SourceCommit
    }
    $base = if ($InstalledCommit -ne 'none') {
        $InstalledCommit
    } elseif ($Comparison.SourceState -eq 'behind') {
        $Comparison.SourceCommit
    } else {
        'none'
    }
    if ($base -eq 'none' -or $target -eq 'none') {
        return 'unknown'
    }
    if ($base -eq $target) {
        return '0'
    }
    $anc = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('merge-base', '--is-ancestor', $base, $target)
    if ($anc.ExitCode -ne 0) {
        return 'unknown'
    }
    $cnt = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-list', '--count', "$base..$target")
    if ($cnt.ExitCode -eq 0 -and $cnt.Lines.Count -gt 0) {
        $raw = ([string]($cnt.Lines | Select-Object -First 1)).Trim()
        if ($raw -match '^[0-9]+$') {
            return $raw
        }
    }
    return 'unknown'
}

function Get-BranchRemote {
    param([string]$RepoDir)
    $branchRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('symbolic-ref', '--quiet', '--short', 'HEAD')
    if ($branchRes.ExitCode -ne 0 -or $branchRes.Lines.Count -eq 0) {
        return $null
    }
    $branch = ([string]($branchRes.Lines | Select-Object -First 1)).Trim()
    $remoteRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('config', '--get', "branch.$branch.remote")
    if ($remoteRes.ExitCode -eq 0 -and $remoteRes.Lines.Count -gt 0) {
        $remote = ([string]($remoteRes.Lines | Select-Object -First 1)).Trim()
        if (-not [string]::IsNullOrWhiteSpace($remote)) {
            return $remote
        }
    }
    return 'origin'
}

function Get-GitComparison {
    param([string]$RepoDir)
    $headRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-parse', 'HEAD')
    $sourceCommit = 'none'
    if ($headRes.ExitCode -eq 0 -and $headRes.Lines.Count -gt 0) {
        $candidate = ([string]($headRes.Lines | Select-Object -First 1)).Trim().ToLowerInvariant()
        if ($candidate -match '^[0-9a-f]{40}$') {
            $sourceCommit = $candidate
        }
    }

    $upstreamCommit = 'none'
    $sourceState = 'unknown'

    $upRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-parse', '--verify', '--quiet', '@{u}^{commit}')
    if ($upRes.ExitCode -eq 0 -and $upRes.Lines.Count -gt 0) {
        $upCandidate = ([string]($upRes.Lines | Select-Object -First 1)).Trim().ToLowerInvariant()
        if ($upCandidate -match '^[0-9a-f]{40}$') {
            $upstreamCommit = $upCandidate
            $countRes = Invoke-GitCapture -RepoDir $RepoDir -GitArgs @('rev-list', '--left-right', '--count', 'HEAD...@{u}')
            if ($countRes.ExitCode -eq 0 -and $countRes.Lines.Count -gt 0) {
                $parts = ([string]($countRes.Lines | Select-Object -First 1)).Trim() -split '\s+'
                if ($parts.Count -eq 2) {
                    $ahead = 0
                    $behind = 0
                    if ([int]::TryParse($parts[0], [ref]$ahead) -and [int]::TryParse($parts[1], [ref]$behind)) {
                        if ($ahead -eq 0 -and $behind -eq 0) {
                            $sourceState = 'up-to-date'
                        } elseif ($ahead -eq 0 -and $behind -gt 0) {
                            $sourceState = 'behind'
                        } elseif ($ahead -gt 0 -and $behind -eq 0) {
                            $sourceState = 'ahead'
                        } elseif ($ahead -gt 0 -and $behind -gt 0) {
                            $sourceState = 'diverged'
                        }
                    }
                }
            }
        }
    }

    return [pscustomobject]@{
        SourceCommit   = $sourceCommit
        UpstreamCommit = $upstreamCommit
        SourceState    = $sourceState
    }
}

function Invoke-GitWithEmptyHooks {
    param(
        [string]$RepoDir,
        [string[]]$GitArgs,
        [int]$TimeoutSeconds = 180
    )
    $hooksDir = [System.IO.Path]::Combine(
        [System.IO.Path]::GetTempPath(),
        "vpaint-update-hooks-$([guid]::NewGuid().ToString('N'))"
    )
    New-Item -ItemType Directory -Force -Path $hooksDir | Out-Null
    try {
        $fullArgs = @(
            '-C', $RepoDir,
            '-c', "core.hooksPath=$hooksDir",
            '-c', 'core.fsmonitor=false',
            '-c', 'protocol.ext.allow=never'
        ) + $GitArgs
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = 'git'
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $psi.EnvironmentVariables['GIT_TERMINAL_PROMPT'] = '0'
        $escaped = foreach ($a in $fullArgs) {
            if ($a -match '[\s"]') { '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' } else { $a }
        }
        $psi.Arguments = $escaped -join ' '
        $proc = [System.Diagnostics.Process]::Start($psi)
        $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
        $stderrTask = $proc.StandardError.ReadToEndAsync()
        if (-not $proc.WaitForExit($TimeoutSeconds * 1000)) {
            try { $proc.Kill() } catch {}
            return [pscustomobject]@{
                ExitCode = 124
                Output   = "git timed out after $TimeoutSeconds seconds."
            }
        }
        $proc.WaitForExit()
        $combined = @($stdoutTask.Result, $stderrTask.Result) -join "`n"
        return [pscustomobject]@{
            ExitCode = $proc.ExitCode
            Output   = (Format-RedactedText -Text $combined.Trim())
        }
    } finally {
        Remove-Item -LiteralPath $hooksDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Get-InstalledCommit {
    param([string]$InstallDir)
    $raw = Read-TrimmedFile -Path (Join-Path $InstallDir 'installed-commit')
    if ($null -ne $raw -and $raw -match '^[0-9a-fA-F]{40}$') {
        return $raw.ToLowerInvariant()
    }
    return 'none'
}

function Move-AsideIfExists {
    param(
        [string]$Path,
        [string]$BackupPath
    )
    Assert-NoReparsePoint -Path $Path
    Assert-NoReparsePoint -Path $BackupPath
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }
    if (Test-Path -LiteralPath $BackupPath -PathType Leaf) {
        try {
            Remove-Item -LiteralPath $BackupPath -Force -ErrorAction Stop
        } catch {
            $staleBackup = "$BackupPath.old.$(Get-Date -Format 'yyyyMMddHHmmssfff')"
            Move-Item -LiteralPath $BackupPath -Destination $staleBackup -Force -ErrorAction Stop
        }
    }
    Move-Item -LiteralPath $Path -Destination $BackupPath -Force -ErrorAction Stop
    return $true
}

function Start-InstalledApp {
    param([string]$InstallDir)
    Assert-NoReparsePoint -Path $InstallDir
    $exePath = Join-Path $InstallDir 'vpaint.exe'
    Assert-NoReparsePoint -Path $exePath
    if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
        Fail "Cannot launch: '$exePath' was not found."
    }
    Start-Process -FilePath $exePath -WorkingDirectory $InstallDir | Out-Null
}

# Refuse running elevated as Administrator.
Assert-NotAdministrator

# Validate mutually exclusive options.
if ($Rollback -and ($Check -or $NoPull -or $Force -or $FullRelease -or $PruneCache)) {
    Fail '-Rollback cannot be combined with -Check, -NoPull, -Force, -FullRelease, or -PruneCache.' 2
}
if ($Check -and ($Force -or $FullRelease -or $PruneCache)) {
    Fail '-Check cannot be combined with -Force, -FullRelease, or -PruneCache.' 2
}
if ($Check -and $Run) {
    Fail '-Check cannot be combined with -Run.' 2
}

# Resolve and validate Prefix.
if ($PSBoundParameters.ContainsKey('Prefix')) {
    $ResolvedPrefix = Resolve-SafePrefix -RawPrefix $Prefix
} elseif (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'vpaint.exe') -PathType Leaf) {
    $ResolvedPrefix = Resolve-SafePrefix -RawPrefix $PSScriptRoot
} else {
    $defaultPrefix = if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        ''
    } else {
        Join-Path $env:LOCALAPPDATA 'Programs\vpaint'
    }
    $ResolvedPrefix = Resolve-SafePrefix -RawPrefix $defaultPrefix
}

# Handle -Rollback without requiring git or the source checkout.
if ($Rollback) {
    Acquire-UpdateLock -InstallDir $ResolvedPrefix
    try {
        $exePath = Join-Path $ResolvedPrefix 'vpaint.exe'
        $prevExe = Join-Path $ResolvedPrefix 'vpaint.exe.prev'
        $rollbackExe = Join-Path $ResolvedPrefix 'vpaint.exe.rollback'
        $commitPath = Join-Path $ResolvedPrefix 'installed-commit'
        $prevCommitPath = Join-Path $ResolvedPrefix 'installed-commit.prev'
        $rollbackCommitPath = Join-Path $ResolvedPrefix 'installed-commit.rollback'
        $shaPath = Join-Path $ResolvedPrefix 'installed-binary.sha256'
        $prevShaPath = Join-Path $ResolvedPrefix 'installed-binary.sha256.prev'

        foreach ($p in @($exePath, $prevExe, $rollbackExe, $commitPath, $prevCommitPath, $shaPath, $prevShaPath)) {
            Assert-NoReparsePoint -Path $p
        }

        if (-not (Test-Path -LiteralPath $prevExe -PathType Leaf)) {
            Fail "No previous binary backup found at '$prevExe'."
        }

        if (Test-Path -LiteralPath $prevShaPath -PathType Leaf) {
            $expectedSha = Read-TrimmedFile -Path $prevShaPath
            if ($null -eq $expectedSha -or -not ($expectedSha -match '^[0-9a-fA-F]{64}$')) {
                Fail 'The previous binary checksum file is invalid; refusing to restore an unverified backup.'
            }
            $actualSha = Get-FileSha256 -Path $prevExe
            if ($null -eq $actualSha -or -not [string]::Equals($actualSha, $expectedSha, [System.StringComparison]::OrdinalIgnoreCase)) {
                Fail 'The previous binary does not match its recorded SHA-256 checksum; refusing rollback.'
            }
        }

        $movedCurrent = $false
        try {
            $movedCurrent = Move-AsideIfExists -Path $exePath -BackupPath $rollbackExe
            Move-Item -LiteralPath $prevExe -Destination $exePath -Force -ErrorAction Stop
        } catch {
            if ($movedCurrent -and
                (Test-Path -LiteralPath $rollbackExe -PathType Leaf) -and
                -not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
                Move-Item -LiteralPath $rollbackExe -Destination $exePath -Force -ErrorAction SilentlyContinue
            }
            Fail "Rollback failed: $($_.Exception.Message)"
        }

        if (Test-Path -LiteralPath $prevCommitPath -PathType Leaf) {
            [void](Move-AsideIfExists -Path $commitPath -BackupPath $rollbackCommitPath)
            Move-Item -LiteralPath $prevCommitPath -Destination $commitPath -Force -ErrorAction Stop
        } elseif (Test-Path -LiteralPath $commitPath -PathType Leaf) {
            Remove-Item -LiteralPath $commitPath -Force -ErrorAction SilentlyContinue
        }

        if (Test-Path -LiteralPath $prevShaPath -PathType Leaf) {
            Move-Item -LiteralPath $prevShaPath -Destination $shaPath -Force -ErrorAction SilentlyContinue
        } elseif (Test-Path -LiteralPath $shaPath -PathType Leaf) {
            Remove-Item -LiteralPath $shaPath -Force -ErrorAction SilentlyContinue
        }

        $restoredCommit = Get-InstalledCommit -InstallDir $ResolvedPrefix
        Write-StatusReport -InstalledCommit $restoredCommit -SourceCommit 'none' -UpstreamCommit 'none' -SourceState 'unknown' -Status 'rolled-back'
    } finally {
        Release-UpdateLock
    }

    if ($Run) {
        Start-InstalledApp -InstallDir $ResolvedPrefix
    }
    exit 0
}

# Resolve and validate Source checkout.
$RawSource = ''
if ($PSBoundParameters.ContainsKey('Source') -and -not [string]::IsNullOrWhiteSpace($Source)) {
    $RawSource = $Source
} elseif (-not [string]::IsNullOrWhiteSpace($env:VPAINT_UPDATE_SOURCE)) {
    $RawSource = $env:VPAINT_UPDATE_SOURCE
} else {
    $recorded = Read-TrimmedFile -Path (Join-Path $ResolvedPrefix 'source-checkout')
    if ($null -ne $recorded) {
        $RawSource = ($recorded -split '[\r\n]')[0].Trim()
    } else {
        $RawSource = $PSScriptRoot
    }
}

if ([string]::IsNullOrWhiteSpace($RawSource) -or ($RawSource -match '[\r\n]')) {
    Fail 'Invalid or missing source checkout path.'
}
try {
    $ResolvedSource = [System.IO.Path]::GetFullPath($RawSource)
} catch {
    Fail "Invalid source checkout path '$RawSource': $($_.Exception.Message)"
}
if (-not (Test-Path -LiteralPath $ResolvedSource -PathType Container)) {
    Fail "Source checkout directory does not exist: '$ResolvedSource'."
}

Assert-GitCheckout -RepoDir $ResolvedSource

$InstalledCommit = Get-InstalledCommit -InstallDir $ResolvedPrefix
$ExePath = Join-Path $ResolvedPrefix 'vpaint.exe'

if ($Check) {
    if (-not $NoPull) {
        $remote = Get-BranchRemote -RepoDir $ResolvedSource
        if ($null -ne $remote) {
            Assert-SafeRemoteUrl -RepoDir $ResolvedSource -RemoteName $remote
            $fetchRes = Invoke-GitWithEmptyHooks -RepoDir $ResolvedSource -GitArgs @('fetch', '--no-tags', $remote)
            if ($fetchRes.ExitCode -ne 0) {
                Fail "git fetch $remote failed: $($fetchRes.Output)"
            }
        }
    }
    $cmp = Get-GitComparison -RepoDir $ResolvedSource
    $behindCount = Get-CommitsBehind -RepoDir $ResolvedSource -InstalledCommit $InstalledCommit -Comparison $cmp
    $hasExe = Test-Path -LiteralPath $ExePath -PathType Leaf
    if (-not $hasExe -or
        $InstalledCommit -eq 'none' -or
        $InstalledCommit -ne $cmp.SourceCommit -or
        $cmp.SourceState -eq 'behind') {
        $status = 'update-available'
    } else {
        $status = 'up-to-date'
    }
    Write-StatusReport -InstalledCommit $InstalledCommit -SourceCommit $cmp.SourceCommit -UpstreamCommit $cmp.UpstreamCommit -SourceState $cmp.SourceState -Status $status -CommitsBehind $behindCount
    exit 0
}

# Real update: refuse dirty working tree.
$dirtyCount = Test-DirtyWorktree -RepoDir $ResolvedSource
if ($dirtyCount -gt 0) {
    Fail "Working tree has $dirtyCount non-ignored local change(s). Refusing to update so local changes are not discarded, stashed, or misrepresented. Commit or remove the changes and retry."
}

$runningUpdaterSha = Get-FileSha256 -Path $PSCommandPath

if (-not $NoPull) {
    $remote = Get-BranchRemote -RepoDir $ResolvedSource
    if ($null -eq $remote) {
        Fail 'Detached HEAD. Check out a branch before updating (this updater will not create or reset a branch).'
    }
    Assert-SafeRemoteUrl -RepoDir $ResolvedSource -RemoteName $remote
    $pullRes = Invoke-GitWithEmptyHooks -RepoDir $ResolvedSource -GitArgs @('pull', '--ff-only')
    if ($pullRes.ExitCode -ne 0) {
        Fail "git pull --ff-only failed (no reset, rebase, or stash was performed): $($pullRes.Output)"
    }
    # If git pull updated update.ps1, re-exec the fresh checkout copy so fixes apply immediately.
    $checkoutUpdater = Join-Path $ResolvedSource 'update.ps1'
    if (Test-Path -LiteralPath $checkoutUpdater -PathType Leaf) {
        $newUpdaterSha = Get-FileSha256 -Path $checkoutUpdater
        $reexecCount = 0
        [void][int]::TryParse($env:VPAINT_UPDATE_REEXEC_COUNT, [ref]$reexecCount)
        if ($null -ne $newUpdaterSha -and $newUpdaterSha -ne $runningUpdaterSha) {
            if ($reexecCount -ge 2) {
                Fail 'update.ps1 still differs after restarting the updater. Refusing to continue with a stale updater body.'
            }
            Write-Output '[update] Restarting with the checkout updater so the current update.ps1 runs.'
            $env:VPAINT_UPDATE_REEXEC_COUNT = [string]($reexecCount + 1)
            $reexecArgs = @{
                NoPull = $true
                Prefix = $ResolvedPrefix
                Source = $ResolvedSource
            }
            if ($Force) { $reexecArgs['Force'] = $true }
            if ($FullRelease) { $reexecArgs['FullRelease'] = $true }
            if ($PruneCache) { $reexecArgs['PruneCache'] = $true }
            if ($Run) { $reexecArgs['Run'] = $true }
            & $checkoutUpdater @reexecArgs
            exit $LASTEXITCODE
        }
    }
}

$cmp = Get-GitComparison -RepoDir $ResolvedSource
if ($cmp.SourceCommit -eq 'none') {
    Fail 'Could not determine source git HEAD commit.'
}

function Test-LldLinkWorks {
    if ($null -eq (Get-Command lld-link -ErrorAction SilentlyContinue)) {
        return $false
    }
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $null = & lld-link --version 2>$null
        return ($LASTEXITCODE -eq 0)
    } catch {
        return $false
    } finally {
        $ErrorActionPreference = $prevPref
    }
}

function Initialize-CargoBuildEnv {
    if ([string]::IsNullOrWhiteSpace($env:RUSTC_WRAPPER) -and
        $null -ne (Get-Command sccache -ErrorAction SilentlyContinue)) {
        $env:RUSTC_WRAPPER = 'sccache'
        Write-Output '[update] Build cache: sccache'
    }
    if (-not [string]::IsNullOrWhiteSpace($env:VPAINT_NO_FAST_LINKER)) {
        return
    }
    $existingFlags = if ($null -eq $env:RUSTFLAGS) { '' } else { $env:RUSTFLAGS }
    if ($existingFlags -match 'linker=' -or
        -not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER)) {
        return
    }
    if (Test-LldLinkWorks) {
        $env:RUSTFLAGS = if ([string]::IsNullOrWhiteSpace($existingFlags)) {
            '-C linker=lld-link'
        } else {
            "$existingFlags -C linker=lld-link"
        }
        Write-Output '[update] Fast linker: lld-link'
    }
}

function Install-UpdatedFileSafe {
    param(
        [string]$Source,
        [string]$Destination
    )
    Assert-NoReparsePoint -Path $Source
    Assert-NoReparsePoint -Path $Destination
    $tmp = "$Destination.tmp"
    $prev = "$Destination.prev"
    Assert-NoReparsePoint -Path $tmp
    Assert-NoReparsePoint -Path $prev
    if (Test-Path -LiteralPath $tmp -PathType Leaf) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    }
    Copy-Item -LiteralPath $Source -Destination $tmp -Force
    $backedUp = $false
    try {
        # Rename-aside works even when vpaint.exe currently has plugin DLLs loaded
        # via LoadLibraryW or an MCP client has vpaint-mcp*.exe open.
        $backedUp = Move-AsideIfExists -Path $Destination -BackupPath $prev
        Move-Item -LiteralPath $tmp -Destination $Destination -Force -ErrorAction Stop
    } catch {
        if (Test-Path -LiteralPath $tmp -PathType Leaf) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        }
        if ($backedUp -and
            (Test-Path -LiteralPath $prev -PathType Leaf) -and
            -not (Test-Path -LiteralPath $Destination -PathType Leaf)) {
            Move-Item -LiteralPath $prev -Destination $Destination -Force -ErrorAction SilentlyContinue
        }
        throw
    }
}

function Invoke-CleanupStaleInstallLeftovers {
    param([string]$InstallDir)
    if (-not (Test-Path -LiteralPath $InstallDir -PathType Container)) {
        return
    }
    $removed = 0
    $candidates = @(
        'vpaint.exe.tmp',
        'vpaint-mcp.exe.tmp',
        'vpaint-mcp-live.exe.tmp',
        'vpaint-mcp.exe.prev',
        'vpaint-mcp-live.exe.prev',
        'vpaint-ai-sidecar.exe.prev',
        'update.ps1.tmp',
        'update.ps1.prev',
        'installed-commit.prev.tmp',
        'installed-binary.sha256.prev.tmp',
        'vpaint.exe.rollback',
        'installed-commit.rollback'
    )
    foreach ($name in $candidates) {
        $p = Join-Path $InstallDir $name
        if (Test-Path -LiteralPath $p -PathType Leaf) {
            Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path -LiteralPath $p -PathType Leaf)) {
                $removed++
            }
        }
    }
    # Clean up unlocked `*.prev.old.<timestamp>` files created by earlier running-binary swaps
    # (never touches `vpaint.exe.prev` or `installed-commit.prev` needed for `-Rollback`).
    $staleOldBackups = @(Get-ChildItem -LiteralPath $InstallDir -Filter '*.prev.old.*' -File -ErrorAction SilentlyContinue)
    foreach ($f in $staleOldBackups) {
        Remove-Item -LiteralPath $f.FullName -Force -ErrorAction SilentlyContinue
        if (-not (Test-Path -LiteralPath $f.FullName -PathType Leaf)) {
            $removed++
        }
    }
    $pluginsDir = Join-Path $InstallDir 'plugins'
    if (Test-Path -LiteralPath $pluginsDir -PathType Container) {
        $stalePluginFiles = @(
            Get-ChildItem -LiteralPath $pluginsDir -File -ErrorAction SilentlyContinue |
                Where-Object {
                    $_.Name.EndsWith('.tmp', [System.StringComparison]::OrdinalIgnoreCase) -or
                    $_.Name.EndsWith('.dll.prev', [System.StringComparison]::OrdinalIgnoreCase) -or
                    $_.Name -like '*.prev.old.*'
                }
        )
        foreach ($f in $stalePluginFiles) {
            Remove-Item -LiteralPath $f.FullName -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path -LiteralPath $f.FullName -PathType Leaf)) {
                $removed++
            }
        }
    }
    if ($removed -gt 0) {
        Write-Output "[update] Removed $removed orphaned temporary/backup file(s) from '$InstallDir'."
    }
}

function Invoke-PruneBuildCache {
    param(
        [string]$RepoDir,
        [string]$ActiveProfile,
        [bool]$Explicit = $false
    )
    Assert-SafeBuildProfile -ProfileName $ActiveProfile
    if (-not $Explicit -and -not [string]::IsNullOrWhiteSpace($env:VPAINT_KEEP_CACHE)) {
        return
    }
    $targetDir = Join-Path $RepoDir 'target'
    if (-not (Test-Path -LiteralPath $targetDir -PathType Container)) {
        return
    }
    $inactiveProfile = if ($ActiveProfile -eq 'release') { 'release-fast' } else { 'release' }
    $staleDays = if ($Explicit) { 7 } else { 14 }
    $didWork = $false
    $beforeBytes = (Get-ChildItem -LiteralPath $targetDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($null -eq $beforeBytes) { $beforeBytes = 0 }

    $inactiveDir = Join-Path $targetDir $inactiveProfile
    if (Test-Path -LiteralPath $inactiveDir -PathType Container) {
        $didWork = $true
        Remove-Item -LiteralPath $inactiveDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    $cutoff = (Get-Date).AddDays(-$staleDays)
    foreach ($sub in @('deps', 'incremental')) {
        $subDir = Join-Path (Join-Path $targetDir $ActiveProfile) $sub
        if (Test-Path -LiteralPath $subDir -PathType Container) {
            $staleFiles = @(Get-ChildItem -LiteralPath $subDir -Recurse -File -ErrorAction SilentlyContinue |
                Where-Object { $_.LastWriteTime -lt $cutoff })
            if ($staleFiles.Count -gt 0) {
                $didWork = $true
                $staleFiles | Remove-Item -Force -ErrorAction SilentlyContinue
            }
        }
    }
    $afterBytes = (Get-ChildItem -LiteralPath $targetDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($null -eq $afterBytes) { $afterBytes = 0 }
    $freedMb = if ($beforeBytes -gt $afterBytes) { [math]::Floor(($beforeBytes - $afterBytes) / 1MB) } else { 0 }
    if ($Explicit -or $didWork) {
        Write-Output "[update] Cleaned stale Cargo cache in target\ (freed ~${freedMb} MB; kept active $ActiveProfile cache)."
    }
}

$BuildProfile = if ($FullRelease) {
    'release'
} elseif (-not [string]::IsNullOrWhiteSpace($env:VPAINT_BUILD_PROFILE)) {
    $env:VPAINT_BUILD_PROFILE.Trim()
} else {
    'release-fast'
}
Assert-SafeBuildProfile -ProfileName $BuildProfile

if (-not $Force -and
    $InstalledCommit -ne 'none' -and
    $InstalledCommit -eq $cmp.SourceCommit -and
    (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
    Invoke-CleanupStaleInstallLeftovers -InstallDir $ResolvedPrefix
    Invoke-PruneBuildCache -RepoDir $ResolvedSource -ActiveProfile $BuildProfile -Explicit $PruneCache.IsPresent
    Write-StatusReport -InstalledCommit $InstalledCommit -SourceCommit $cmp.SourceCommit -UpstreamCommit $cmp.UpstreamCommit -SourceState $cmp.SourceState -Status 'up-to-date' -CommitsBehind '0'
    if ($Run) {
        Start-InstalledApp -InstallDir $ResolvedPrefix
    }
    exit 0
}

$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
if ($null -eq $cargoCmd) {
    Fail 'cargo was not found in PATH. Install Rust via rustup from https://rustup.rs and re-run this script.'
}

$buildArgs = @('build', '--locked')
if ($BuildProfile -eq 'release') {
    $buildArgs += '--release'
} else {
    $buildArgs += @('--profile', $BuildProfile)
}
$buildArgs += @('-p', 'vpaint-app')

# Rebuild MCP binaries and plugins too when they are already installed in the prefix
# so Windows updates don't leave stale MCP or plugin binaries behind.
$hasInstalledMcp = (Test-Path -LiteralPath (Join-Path $ResolvedPrefix 'vpaint-mcp.exe') -PathType Leaf) -or
    (Test-Path -LiteralPath (Join-Path $ResolvedPrefix 'vpaint-mcp-live.exe') -PathType Leaf)
if ($hasInstalledMcp) {
    $buildArgs += @('-p', 'vpaint-mcp')
}
$pluginsDest = Join-Path $ResolvedPrefix 'plugins'
if (Test-Path -LiteralPath $pluginsDest -PathType Container) {
    $buildArgs += @('-p', 'vpaint-plugin-sepia', '-p', 'vpaint-plugin-ascii-wake')
}

function Add-NasmToPathIfInstalled {
    if ($null -ne (Get-Command nasm -ErrorAction SilentlyContinue)) {
        return
    }
    $nasmDirs = @(
        (Join-Path $env:ProgramFiles 'NASM'),
        $(if (-not [string]::IsNullOrWhiteSpace(${env:ProgramFiles(x86)})) { Join-Path ${env:ProgramFiles(x86)} 'NASM' } else { '' }),
        $(if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { Join-Path $env:LOCALAPPDATA 'bin\NASM' } else { '' }),
        $(if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { Join-Path $env:LOCALAPPDATA 'Programs\NASM' } else { '' }),
        $(if (-not [string]::IsNullOrWhiteSpace($env:ProgramData)) { Join-Path $env:ProgramData 'chocolatey\bin' } else { '' })
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    foreach ($dir in $nasmDirs) {
        if (Test-Path -LiteralPath (Join-Path $dir 'nasm.exe') -PathType Leaf) {
            $env:PATH = "$dir;$env:PATH"
            Write-Output "[update] Found nasm in '$dir'."
            return
        }
    }
}

$prevPath = $env:PATH
$prevRustcWrapper = $env:RUSTC_WRAPPER
$prevRustFlags = $env:RUSTFLAGS
Write-Output "[update] Building ($BuildProfile)..."
Push-Location $ResolvedSource
try {
    Add-NasmToPathIfInstalled
    Initialize-CargoBuildEnv
    & cargo @buildArgs
    $buildExit = $LASTEXITCODE
} finally {
    Pop-Location
    $env:PATH = $prevPath
    $env:RUSTC_WRAPPER = $prevRustcWrapper
    $env:RUSTFLAGS = $prevRustFlags
}
if ($buildExit -ne 0) {
    Fail "cargo build failed with exit code $buildExit."
}

$BuildOutDir = Join-Path (Join-Path $ResolvedSource 'target') $BuildProfile
$BuiltExe = Join-Path $BuildOutDir 'vpaint.exe'
if (-not (Test-Path -LiteralPath $BuiltExe -PathType Leaf)) {
    Fail "Build completed but '$BuiltExe' was not found."
}

Acquire-UpdateLock -InstallDir $ResolvedPrefix
try {
    $TmpExe = "$ExePath.tmp"
    $PrevExe = "$ExePath.prev"
    $CommitPath = Join-Path $ResolvedPrefix 'installed-commit'
    $PrevCommitPath = "$CommitPath.prev"
    $ShaPath = Join-Path $ResolvedPrefix 'installed-binary.sha256'
    $PrevShaPath = "$ShaPath.prev"

    foreach ($p in @($ExePath, $TmpExe, $PrevExe, $CommitPath, $PrevCommitPath, $ShaPath, $PrevShaPath)) {
        Assert-NoReparsePoint -Path $p
    }

    if (Test-Path -LiteralPath $TmpExe -PathType Leaf) {
        Remove-Item -LiteralPath $TmpExe -Force -ErrorAction SilentlyContinue
    }
    Copy-Item -LiteralPath $BuiltExe -Destination $TmpExe -Force

    $backedUpExe = $false
    try {
        $backedUpExe = Move-AsideIfExists -Path $ExePath -BackupPath $PrevExe
        Move-Item -LiteralPath $TmpExe -Destination $ExePath -Force -ErrorAction Stop
    } catch {
        if (Test-Path -LiteralPath $TmpExe -PathType Leaf) {
            Remove-Item -LiteralPath $TmpExe -Force -ErrorAction SilentlyContinue
        }
        if ($backedUpExe -and
            (Test-Path -LiteralPath $PrevExe -PathType Leaf) -and
            -not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
            Move-Item -LiteralPath $PrevExe -Destination $ExePath -Force -ErrorAction SilentlyContinue
        }
        Fail "Failed to install new binary: $($_.Exception.Message)"
    }

    try {
        Install-UpdatedFileSafe -Source $BuiltExe -Destination (Join-Path $ResolvedPrefix 'vspell.exe')
    } catch {
        Write-Warning "Could not update 'vspell.exe' ($($_.Exception.Message)); vpaint.exe was updated."
    }

    # Sync updated MCP binaries and plugins safely via rename-aside so loaded DLLs or
    # running MCP processes never fail with Windows file-lock errors.
    foreach ($mcpExe in @('vpaint-mcp.exe', 'vpaint-mcp-live.exe')) {
        $builtMcp = Join-Path $BuildOutDir $mcpExe
        if (Test-Path -LiteralPath $builtMcp -PathType Leaf) {
            try {
                Install-UpdatedFileSafe -Source $builtMcp -Destination (Join-Path $ResolvedPrefix $mcpExe)
            } catch {
                Write-Warning "Could not update '$mcpExe' ($($_.Exception.Message)); vpaint.exe was updated."
            }
        }
    }
    if (Test-Path -LiteralPath $pluginsDest -PathType Container) {
        Assert-NoReparsePoint -Path $pluginsDest
        $pluginDlls = @(Get-ChildItem -LiteralPath $BuildOutDir -Filter 'vpaint_plugin_*.dll' -File -ErrorAction SilentlyContinue)
        foreach ($dll in $pluginDlls) {
            try {
                Install-UpdatedFileSafe -Source $dll.FullName -Destination (Join-Path $pluginsDest $dll.Name)
            } catch {
                Write-Warning "Could not update plugin '$($dll.Name)' ($($_.Exception.Message)); vpaint.exe was updated."
            }
        }
    }

    if (Test-Path -LiteralPath $CommitPath -PathType Leaf) {
        $tmpCommitPrev = "$PrevCommitPath.tmp"
        Copy-Item -LiteralPath $CommitPath -Destination $tmpCommitPrev -Force
        Move-Item -LiteralPath $tmpCommitPrev -Destination $PrevCommitPath -Force
    }
    if (Test-Path -LiteralPath $ShaPath -PathType Leaf) {
        $tmpShaPrev = "$PrevShaPath.tmp"
        Copy-Item -LiteralPath $ShaPath -Destination $tmpShaPrev -Force
        Move-Item -LiteralPath $tmpShaPrev -Destination $PrevShaPath -Force
    }

    $SourceUpdater = Join-Path $ResolvedSource 'update.ps1'
    $DestUpdater = Join-Path $ResolvedPrefix 'update.ps1'
    if (Test-Path -LiteralPath $SourceUpdater -PathType Leaf) {
        Assert-NoReparsePoint -Path $DestUpdater
        $normSourceUpdater = [System.IO.Path]::GetFullPath($SourceUpdater)
        $normDestUpdater = [System.IO.Path]::GetFullPath($DestUpdater)
        if (-not [string]::Equals($normSourceUpdater, $normDestUpdater, [System.StringComparison]::OrdinalIgnoreCase)) {
            $tmpUpdater = "$DestUpdater.tmp"
            Copy-Item -LiteralPath $SourceUpdater -Destination $tmpUpdater -Force
            Move-Item -LiteralPath $tmpUpdater -Destination $DestUpdater -Force
        }
    }

    $installedSha = Get-FileSha256 -Path $ExePath
    if ($null -ne $installedSha) {
        Write-Utf8NoBom -Path $ShaPath -Content $installedSha
    }
    Write-Utf8NoBom -Path $CommitPath -Content $cmp.SourceCommit
    Invoke-CleanupStaleInstallLeftovers -InstallDir $ResolvedPrefix
    Invoke-PruneBuildCache -RepoDir $ResolvedSource -ActiveProfile $BuildProfile -Explicit $PruneCache.IsPresent
    Write-StatusReport -InstalledCommit $cmp.SourceCommit -SourceCommit $cmp.SourceCommit -UpstreamCommit $cmp.UpstreamCommit -SourceState $cmp.SourceState -Status 'updated' -CommitsBehind '0'
} finally {
    Release-UpdateLock
}

if ($Run) {
    Start-InstalledApp -InstallDir $ResolvedPrefix
}
