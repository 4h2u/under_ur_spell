<#
.SYNOPSIS
    User-local 4nd3r_4r_sp3ll installer for Windows.

.DESCRIPTION
    Builds the release binary and plugins (unless -NoBuild is passed), installs
    them into -Prefix (default: %LOCALAPPDATA%\Programs\vpaint), adds -Prefix
    to the user PATH, creates a Start Menu shortcut, and registers the .vpaint
    file association under HKCU. No administrator rights are required.

.EXAMPLE
    .\install.ps1
    .\install.ps1 -Run
    .\install.ps1 -NoBuild
    .\install.ps1 -FullRelease
    .\install.ps1 -Prefix C:\Tools\vpaint
    .\install.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [switch]$Run,
    [switch]$NoBuild,
    [switch]$FullRelease,
    [switch]$Uninstall,
    [string]$Prefix = (Join-Path $env:LOCALAPPDATA 'Programs\vpaint')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = [System.IO.Path]::GetFullPath($PSScriptRoot)
$ProgId = 'VulkanPaint.Document'
$ShortcutName = '4nd3r_4r_sp3ll.lnk'

function Fail {
    param([string]$Message)
    [Console]::Error.WriteLine("Error: $Message")
    exit 1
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
        Fail 'Refusing empty or whitespace installation prefix.'
    }
    if ($RawPrefix -match '[\r\n]') {
        Fail 'Refusing unsafe installation prefix containing newline characters.'
    }
    if ($RawPrefix.IndexOf('settings.json', [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        Fail 'Refusing unsafe installation prefix containing settings.json.'
    }
    try {
        $full = [System.IO.Path]::GetFullPath($RawPrefix)
    } catch {
        Fail "Invalid installation prefix '$RawPrefix': $($_.Exception.Message)"
    }
    $root = [System.IO.Path]::GetPathRoot($full)
    $normalized = $full.TrimEnd('\', '/')
    $normRoot = if ([string]::IsNullOrEmpty($root)) { '' } else { $root.TrimEnd('\', '/') }
    if ([string]::IsNullOrWhiteSpace($normalized) -or
        [string]::Equals($normalized, $normRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        Fail "Refusing unsafe installation prefix (drive root): '$full'."
    }
    if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) {
        $appData = [System.IO.Path]::GetFullPath($env:APPDATA).TrimEnd('\', '/')
        $settingsDir = [System.IO.Path]::GetFullPath((Join-Path $env:APPDATA 'vpaint')).TrimEnd('\', '/')
        if (Test-PathIsInside -Child $normalized -Parent $settingsDir) {
            Fail "Refusing to use a prefix inside the settings directory ('$settingsDir')."
        }
        if ([string]::Equals($normalized, $appData, [System.StringComparison]::OrdinalIgnoreCase)) {
            Fail "Refusing unsafe installation prefix ('$normalized')."
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $localAppData = [System.IO.Path]::GetFullPath($env:LOCALAPPDATA).TrimEnd('\', '/')
        $aiModelsDir = [System.IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'vpaint\ai')).TrimEnd('\', '/')
        if ([string]::Equals($normalized, $localAppData, [System.StringComparison]::OrdinalIgnoreCase) -or
            (Test-PathIsInside -Child $normalized -Parent $aiModelsDir)) {
            Fail "Refusing unsafe installation prefix ('$normalized')."
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {
        $userProfile = [System.IO.Path]::GetFullPath($env:USERPROFILE).TrimEnd('\', '/')
        if ([string]::Equals($normalized, $userProfile, [System.StringComparison]::OrdinalIgnoreCase)) {
            Fail "Refusing unsafe installation prefix ('$normalized')."
        }
    }
    return $normalized
}

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Content
    )
    $encoding = New-Object System.Text.UTF8Encoding $false
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
}

function Install-FileSafe {
    param(
        [string]$Source,
        [string]$Destination
    )
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
        Fail "Source file not found: $Source"
    }
    $destDir = Split-Path -Parent $Destination
    if (-not (Test-Path -LiteralPath $destDir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $destDir | Out-Null
    }
    $tmp = "$Destination.tmp"
    $prev = "$Destination.prev"
    $movedExisting = $false
    $backupPath = $null

    if (Test-Path -LiteralPath $tmp -PathType Leaf) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    }
    Copy-Item -LiteralPath $Source -Destination $tmp -Force

    try {
        if (Test-Path -LiteralPath $Destination -PathType Leaf) {
            if (Test-Path -LiteralPath $prev -PathType Leaf) {
                try {
                    Remove-Item -LiteralPath $prev -Force -ErrorAction Stop
                } catch {
                    $staleBackup = "$prev.old.$(Get-Date -Format 'yyyyMMddHHmmssfff')"
                    Move-Item -LiteralPath $prev -Destination $staleBackup -Force -ErrorAction Stop
                }
            }
            Move-Item -LiteralPath $Destination -Destination $prev -Force -ErrorAction Stop
            $movedExisting = $true
            $backupPath = $prev
        }
        Move-Item -LiteralPath $tmp -Destination $Destination -Force -ErrorAction Stop
    } catch {
        if (Test-Path -LiteralPath $tmp -PathType Leaf) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        }
        if ($movedExisting -and $null -ne $backupPath -and
            (Test-Path -LiteralPath $backupPath -PathType Leaf) -and
            -not (Test-Path -LiteralPath $Destination -PathType Leaf)) {
            Move-Item -LiteralPath $backupPath -Destination $Destination -Force -ErrorAction SilentlyContinue
        }
        throw
    }
}

function Add-ToUserPath {
    param([string]$Dir)
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ($null -eq $userPath) {
        $userPath = ''
    }
    $targetNorm = $Dir.TrimEnd('\', '/')
    $entries = @($userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    foreach ($entry in $entries) {
        if ([string]::Equals($entry.Trim().TrimEnd('\', '/'), $targetNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
            Write-Output "[install] '$Dir' is already in user PATH."
            return
        }
    }
    $newEntries = @($entries + $Dir)
    [Environment]::SetEnvironmentVariable('Path', ($newEntries -join ';'), 'User')
    Write-Output "[install] Added '$Dir' to user PATH."
}

function Remove-FromUserPath {
    param([string]$Dir)
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ([string]::IsNullOrEmpty($userPath)) {
        return
    }
    $targetNorm = $Dir.TrimEnd('\', '/')
    $entries = @($userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    $kept = @($entries | Where-Object {
        -not [string]::Equals($_.Trim().TrimEnd('\', '/'), $targetNorm, [System.StringComparison]::OrdinalIgnoreCase)
    })
    if ($kept.Count -ne $entries.Count) {
        [Environment]::SetEnvironmentVariable('Path', ($kept -join ';'), 'User')
        Write-Output "[uninstall] Removed '$Dir' from user PATH."
    }
}

function Get-ShortcutPath {
    if ([string]::IsNullOrWhiteSpace($env:APPDATA)) {
        return $null
    }
    return Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\$ShortcutName"
}

function Install-UserIntegration {
    param([string]$InstallDir)
    $exePath = Join-Path $InstallDir 'vpaint.exe'

    Add-ToUserPath -Dir $InstallDir

    $shortcutPath = Get-ShortcutPath
    if (-not [string]::IsNullOrWhiteSpace($shortcutPath)) {
        $programsDir = Split-Path -Parent $shortcutPath
        if (-not (Test-Path -LiteralPath $programsDir -PathType Container)) {
            New-Item -ItemType Directory -Force -Path $programsDir | Out-Null
        }
        $wsh = New-Object -ComObject WScript.Shell
        $shortcut = $wsh.CreateShortcut($shortcutPath)
        $shortcut.TargetPath = $exePath
        $shortcut.WorkingDirectory = $InstallDir
        $shortcut.Description = '4nd3r_4r_sp3ll'
        $shortcut.IconLocation = "$exePath,0"
        $shortcut.Save()
        Write-Output "[install] Created Start Menu shortcut at '$shortcutPath'."
    }

    $extKey = 'HKCU:\Software\Classes\.vpaint'
    $progIdKey = "HKCU:\Software\Classes\$ProgId"
    $cmdKey = "$progIdKey\shell\open\command"

    if (-not (Test-Path -LiteralPath $extKey)) {
        New-Item -Path $extKey -Force | Out-Null
    }
    Set-ItemProperty -Path $extKey -Name '(default)' -Value $ProgId

    if (-not (Test-Path -LiteralPath $progIdKey)) {
        New-Item -Path $progIdKey -Force | Out-Null
    }
    Set-ItemProperty -Path $progIdKey -Name '(default)' -Value '4nd3r_4r_sp3ll Document'

    $iconKey = "$progIdKey\DefaultIcon"
    if (-not (Test-Path -LiteralPath $iconKey)) {
        New-Item -Path $iconKey -Force | Out-Null
    }
    Set-ItemProperty -Path $iconKey -Name '(default)' -Value ('"{0}",0' -f $exePath)

    if (-not (Test-Path -LiteralPath $cmdKey)) {
        New-Item -Path $cmdKey -Force | Out-Null
    }
    Set-ItemProperty -Path $cmdKey -Name '(default)' -Value ('"{0}" "%1"' -f $exePath)
    Write-Output "[install] Registered .vpaint file association under HKCU."
}

function Uninstall-VulkanPaint {
    param([string]$InstallDir)

    $shortcutPath = Get-ShortcutPath
    if (-not [string]::IsNullOrWhiteSpace($shortcutPath) -and (Test-Path -LiteralPath $shortcutPath -PathType Leaf)) {
        Remove-Item -LiteralPath $shortcutPath -Force
        Write-Output "[uninstall] Removed Start Menu shortcut '$shortcutPath'."
    }

    $extKey = 'HKCU:\Software\Classes\.vpaint'
    if (Test-Path -LiteralPath $extKey) {
        $currentDefault = (Get-Item -LiteralPath $extKey).GetValue('')
        if ($currentDefault -eq $ProgId) {
            Remove-Item -LiteralPath $extKey -Recurse -Force
            Write-Output "[uninstall] Removed '$extKey'."
        }
    }

    $progIdKey = "HKCU:\Software\Classes\$ProgId"
    if (Test-Path -LiteralPath $progIdKey) {
        Remove-Item -LiteralPath $progIdKey -Recurse -Force
        Write-Output "[uninstall] Removed '$progIdKey'."
    }

    Remove-FromUserPath -Dir $InstallDir

    if (Test-Path -LiteralPath $InstallDir) {
        try {
            Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction Stop
            Write-Output "[uninstall] Removed '$InstallDir'."
        } catch {
            Write-Warning "Could not fully remove '$InstallDir': $($_.Exception.Message). Close 4nd3r_4r_sp3ll if it is running and remove any remaining files manually."
        }
    } else {
        Write-Output "[uninstall] Install directory '$InstallDir' does not exist."
    }

    Write-Output '[uninstall] Settings (%APPDATA%\vpaint) and AI models (%LOCALAPPDATA%\vpaint\ai) were left untouched.'
}

function Get-GitHeadCommit {
    param([string]$Dir)
    $gitCmd = Get-Command git -ErrorAction SilentlyContinue
    if ($null -eq $gitCmd) {
        return $null
    }
    if (-not (Test-Path -LiteralPath (Join-Path $Dir '.git'))) {
        return $null
    }
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $out = & git -C $Dir rev-parse HEAD 2>$null
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    if ($code -ne 0 -or $null -eq $out) {
        return $null
    }
    $commit = ([string]($out | Select-Object -First 1)).Trim()
    if ($commit -match '^[0-9a-fA-F]{40}$') {
        return $commit.ToLowerInvariant()
    }
    return $null
}

$ResolvedPrefix = Resolve-SafePrefix -RawPrefix $Prefix

if ($Uninstall) {
    Uninstall-VulkanPaint -InstallDir $ResolvedPrefix
    exit 0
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
        Write-Output '[install] Build cache: sccache'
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
        Write-Output '[install] Fast linker: lld-link'
    }
}

$BuildProfile = if ($FullRelease) {
    'release'
} elseif (-not [string]::IsNullOrWhiteSpace($env:VPAINT_BUILD_PROFILE)) {
    $env:VPAINT_BUILD_PROFILE.Trim()
} else {
    'release-fast'
}

$ReleaseDir = Join-Path (Join-Path $RepoRoot 'target') $BuildProfile
if ($NoBuild -and -not $FullRelease -and [string]::IsNullOrWhiteSpace($env:VPAINT_BUILD_PROFILE) -and
    -not (Test-Path -LiteralPath (Join-Path $ReleaseDir 'vpaint.exe') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $RepoRoot 'target\release\vpaint.exe') -PathType Leaf)) {
    $BuildProfile = 'release'
    $ReleaseDir = Join-Path $RepoRoot 'target\release'
}
$SourceExe = Join-Path $ReleaseDir 'vpaint.exe'
$SourceUpdater = Join-Path $RepoRoot 'update.ps1'

function Add-NasmToPathIfInstalled {
    if ($null -ne (Get-Command nasm -ErrorAction SilentlyContinue)) {
        return $true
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
            Write-Output "[install] Found nasm in '$dir'."
            return $true
        }
    }
    return $false
}

if (-not $NoBuild) {
    $cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($null -eq $cargoCmd) {
        Fail 'cargo was not found in PATH. Install Rust via rustup from https://rustup.rs and re-run this script.'
    }
    $prevPath = $env:PATH
    $prevRustcWrapper = $env:RUSTC_WRAPPER
    $prevRustFlags = $env:RUSTFLAGS
    $buildArgs = @('build', '--locked')
    if ($BuildProfile -eq 'release') {
        $buildArgs += '--release'
    } else {
        $buildArgs += @('--profile', $BuildProfile)
    }
    $buildArgs += @('-p', 'vpaint-app', '-p', 'vpaint-mcp', '-p', 'vpaint-plugin-sepia', '-p', 'vpaint-plugin-ascii-wake')
    Push-Location $RepoRoot
    try {
        if (-not (Add-NasmToPathIfInstalled)) {
            Fail 'nasm was not found in PATH or standard install folders (required to build the AVIF encoder). Install it via "winget install -e --id NASM.NASM" or from https://nasm.us and re-run this script.'
        }
        Write-Output "[install] Building binary and plugins ($BuildProfile)..."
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
}

if (-not (Test-Path -LiteralPath $SourceExe -PathType Leaf)) {
    Fail "Binary not found at '$SourceExe'. Run without -NoBuild to build it first."
}
if (-not (Test-Path -LiteralPath $SourceUpdater -PathType Leaf)) {
    Fail "Updater script not found at '$SourceUpdater'."
}

if (-not (Test-Path -LiteralPath $ResolvedPrefix -PathType Container)) {
    New-Item -ItemType Directory -Force -Path $ResolvedPrefix | Out-Null
}

Write-Output "[install] Installing into '$ResolvedPrefix'..."
Install-FileSafe -Source $SourceExe -Destination (Join-Path $ResolvedPrefix 'vpaint.exe')
Install-FileSafe -Source $SourceExe -Destination (Join-Path $ResolvedPrefix 'vspell.exe')

$SourceSidecar = Join-Path $ReleaseDir 'vpaint-ai-sidecar.exe'
if (Test-Path -LiteralPath $SourceSidecar -PathType Leaf) {
    Install-FileSafe -Source $SourceSidecar -Destination (Join-Path $ResolvedPrefix 'vpaint-ai-sidecar.exe')
    Write-Output '[install] Installed vpaint-ai-sidecar.exe.'
}

foreach ($mcpExe in @('vpaint-mcp.exe', 'vpaint-mcp-live.exe')) {
    $sourceMcp = Join-Path $ReleaseDir $mcpExe
    if (Test-Path -LiteralPath $sourceMcp -PathType Leaf) {
        Install-FileSafe -Source $sourceMcp -Destination (Join-Path $ResolvedPrefix $mcpExe)
        Write-Output "[install] Installed $mcpExe."
    }
}

$pluginDlls = @(Get-ChildItem -LiteralPath $ReleaseDir -Filter 'vpaint_plugin_*.dll' -File -ErrorAction SilentlyContinue)
if ($pluginDlls.Count -gt 0) {
    $pluginsDest = Join-Path $ResolvedPrefix 'plugins'
    if (-not (Test-Path -LiteralPath $pluginsDest -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $pluginsDest | Out-Null
    }
    foreach ($dll in $pluginDlls) {
        Install-FileSafe -Source $dll.FullName -Destination (Join-Path $pluginsDest $dll.Name)
        Write-Output "[install] Installed plugin '$($dll.Name)'."
    }
}

Install-FileSafe -Source $SourceUpdater -Destination (Join-Path $ResolvedPrefix 'update.ps1')
Write-Utf8NoBom -Path (Join-Path $ResolvedPrefix 'source-checkout') -Content $RepoRoot

$headCommit = Get-GitHeadCommit -Dir $RepoRoot
if ($null -ne $headCommit) {
    Write-Utf8NoBom -Path (Join-Path $ResolvedPrefix 'installed-commit') -Content $headCommit
    Write-Output "[install] Recorded installed commit $headCommit."
}

Install-UserIntegration -InstallDir $ResolvedPrefix
Write-Output "[install] Done. 4nd3r_4r_sp3ll installed to '$ResolvedPrefix'."

if ($Run) {
    $installedExe = Join-Path $ResolvedPrefix 'vpaint.exe'
    Write-Output "[install] Starting '$installedExe'..."
    Start-Process -FilePath $installedExe -WorkingDirectory $ResolvedPrefix | Out-Null
}
