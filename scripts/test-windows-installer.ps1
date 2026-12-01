param(
    [Parameter(Mandatory)]
    [string] $Installer
)

$ErrorActionPreference = 'Stop'

function Assert-ValidSignature([string] $Path) {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate) {
        throw "Invalid or untimestamped Authenticode signature for ${Path}: $($signature.StatusMessage)"
    }
}

function Invoke-Setup([string] $Path, [string] $Arguments) {
    $process = Start-Process -FilePath $Path -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Path exited with $($process.ExitCode)." }
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class JunaDeskWindows
{
    private delegate bool WindowCallback(IntPtr window, IntPtr data);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(WindowCallback callback, IntPtr data);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(IntPtr window, StringBuilder text, int length);

    public static bool HasVisibleManagementWindow(int processId)
    {
        bool found = false;
        EnumWindows((window, data) =>
        {
            GetWindowThreadProcessId(window, out uint owner);
            if (owner == processId && IsWindowVisible(window))
            {
                var title = new StringBuilder(128);
                GetWindowText(window, title, title.Capacity);
                found = title.ToString() == "JunaDesk";
            }
            return !found;
        }, IntPtr.Zero);
        return found;
    }
}
'@

function Test-BackgroundStartup([string] $Command) {
    # Start the same executable and argument that Windows reads from the Run entry.
    $entry = [regex]::Match($Command, '^"(?<path>[^"]+)" (?<argument>--background)$')
    if (!$entry.Success) { throw 'The recorded autostart command could not be parsed.' }
    $path = $entry.Groups['path'].Value
    $backgroundApp = Start-Process -FilePath $path -ArgumentList $entry.Groups['argument'].Value -PassThru
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(3)
        do {
            $backgroundApp.Refresh()
            if ($backgroundApp.HasExited) { throw "Autostart exited with $($backgroundApp.ExitCode)." }
            if ([JunaDeskWindows]::HasVisibleManagementWindow($backgroundApp.Id)) {
                throw 'Autostart opened the JunaDesk window.'
            }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)

        # A regular launch should open the window of the existing background instance.
        $manualLaunch = Start-Process -FilePath $path -PassThru
        try {
            $deadline = [DateTime]::UtcNow.AddSeconds(15)
            do {
                $backgroundApp.Refresh()
                if ($backgroundApp.HasExited) { throw 'The background instance exited during manual opening.' }
                if ([JunaDeskWindows]::HasVisibleManagementWindow($backgroundApp.Id)) { return }
                Start-Sleep -Milliseconds 100
            } while ([DateTime]::UtcNow -lt $deadline)
            throw 'Manual opening did not show the window of the background instance.'
        } finally {
            if (!$manualLaunch.HasExited) { Stop-Process -Id $manualLaunch.Id }
        }
    } finally {
        if (!$backgroundApp.HasExited) {
            Stop-Process -Id $backgroundApp.Id
            $backgroundApp.WaitForExit()
        }
    }
}

$installerPath = (Resolve-Path -LiteralPath $Installer).Path
if ($env:SIGN_WINDOWS -eq "true") { Assert-ValidSignature $installerPath }
$installDir = Join-Path $env:RUNNER_TEMP 'JunaDesk Install Test'

$appPath = Join-Path $installDir 'junadesk.exe'
$uninstaller = Join-Path $installDir 'uninstall.exe'
$previousSetup = Join-Path $env:RUNNER_TEMP 'JunaDesk-v0.1.3-Windows-x64.exe'
Invoke-WebRequest -Uri 'https://github.com/LetsXeri/JunaDesk/releases/download/v0.1.3/JunaDesk-v0.1.3-Windows-x64.exe' -OutFile $previousSetup
$previousSha256 = '2ff844ed64b7fa5bf523578ff47b64864811039eb8f56414e8eeb2a1f36a6a1a'
if ((Get-FileHash -LiteralPath $previousSetup -Algorithm SHA256).Hash -ne $previousSha256) {
    throw 'The v0.1.3 upgrade fixture does not match the published installer.'
}
Invoke-Setup $previousSetup "/S /D=$installDir"
if (!(Test-Path -LiteralPath $appPath -PathType Leaf)) { throw 'v0.1.3 was not installed.' }
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if (!(Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey | Out-Null }
Set-ItemProperty -LiteralPath $runKey -Name JunaDesk -Value "$appPath --background"
Invoke-Setup $installerPath "/S /UPDATE /D=$installDir"
$startupCommand = Get-ItemPropertyValue -LiteralPath $runKey -Name JunaDesk
if ($startupCommand -ne ('"{0}" --background' -f $appPath)) {
    throw 'Setup did not repair the existing autostart command.'
}

foreach ($path in @('junadesk.exe', 'uninstall.exe', 'tools/ffmpeg.exe', 'tools/ffprobe.exe')) {
    $file = Join-Path $installDir $path
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Setup did not install $path." }
    if ($env:SIGN_WINDOWS -eq 'true') { Assert-ValidSignature $file }
}
if ((Test-Path -LiteralPath (Join-Path $installDir 'tools/mpv.exe')) -or
    (Get-ChildItem -LiteralPath (Join-Path $installDir 'tools') -File -Filter '*.dll')) {
    throw 'The installation still contains legacy media binaries.'
}
& (Join-Path $installDir 'tools/ffmpeg.exe') -version
if ($LASTEXITCODE -ne 0) { throw 'Installed FFmpeg could not start.' }

Test-BackgroundStartup $startupCommand
Invoke-Setup $uninstaller '/S'
if ((Test-Path -LiteralPath $appPath) -or (Test-Path -LiteralPath $uninstaller)) {
    throw 'Uninstaller left JunaDesk installed.'
}
