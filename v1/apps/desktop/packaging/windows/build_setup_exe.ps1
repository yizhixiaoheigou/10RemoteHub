# Build official 10RemoteHub-<PkgVersion>-win-x64-Setup.exe (NSIS) on Windows 11.
# Bundles:
#   - 10RemoteHub.exe (Tauri v2 desktop app)
#   - 10RemoteHubDriverService.exe (install-time official winusb.inf takeover, VB-CABLE setup + audio guard, uninstall auto-restore)
#   - 10remotehub-cli.exe (fast native agent CLI)
#   - vbcable/VBCABLE_Driver_Pack45.zip (official VB-Audio standard VB-CABLE pack AS IS, SHA-256 verified)
#   - resources/NOTICE-vb-cable.txt (VB-Audio Donationware attribution notice)
#   - resources/pinyin-simp-dictionary.txt (offline nine-key Pinyin dictionary)

param(
    [string]$OutDir = "",
    [string]$VbCableZip = "",
    [string]$WinUHidDir = ""
)

$ErrorActionPreference = "Stop"

function Get-PeImportedDlls {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ExePath
    )

    if (-not (Test-Path -LiteralPath $ExePath)) {
        throw "PE file not found for import audit: $ExePath"
    }

    $bytes = [System.IO.File]::ReadAllBytes($ExePath)
    if ($bytes.Length -lt 0x40 -or [System.BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) {
        throw "Not a valid MZ/PE executable: $ExePath"
    }

    $peOffset = [int][System.BitConverter]::ToUInt32($bytes, 0x3C)
    if ($peOffset -lt 0 -or ($peOffset + 24) -gt $bytes.Length -or [System.BitConverter]::ToUInt32($bytes, $peOffset) -ne 0x00004550) {
        throw "Invalid PE header signature: $ExePath"
    }

    $numSections = [int][System.BitConverter]::ToUInt16($bytes, $peOffset + 6)
    $optHeaderSize = [int][System.BitConverter]::ToUInt16($bytes, $peOffset + 20)
    $optOffset = $peOffset + 24
    $magic = [System.BitConverter]::ToUInt16($bytes, $optOffset)

    if ($magic -eq 0x020B) {
        $dataDirOffset = $optOffset + 112
    } elseif ($magic -eq 0x010B) {
        $dataDirOffset = $optOffset + 96
    } else {
        throw ("Unsupported PE optional header magic 0x{0:X4}: {1}" -f $magic, $ExePath)
    }

    $numRvaAndSizes = [int][System.BitConverter]::ToUInt32($bytes, $dataDirOffset - 4)
    $secOffset = $optOffset + $optHeaderSize
    $sections = New-Object 'System.Collections.Generic.List[hashtable]'
    for ($i = 0; $i -lt $numSections; $i++) {
        $entry = $secOffset + ($i * 40)
        $vs = [uint64][System.BitConverter]::ToUInt32($bytes, $entry + 8)
        $va = [uint64][System.BitConverter]::ToUInt32($bytes, $entry + 12)
        $rs = [uint64][System.BitConverter]::ToUInt32($bytes, $entry + 16)
        $rp = [uint64][System.BitConverter]::ToUInt32($bytes, $entry + 20)
        $span = if ($vs -gt $rs) { $vs } else { $rs }
        $sections.Add(@{ Va = $va; Span = $span; RawPtr = $rp })
    }

    $rvaToOffset = {
        param([uint64]$Rva)
        foreach ($sec in $sections) {
            if ($Rva -ge $sec.Va -and $Rva -lt ($sec.Va + $sec.Span)) {
                $candidate = $sec.RawPtr + ($Rva - $sec.Va)
                if ($candidate -lt [uint64]$bytes.Length) {
                    return [int]$candidate
                }
            }
        }
        return -1
    }

    $readAsciiZ = {
        param([int]$Offset)
        $end = $Offset
        while ($end -lt $bytes.Length -and $bytes[$end] -ne 0) {
            $end++
        }
        return [System.Text.Encoding]::ASCII.GetString($bytes, $Offset, $end - $Offset)
    }

    $dlls = New-Object 'System.Collections.Generic.List[string]'

    # Standard Import Directory (DataDirectory[1])
    if ($numRvaAndSizes -gt 1) {
        $impRva = [uint64][System.BitConverter]::ToUInt32($bytes, $dataDirOffset + 8)
        if ($impRva -ne 0) {
            $descOff = & $rvaToOffset $impRva
            while ($descOff -ge 0 -and ($descOff + 20) -le $bytes.Length) {
                $origFirst = [System.BitConverter]::ToUInt32($bytes, $descOff)
                $nameRva = [uint64][System.BitConverter]::ToUInt32($bytes, $descOff + 12)
                $firstThunk = [System.BitConverter]::ToUInt32($bytes, $descOff + 16)
                if ($origFirst -eq 0 -and $nameRva -eq 0 -and $firstThunk -eq 0) {
                    break
                }
                if ($nameRva -ne 0) {
                    $nameOff = & $rvaToOffset $nameRva
                    if ($nameOff -ge 0) {
                        $dlls.Add((& $readAsciiZ $nameOff))
                    }
                }
                $descOff += 20
            }
        }
    }

    # Delay-Load Import Directory (DataDirectory[13])
    if ($numRvaAndSizes -gt 13) {
        $delayImpRva = [uint64][System.BitConverter]::ToUInt32($bytes, $dataDirOffset + 104)
        if ($delayImpRva -ne 0) {
            $descOff = & $rvaToOffset $delayImpRva
            while ($descOff -ge 0 -and ($descOff + 32) -le $bytes.Length) {
                $attrs = [System.BitConverter]::ToUInt32($bytes, $descOff)
                $nameRva = [uint64][System.BitConverter]::ToUInt32($bytes, $descOff + 4)
                if ($nameRva -eq 0) {
                    break
                }
                if (($attrs -band 1) -ne 0) {
                    $nameOff = & $rvaToOffset $nameRva
                    if ($nameOff -ge 0) {
                        $dlls.Add((& $readAsciiZ $nameOff))
                    }
                }
                $descOff += 32
            }
        }
    }

    return $dlls.ToArray()
}

