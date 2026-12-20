param(
    [string]$Instance = "id-0-1-2-test",
    [switch]$SkipNativeBuild,
    [switch]$SkipPackage
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$TargetDir = Join-Path $RepoRoot "target"
$LogFile = Join-Path $TargetDir "build.log"
$Launcher = "C:\Users\admin\AppData\Local\Programs\Horizon Launcher\horizon-launcher.exe"
$BuiltHmod = Join-Path $TargetDir "horizon-mod\tacz.hmod"
$OutDir = Join-Path $RepoRoot "mod-port"
$RootHmod = Join-Path $OutDir "tacz.hmod"
$MaxBytes = 64 * 1024 * 1024

New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
$header = "=== tacz-horizon quiet build started $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') ==="
Set-Content -Path $LogFile -Value $header -Encoding UTF8

function Append-Log([string]$Text) {
    if ([string]::IsNullOrEmpty($Text)) { return }
    Add-Content -Path $LogFile -Value $Text -Encoding UTF8
}

function Invoke-QuietProcess {
    param(
        [Parameter(Mandatory)][string]$FilePath,
        [Parameter(Mandatory)][string[]]$Arguments,
        [Parameter(Mandatory)][string]$WorkingDirectory,
        [hashtable]$EnvOverrides = @{}
    )

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $FilePath
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true

    # Windows PowerShell 5.1 does not expose ProcessStartInfo.ArgumentList; escape properly.
    $escaped = foreach ($a in $Arguments) {
        if ($a -match '[\s"]') {
            '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
        } else {
            $a
        }
    }
    $psi.Arguments = $escaped -join ' '

    foreach ($k in $EnvOverrides.Keys) {
        if ($null -eq $EnvOverrides[$k] -or $EnvOverrides[$k] -eq "") {
            $psi.EnvironmentVariables.Remove($k)
        } else {
            $psi.EnvironmentVariables[$k] = [string]$EnvOverrides[$k]
        }
    }

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()

    # Drain both pipes asynchronously so large output cannot deadlock.
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()
    $proc.WaitForExit()
    $stdout = $stdoutTask.GetAwaiter().GetResult()
    $stderr = $stderrTask.GetAwaiter().GetResult()

    Append-Log "--- CMD: $FilePath $($psi.Arguments) (exit=$($proc.ExitCode)) ---"
    if ($stdout) { Append-Log $stdout.TrimEnd() }
    if ($stderr) { Append-Log $stderr.TrimEnd() }

    return $proc.ExitCode
}

function Show-ErrorTail([string]$StepName, [int]$ExitCode) {
    Write-Host "BUILD FAILED [$StepName] (exit=$ExitCode). Full log: $LogFile" -ForegroundColor Red
    $lines = Get-Content -Path $LogFile -ErrorAction SilentlyContinue
    $errs = $lines | Select-String -Pattern "error(\[E\d+\])?:|FAILED|panicked at" | Select-Object -Last 20
    if ($errs) {
        $errs | ForEach-Object { Write-Host $_.Line }
    } else {
        $lines | Select-Object -Last 20 | ForEach-Object { Write-Host $_ }
    }
    exit $ExitCode
}

$totalSw = [System.Diagnostics.Stopwatch]::StartNew()
$nativeSec = $null
$packSec = $null
$selectedVersion = $null

if (-not $SkipNativeBuild) {
    if (-not (Test-Path $Launcher)) {
        throw "horizon-launcher.exe not found at: $Launcher"
    }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $code = Invoke-QuietProcess -FilePath $Launcher `
        -Arguments @("native-build", ".", "--instance", $Instance, "--trust-native-code") `
        -WorkingDirectory $RepoRoot
    $sw.Stop()
    $nativeSec = [Math]::Round($sw.Elapsed.TotalSeconds, 1)
    if ($code -ne 0) { Show-ErrorTail "native-build" $code }

    $verLine = Get-Content -Path $LogFile | Select-String -Pattern "(native-[0-9a-f]+-[0-9a-f]+) built and selected" | Select-Object -Last 1
    if ($verLine) { $selectedVersion = $verLine.Matches[0].Groups[1].Value }
}

if (-not $SkipPackage) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $code = Invoke-QuietProcess -FilePath "cargo" `
        -Arguments @("+1.99.1-x86_64-pc-windows-gnu", "horizon-mod", "build") `
        -WorkingDirectory $RepoRoot `
        -EnvOverrides @{
            "RUSTUP_TOOLCHAIN" = ""
            "CARGO_BUILD_JOBS" = [string][Environment]::ProcessorCount
            "CARGO_INCREMENTAL" = "1"
            "RUSTFLAGS" = "-C link-arg=-fuse-ld=lld"
        }
    $sw.Stop()
    $packSec = [Math]::Round($sw.Elapsed.TotalSeconds, 1)
    if ($code -ne 0) { Show-ErrorTail "horizon-mod build" $code }

    if (-not (Test-Path $BuiltHmod)) {
        Show-ErrorTail "copy tacz.hmod (missing output)" 1
    }
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    Copy-Item -Force -Path $BuiltHmod -Destination $RootHmod
}

$totalSw.Stop()
$totalSec = [Math]::Round($totalSw.Elapsed.TotalSeconds, 1)

if (Test-Path $RootHmod) {
    $info = Get-Item $RootHmod
    if ($info.Length -gt $MaxBytes) {
        Write-Host "ERROR: $RootHmod exceeds 64 MiB ($($info.Length) bytes)!" -ForegroundColor Red
        exit 2
    }

    # Verify no external gunpacks were accidentally bundled.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($RootHmod)
    $gunpackHits = @($zip.Entries | Where-Object {
        $n = $_.FullName
        ($n -match "tacz_default_gun|geo_models/|tacz_sounds/") -or
        ($n -match "\.ogg$" -and $n -notmatch "^assets/tacz/sounds/(gun/empty|block/target_block_hit/target_block_hit_[1-7])\.ogg$")
    }).Count
    $entryCount = $zip.Entries.Count
    $zip.Dispose()

    if ($gunpackHits -gt 0) {
        Write-Host "ERROR: Found $gunpackHits gunpack/audio entries bundled inside tacz.hmod!" -ForegroundColor Red
        exit 3
    }

    $mib = [Math]::Round($info.Length / 1MB, 3)
    $verText = if ($selectedVersion) { " | version: $selectedVersion" } else { "" }
    $times = @()
    if ($null -ne $nativeSec) { $times += "native=${nativeSec}s" }
    if ($null -ne $packSec) { $times += "hmod=${packSec}s" }
    $times += "total=${totalSec}s"
    Write-Host "OK: mod-port/tacz.hmod ($mib MiB, $($info.Length) bytes, $entryCount entries, 0 gunpacks)$verText | $($times -join ', ') | log: target/build.log"
} else {
    Write-Host "OK: build finished in ${totalSec}s (no tacz.hmod produced) | log: target/build.log"
}
