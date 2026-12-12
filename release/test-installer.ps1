param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Version
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows' -or
    -not [Environment]::Is64BitProcess -or
    (Get-CimInstance Win32_OperatingSystem).Caption -notlike '*Windows Server 2025*') {
    throw 'Run only on a fresh GitHub-hosted windows-2025 runner.'
}
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'The installer test needs an elevated runner.'
}

$Installer = (Get-Item -LiteralPath $Installer).FullName
$root = "$env:ProgramFiles\blackbox"
$bin = "$root\bin"
$cli = "$bin\blackbox.exe"
$serviceExe = "$root\blackbox.exe"
$uninstaller = "$bin\unins000.exe"
$data = "$env:ProgramData\blackbox"
$marker = "$data\keep.txt"
$database = "$data\blackbox.db"
$apps = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall'
$app = "$apps\{41971e80-bf5d-4f65-9603-994cdd0e03bd}_is1"
$eventSource = 'HKLM:\SYSTEM\CurrentControlSet\Services\EventLog\Application\blackbox'
$environment = Get-Item -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment'

function Get-RawMachinePath {
    $environment.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
}

function Get-RecorderService {
    Get-CimInstance Win32_Service -Filter "Name = 'blackbox'"
}

foreach ($item in $root, $data, $app, $eventSource, 'HKLM:\SOFTWARE\265866\blackbox\Installer') {
    if (Test-Path -LiteralPath $item) {
        throw 'Found an existing blackbox installation or data. Refusing to run.'
    }
}
if ((Get-RecorderService) -or (Get-Command blackbox -CommandType Application -ErrorAction SilentlyContinue)) {
    throw 'Found an existing blackbox service or CLI. Refusing to run.'
}
$originalPath = Get-RawMachinePath
$originalKind = $environment.GetValueKind('Path')
foreach ($entry in ("$originalPath;$env:Path" -split ';')) {
    if ([Environment]::ExpandEnvironmentVariables($entry.Trim().Trim('"').TrimEnd('\')) -in $root, $bin) {
        throw 'Found a blackbox directory on PATH. Refusing to run.'
    }
}
$installedPath = if ($originalPath.EndsWith(';')) { "$originalPath$bin" } else { "$originalPath;$bin" }

function Invoke-Program([string]$File, [string]$Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($File, $Arguments)
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.Environment['Path'] = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        if (-not $process.WaitForExit(120000)) {
            $process.Kill($true)
            throw "$File timed out."
        }
        if ($process.ExitCode -ne 0) {
            throw "$File exited with code $($process.ExitCode)."
        }
        $output.WaitAsync([TimeSpan]::FromSeconds(10)).GetAwaiter().GetResult().Trim()
    } finally {
        $process.Dispose()
    }
}

function Install-Blackbox([string]$Tasks) {
    Invoke-Program $Installer "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- $Tasks"
    $registration = Get-ItemProperty -LiteralPath $app
    if ($registration.DisplayName -ne 'blackbox' -or $registration.DisplayVersion -cne $Version -or
        $registration.UninstallString.Trim('"') -ne $uninstaller -or -not (Test-Path -LiteralPath $uninstaller)) {
        throw 'Installed apps does not list the expected blackbox version and uninstaller.'
    }
    if ((Get-RawMachinePath) -cne $installedPath -or $environment.GetValueKind('Path') -ne $originalKind) {
        throw 'Setup must append the CLI directory once and preserve the original machine PATH.'
    }
    $probe = '-NoProfile -NonInteractive -Command "(Get-Command blackbox).Source; blackbox --version; exit $LASTEXITCODE"'
    $result = (Invoke-Program "$PSHOME\pwsh.exe" $probe) -split '\r?\n'
    if ($result.Count -ne 2 -or $result[0] -ne $cli -or $result[1] -cne "blackbox $Version") {
        throw 'A fresh shell could not run the expected blackbox version from the machine PATH.'
    }
}

function Wait-Recording([int]$Session) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $firstFrame = $null
    while ($timer.Elapsed.TotalSeconds -lt 90) {
        $service = Get-RecorderService
        if ($service -and $service.State -eq 'Running' -and (Test-Path -LiteralPath "$data\ring.bin") -and
            (Test-Path -LiteralPath $database)) {
            if ($service.StartMode -ne 'Auto' -or (Get-Process -Id $service.ProcessId).Path -ne $serviceExe) {
                throw 'The recorder must start automatically and run the private service executable.'
            }
            $status = Invoke-Program $cli 'status'
            if ($status -match "(?m)^Recorder:\s+recording, session $Session since " -and
                $status -match '(?m)^Newest sample: .*, [0-4]\.\d+s ago \(frame (\d+)\)') {
                if ($firstFrame -and [long]$Matches[1] -gt $firstFrame) {
                    return
                }
                $firstFrame = [long]$Matches[1]
            }
        }
        Start-Sleep -Seconds 1
    }
    throw "The recorder did not produce fresh frames in session $Session."
}

function Assert-DataPreserved {
    if ((Get-Content -Raw -LiteralPath $marker) -cne 'keep me' -or
        (Get-Item -LiteralPath $database).CreationTimeUtc -ne $databaseCreated -or
        -not (Test-Path -LiteralPath "$data\ring.bin")) {
        throw 'The installer must preserve user files, the incident database and the ring.'
    }
}

function Uninstall-Blackbox {
    Invoke-Program $uninstaller '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ((Test-Path -LiteralPath $bin) -or (Test-Path -LiteralPath $serviceExe) -or
           (Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $eventSource) -or (Get-RecorderService)) {
        if ($timer.Elapsed.TotalSeconds -ge 60) {
            throw 'Uninstall left program files, app registration, an event source or a service behind.'
        }
        Start-Sleep -Seconds 1
    }
    if ((Get-RawMachinePath) -cne $originalPath -or $environment.GetValueKind('Path') -ne $originalKind) {
        throw 'Uninstall did not restore the exact original machine PATH.'
    }
    Assert-DataPreserved
}

Write-Host 'Installing with the default recorder selection'
Install-Blackbox
Wait-Recording 1
$databaseCreated = (Get-Item -LiteralPath $database).CreationTimeUtc
Set-Content -LiteralPath $marker -Value 'keep me' -NoNewline

Write-Host 'Reinstalling over a running recorder'
Install-Blackbox
Wait-Recording 2
Assert-DataPreserved
if ((Invoke-Program $cli 'status') -notmatch '(?m)^Before that:\s+session 1 stopped cleanly at ') {
    throw 'Reinstall did not stop the first recording cleanly.'
}
Uninstall-Blackbox

Write-Host 'Installing only the CLI and reading the previous recording'
Install-Blackbox '/TASKS="!recorder"'
if ((Get-RecorderService) -or (Test-Path -LiteralPath $serviceExe) -or (Test-Path -LiteralPath $eventSource)) {
    throw 'CLI-only setup installed the recorder.'
}
if ((Invoke-Program $cli 'status') -notmatch '(?m)^Recorder:\s+stopped cleanly at .+ \(session 2\)') {
    throw 'Uninstall did not stop the second recording cleanly.'
}
Uninstall-Blackbox