function Assert-NoDynamicVcRuntimeImports {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ExePath
    )

    $imports = [string[]]@(Get-PeImportedDlls -ExePath $ExePath)
    if ($imports.Count -lt 3) {
        throw ("PE import audit found too few imported DLLs ({0}; unexpected parse result): {1}" -f $imports.Count, $ExePath)
    }

    $forbiddenPattern = '^(vcruntime|msvcp|msvcr|concrt|vccorlib|vcomp)\d+.*\.dll$'
    $forbidden = @($imports | Where-Object { $_ -imatch $forbiddenPattern } | Sort-Object -Unique)
    if ($forbidden.Count -gt 0) {
        throw ("Binary dynamically imports MSVC redistributable DLL(s) [{0}]: {1}. Clean Windows machines without VC++ Redistributable will fail with missing DLL errors." -f ($forbidden -join ", "), $ExePath)
    }

    Write-Host ("==> Verified static VC runtime (0 dynamic VCRUNTIME/MSVCP imports, {0} system DLL imports): {1}" -f $imports.Count, (Split-Path -Leaf $ExePath))
}

$PkgVersion = "1.1.5"
$VbCableUrl = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip"
$VbCableExpectedSha256 = "b950e39f01af1d04ea623c8f6d8eb9b6ea5c477c637295fabf20631c85116bfb"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$DesktopDir = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path
$V1Dir = (Resolve-Path (Join-Path $DesktopDir "..\..")).Path
if (-not $OutDir) {
    $OutDir = Join-Path $V1Dir "dist-win"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Remap local build paths out of release binaries for privacy hygiene (CARGO_ENCODED_RUSTFLAGS supports spaces in paths).
Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
Remove-Item Env:STATIC_VCRUNTIME -ErrorAction SilentlyContinue
$env:CARGO_ENCODED_RUSTFLAGS = (@(
    "--remap-path-prefix=$env:USERPROFILE=/home",
    "--remap-path-prefix=$V1Dir=/src"
) -join [char]0x1f)

Write-Host "==> Running workspace tests on Windows..."
Push-Location $V1Dir
try {
    cargo test --locked --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

    Write-Host "==> Building release 10RemoteHubDriverService.exe and 10remotehub-cli.exe..."
    cargo build --locked --release -p remotehub-win-driver-service --bin 10RemoteHubDriverService -p remotehub-cli --bin 10remotehub-cli
    if ($LASTEXITCODE -ne 0) { throw "cargo build helper binaries failed" }
} finally {
    Pop-Location
}

$WinBinsDir = Join-Path $DesktopDir "src-tauri\win-bins"
$VbCableStageDir = Join-Path $WinBinsDir "vbcable"
New-Item -ItemType Directory -Force -Path $VbCableStageDir | Out-Null
Copy-Item -Force (Join-Path $V1Dir "target\release\10RemoteHubDriverService.exe") (Join-Path $WinBinsDir "10RemoteHubDriverService.exe")
Copy-Item -Force (Join-Path $V1Dir "target\release\10remotehub-cli.exe") (Join-Path $WinBinsDir "10remotehub-cli.exe")
Assert-NoDynamicVcRuntimeImports -ExePath (Join-Path $WinBinsDir "10RemoteHubDriverService.exe")
Assert-NoDynamicVcRuntimeImports -ExePath (Join-Path $WinBinsDir "10remotehub-cli.exe")

$StagedVbCableZip = Join-Path $VbCableStageDir "VBCABLE_Driver_Pack45.zip"
if ($VbCableZip -and (Test-Path $VbCableZip)) {
    Write-Host "==> Staging provided official VB-CABLE archive: $VbCableZip"
    Copy-Item -Force $VbCableZip $StagedVbCableZip
} else {
    Write-Host "==> Downloading official VB-CABLE archive (AS IS, Donationware by VB-Audio)..."
    Invoke-WebRequest -Uri $VbCableUrl -OutFile $StagedVbCableZip -UseBasicParsing
}
$ActualVbSha = (Get-FileHash -Path $StagedVbCableZip -Algorithm SHA256).Hash.ToLowerInvariant()
if ($ActualVbSha -ne $VbCableExpectedSha256) {
    Remove-Item -Force -ErrorAction SilentlyContinue $StagedVbCableZip
    throw "VB-CABLE archive SHA-256 mismatch! expected=$VbCableExpectedSha256 actual=$ActualVbSha"
}
Write-Host "==> Verified official VB-CABLE archive SHA-256: $ActualVbSha"

$WinUHidStageDir = Join-Path $WinBinsDir "winuhid"
$WinUHidBundled = $false
$WinUHidRequired = @("WinUHidDriver.inf", "WinUHidDriver.cat", "WinUHidDriver.dll", "WinUHidCertificate.cer")
if ($WinUHidDir) {
    if (-not (Test-Path -LiteralPath $WinUHidDir)) {
        throw "Provided -WinUHidDir not found: $WinUHidDir"
    }
    New-Item -ItemType Directory -Force -Path $WinUHidStageDir | Out-Null
    foreach ($f in $WinUHidRequired) {
        $src = Join-Path $WinUHidDir $f
        if (-not (Test-Path -LiteralPath $src)) {
            throw "Missing required WinUHid driver file in -WinUHidDir: $src"
        }
        Copy-Item -Force $src (Join-Path $WinUHidStageDir $f)
    }
    $WinUHidBundled = $true
    Write-Host "==> Staged optional MIT WinUHid UMDF virtual keyboard driver from: $WinUHidDir"
} elseif ((Test-Path -LiteralPath $WinUHidStageDir) -and (@($WinUHidRequired | Where-Object { Test-Path -LiteralPath (Join-Path $WinUHidStageDir $_) }).Count -eq $WinUHidRequired.Count)) {
    $WinUHidBundled = $true
    Write-Host "==> Using existing staged WinUHid UMDF virtual keyboard driver in: $WinUHidStageDir"
} else {
    Write-Host "==> WinUHid driver package not provided (-WinUHidDir); building installer without optional Doubao virtual keyboard driver."
}

# Dynamic Tauri config override mapping helper executables & bundled VB-CABLE straight into $INSTDIR
$OverridePath = Join-Path $DesktopDir "src-tauri\tauri.windows-release.json"
$ResourcesMap = [ordered]@{
    "resources/pinyin-simp-dictionary.txt" = "resources/pinyin-simp-dictionary.txt"
    "resources/LICENSE-pinyin-simp.txt" = "resources/LICENSE-pinyin-simp.txt"
    "resources/AUTHORS-pinyin-simp.txt" = "resources/AUTHORS-pinyin-simp.txt"
    "resources/NOTICE-codec-g7221.md" = "resources/NOTICE-codec-g7221.md"
    "resources/NOTICE-codec-msbc.md" = "resources/NOTICE-codec-msbc.md"
    "resources/COPYING.LGPLv2.1" = "resources/COPYING.LGPLv2.1"
    "resources/NOTICE-vb-cable.txt" = "resources/NOTICE-vb-cable.txt"
    "resources/NOTICE-winuhid.txt" = "resources/NOTICE-winuhid.txt"
    "resources/NOTICE-bt-dongle-firmware.txt" = "resources/NOTICE-bt-dongle-firmware.txt"
    "resources/THIRD_PARTY_NOTICES.txt" = "resources/THIRD_PARTY_NOTICES.txt"
    "win-bins/10RemoteHubDriverService.exe" = "10RemoteHubDriverService.exe"
    "win-bins/10remotehub-cli.exe" = "10remotehub-cli.exe"
    "win-bins/vbcable/VBCABLE_Driver_Pack45.zip" = "vbcable/VBCABLE_Driver_Pack45.zip"
}
if ($WinUHidBundled) {
    foreach ($f in $WinUHidRequired) {
        $ResourcesMap["win-bins/winuhid/$f"] = "winuhid/$f"
    }
}
$OverrideJson = @{
    bundle = @{
        # Shown as the installer's agree-to-continue page: what gets installed and its effects.
        licenseFile = "nsis/install-notice.txt"
        resources = $ResourcesMap
    }
} | ConvertTo-Json -Depth 5
[System.IO.File]::WriteAllText($OverridePath, $OverrideJson, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "==> Building Tauri v2 NSIS Setup.exe..."
Push-Location $DesktopDir
try {
    pnpm install --frozen-lockfile --registry=https://registry.npmmirror.com
    if ($LASTEXITCODE -ne 0) { throw "pnpm install failed" }
    pnpm test
    if ($LASTEXITCODE -ne 0) { throw "pnpm test failed" }
    pnpm tauri build --bundles nsis --config $OverridePath
    if ($LASTEXITCODE -ne 0) { throw "pnpm tauri build failed" }
} finally {
    Pop-Location
    Remove-Item -Force -ErrorAction SilentlyContinue $OverridePath
}

$MainExe = Join-Path $DesktopDir "src-tauri\target\release\10RemoteHub.exe"
Assert-NoDynamicVcRuntimeImports -ExePath $MainExe

$NsisDir = Join-Path $DesktopDir "src-tauri\target\release\bundle\nsis"
$Exe = Get-ChildItem -Path $NsisDir -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $Exe) {
    throw "NSIS installer not found in $NsisDir"
}

$FinalExe = Join-Path $OutDir "10RemoteHub-$PkgVersion-win-x64-Setup.exe"
Copy-Item -Force $Exe.FullName $FinalExe

Write-Host "==> Running smoke tests..."
& $MainExe --smoke
if ($LASTEXITCODE -ne 0) { throw "10RemoteHub.exe --smoke failed" }
& (Join-Path $WinBinsDir "10RemoteHubDriverService.exe") --smoke
if ($LASTEXITCODE -ne 0) { throw "10RemoteHubDriverService.exe --smoke failed" }
& (Join-Path $WinBinsDir "10remotehub-cli.exe") actions kinds --json | Out-Null
if ($LASTEXITCODE -ne 0) { throw "10remotehub-cli.exe smoke failed" }

Write-Host "Built official Windows installer: $FinalExe"
