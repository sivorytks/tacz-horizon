param(
    [string]$InstanceDir = "",
    [string]$JarPath = "",
    [switch]$Force
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression.FileSystem

$Prefix = "assets/tacz/custom/tacz_default_gun/"
$Marker = "${Prefix}gunpack.meta.json"

function Test-TaczJar([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    try {
        $z = [System.IO.Compression.ZipFile]::OpenRead($Path)
        try {
            return $null -ne $z.GetEntry($Marker)
        } finally {
            $z.Dispose()
        }
    } catch {
        return $false
    }
}

function Find-HorizonInstance {
    $candidates = @()
    foreach ($root in @(
        (Join-Path $env:APPDATA "horizon\instances"),
        (Join-Path $env:APPDATA "horizon-launcher\instances")
    )) {
        if (Test-Path -LiteralPath $root -PathType Container) {
            $candidates += Get-ChildItem -LiteralPath $root -Directory | Sort-Object Name
        }
    }

    if ($candidates.Count -eq 0) {
        $manual = Read-Host "No Horizon instances found automatically. Enter full path to your Horizon instance folder"
        if ([string]::IsNullOrWhiteSpace($manual)) { throw "Cancelled: no instance directory specified." }
        return $manual.Trim('"')
    }
    if ($candidates.Count -eq 1) {
        Write-Host "Found Horizon instance: $($candidates[0].FullName)"
        return $candidates[0].FullName
    }

    Write-Host "Select a Horizon instance:"
    for ($i = 0; $i -lt $candidates.Count; $i++) {
        Write-Host ("  [{0}] {1} ({2})" -f ($i + 1), $candidates[$i].Name, $candidates[$i].FullName)
    }
    $choice = Read-Host "Enter number (1-$($candidates.Count))"
    $idx = 0
    if (-not [int]::TryParse($choice, [ref]$idx) -or $idx -lt 1 -or $idx -gt $candidates.Count) {
        throw "Invalid selection: $choice"
    }
    return $candidates[$idx - 1].FullName
}

function Find-LocalTaczJar {
    $searchGlobs = @(
        (Join-Path $env:APPDATA "ModrinthApp\profiles\*\mods\tacz*.jar"),
        (Join-Path $env:USERPROFILE "curseforge\minecraft\Instances\*\mods\tacz*.jar"),
        (Join-Path $env:USERPROFILE "Downloads\tacz*.jar")
    )
    $found = @()
    foreach ($glob in $searchGlobs) {
        $items = Get-ChildItem -Path $glob -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending
        foreach ($it in $items) {
            if (Test-TaczJar $it.FullName) {
                $found += $it.FullName
            }
        }
    }
    if ($found.Count -gt 0) {
        $preferred = $found | Where-Object { (Split-Path -Leaf $_) -match "1\.2\.0" } | Select-Object -First 1
        if ($preferred) { return $preferred }
        return $found[0]
    }
    return $null
}

function Download-TaczJar([string]$OutFile) {
    $apiUrl = "https://api.modrinth.com/v2/project/SzzJttH8/version?loaders=%5B%22neoforge%22%5D&game_versions=%5B%221.21.1%22%5D"
    Write-Host "Querying Modrinth API for official TaCZ 1.2.0 (NeoForge 1.21.1)..."
    $headers = @{ "User-Agent" = "tacz-horizon-installer/1.0.0" }
    $versions = Invoke-RestMethod -Uri $apiUrl -Headers $headers -TimeoutSec 30
    $selected = $versions | Where-Object { $_.version_number -like "1.2.0*" } | Select-Object -First 1
    if (-not $selected) {
        $selected = $versions | Select-Object -First 1
    }
    if (-not $selected -or -not $selected.files -or $selected.files.Count -eq 0) {
        throw "Could not find a TaCZ NeoForge 1.21.1 release on Modrinth."
    }
    $file = $selected.files | Where-Object { $_.primary } | Select-Object -First 1
    if (-not $file) { $file = $selected.files[0] }
    Write-Host "Downloading $($file.filename) ($($selected.version_number))..."
    Invoke-WebRequest -Uri $file.url -Headers $headers -OutFile $OutFile -TimeoutSec 180
}

try {
    if ([string]::IsNullOrWhiteSpace($InstanceDir)) {
        $InstanceDir = Find-HorizonInstance
    }
    if (-not (Test-Path -LiteralPath $InstanceDir -PathType Container)) {
        throw "Instance directory does not exist: $InstanceDir"
    }

    $destRoot = Join-Path $InstanceDir "tacz"
    $destPack = Join-Path $destRoot "tacz_default_gun"
    $hasPack = Test-Path -LiteralPath (Join-Path $destPack "gunpack.meta.json")
    if ($hasPack -and -not $Force) {
        Write-Host "tacz_default_gun is already installed at: $destPack" -ForegroundColor Green
        Write-Host "Use -Force to overwrite with a clean official copy."
        exit 0
    }
    $legacyCustom = Join-Path $destRoot "custom\tacz_default_gun"
    if (Test-Path -LiteralPath $legacyCustom) {
        Write-Host "Note: detected an existing pack at '$legacyCustom'. Remove duplicates if you only want one copy." -ForegroundColor Yellow
    }

    $tempJar = $null
    $sourceJar = $null
    if (-not [string]::IsNullOrWhiteSpace($JarPath)) {
        if (-not (Test-TaczJar $JarPath)) {
            throw "Provided JAR does not contain ${Marker}: $JarPath"
        }
        $sourceJar = $JarPath
    } else {
        $sourceJar = Find-LocalTaczJar
        if ($sourceJar) {
            Write-Host "Found local TaCZ JAR: $sourceJar" -ForegroundColor Cyan
        } else {
            $tempJar = Join-Path $env:TEMP ("tacz_default_install_{0}.jar" -f $PID)
            Download-TaczJar -OutFile $tempJar
            if (-not (Test-TaczJar $tempJar)) {
                throw "Downloaded JAR does not contain ${Marker}."
            }
            $sourceJar = $tempJar
        }
    }

    New-Item -ItemType Directory -Force -Path $destRoot | Out-Null
    $stagingPack = Join-Path $destRoot ("tacz_default_gun.tmp_{0}" -f $PID)
    if (Test-Path -LiteralPath $stagingPack) {
        Remove-Item -LiteralPath $stagingPack -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $stagingPack | Out-Null
    $zip = [System.IO.Compression.ZipFile]::OpenRead($sourceJar)
    try {
        $packEntries = @($zip.Entries | Where-Object { $_.FullName.StartsWith($Prefix) -and -not $_.FullName.EndsWith("/") })
        $total = $packEntries.Count
        if ($total -eq 0) {
            throw "No matching files found in $sourceJar"
        }
        Write-Host "Extracting $total clean gunpack files to $destPack ..."
        $stagingFull = [System.IO.Path]::GetFullPath($stagingPack) + [System.IO.Path]::DirectorySeparatorChar
        $count = 0
        foreach ($entry in $packEntries) {
            $rel = $entry.FullName.Substring($Prefix.Length).Replace('/', [System.IO.Path]::DirectorySeparatorChar)
            $outPath = [System.IO.Path]::GetFullPath((Join-Path $stagingPack $rel))
            if (-not $outPath.StartsWith($stagingFull, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Refused unsafe archive entry: $($entry.FullName)"
            }
            $parent = Split-Path -Parent $outPath
            if (-not (Test-Path -LiteralPath $parent)) {
                New-Item -ItemType Directory -Force -Path $parent | Out-Null
            }
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $outPath, $true)
            $count++
            if (($count % 500) -eq 0 -or $count -eq $total) {
                Write-Host "  $count / $total"
            }
        }
    } finally {
        $zip.Dispose()
    }

    if (Test-Path -LiteralPath $destPack) {
        Remove-Item -LiteralPath $destPack -Recurse -Force
    }
    Move-Item -LiteralPath $stagingPack -Destination $destPack

    Write-Host "Done! Installed clean tacz_default_gun ($count files) into:" -ForegroundColor Green
    Write-Host "  $destPack"
    Write-Host "Tip: if Horizon is running, run /tacz reload and reload resources (F3+T)."
} finally {
    if ($stagingPack -and (Test-Path -LiteralPath $stagingPack)) {
        Remove-Item -LiteralPath $stagingPack -Recurse -Force -ErrorAction SilentlyContinue
    }
    if ($tempJar -and (Test-Path -LiteralPath $tempJar)) {
        Remove-Item -LiteralPath $tempJar -Force -ErrorAction SilentlyContinue
    }
}
