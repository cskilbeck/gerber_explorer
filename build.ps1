<#
.SYNOPSIS
    Builds (and optionally tests or runs) Gerber Viewer on Windows.
    By default, builds all versions (Debug and Release across all detected toolchains: msvc, clang, gcc).

.EXAMPLE
    .\build.ps1
    Builds Debug and Release across all installed toolchains (msvc, clang, gcc).

.EXAMPLE
    .\build.ps1 -Test
    Builds all versions and runs CTest on each.

.EXAMPLE
    .\build.ps1 -Config Release -Toolchain msvc -Run
    Builds only Release with MSVC and launches gerber_viewer.exe.

.EXAMPLE
    .\build.ps1 -Config Debug,Release -Toolchain msvc,clang -Test
    Builds Debug and Release with MSVC and Clang-CL and runs CTest.

.EXAMPLE
    .\build.ps1 -List
    Shows detected toolchains and the build matrix without building.
#>
[CmdletBinding()]
param(
    [ValidateSet("All", "Debug", "Release", "RelWithDebInfo")]
    [string[]]$Config = @("All"),

    [ValidateSet("all", "msvc", "clang", "gcc")]
    [string[]]$Toolchain = @("all"),

    [string[]]$Targets = @("gerber_viewer"),

    [switch]$Test,
    [switch]$Run,
    [switch]$Clean,
    [switch]$StaticRuntime,
    [switch]$KeepGoing,
    [switch]$List,

    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$RunArgs
)

$ErrorActionPreference = "Stop"

$RootDir = $PSScriptRoot

# Expand Config list ("All" -> Debug + Release)
$Configs = @()
foreach ($c in $Config) {
    if ($c -eq "All") {
        foreach ($d in @("Debug", "Release")) {
            if ($Configs -notcontains $d) { $Configs += $d }
        }
    } elseif ($Configs -notcontains $c) {
        $Configs += $c
    }
}

# Expand Targets when -Test is specified
$BuildTargets = @($Targets)
if ($Test) {
    foreach ($t in @("gerber_lib_tests", "i18n_tests")) {
        if ($BuildTargets -notcontains $t) {
            $BuildTargets += $t
        }
    }
}

# Save baseline process environment so toolchains never contaminate one another
$OriginalEnv = @{}
foreach ($entry in [System.Environment]::GetEnvironmentVariables("Process").GetEnumerator()) {
    $OriginalEnv[$entry.Key] = $entry.Value
}

function Restore-BaselineEnv {
    $currentKeys = @([System.Environment]::GetEnvironmentVariables("Process").Keys)
    foreach ($k in $currentKeys) {
        if (-not $OriginalEnv.ContainsKey($k)) {
            [System.Environment]::SetEnvironmentVariable($k, $null, "Process")
        }
    }
    foreach ($k in $OriginalEnv.Keys) {
        [System.Environment]::SetEnvironmentVariable($k, $OriginalEnv[$k], "Process")
    }
}

function Find-VsVars {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vsPath) {
            $candidate = Join-Path $vsPath "VC\Auxiliary\Build\vcvarsall.bat"
            if (Test-Path $candidate) { return $candidate }
        }
    }
    foreach ($edition in @("Community", "Professional", "Enterprise", "BuildTools")) {
        $fallback = "C:\Program Files\Microsoft Visual Studio\2022\$edition\VC\Auxiliary\Build\vcvarsall.bat"
        if (Test-Path $fallback) { return $fallback }
    }
    return $null
}

$script:CachedVsEnv = $null
function Import-VsDevEnv {
    if ($null -eq $script:CachedVsEnv) {
        $vcvars = Find-VsVars
        if (-not $vcvars) {
            throw "Could not locate Visual Studio vcvarsall.bat."
        }
        $envDump = cmd /c "`"$vcvars`" x64 >nul && set"
        if ($LASTEXITCODE -ne 0) {
            throw "vcvarsall.bat failed with exit code $LASTEXITCODE"
        }
        $parsed = @{}
        foreach ($line in $envDump) {
            if ($line -match '^([^=]+)=(.*)$') {
                $parsed[$Matches[1]] = $Matches[2]
            }
        }
        $script:CachedVsEnv = $parsed
    }

    Restore-BaselineEnv
    foreach ($k in $script:CachedVsEnv.Keys) {
        [System.Environment]::SetEnvironmentVariable($k, $script:CachedVsEnv[$k], "Process")
    }
}

function Find-ClangClDir {
    $cmd = Get-Command clang-cl.exe -ErrorAction SilentlyContinue
    if ($cmd) { return Split-Path -Parent $cmd.Source }

    $candidates = @(
        "C:\Program Files\LLVM\bin",
        "C:\Program Files\Microsoft Visual Studio\2022\*\VC\Tools\Llvm\x64\bin"
    )
    foreach ($pattern in $candidates) {
        $found = Get-Item $pattern -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if ($found -and (Test-Path (Join-Path $found.FullName "clang-cl.exe"))) {
            return $found.FullName
        }
    }
    return $null
}

function Find-MinGwDir {
    $cmd = Get-Command g++.exe -ErrorAction SilentlyContinue
    if ($cmd) { return Split-Path -Parent $cmd.Source }

    $candidates = @(
        "C:\Program Files\JetBrains\CLion*\bin\mingw\bin",
        "C:\msys64\ucrt64\bin",
        "C:\msys64\mingw64\bin"
    )
    foreach ($pattern in $candidates) {
        $found = Get-Item $pattern -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if ($found -and (Test-Path (Join-Path $found.FullName "g++.exe"))) {
            return $found.FullName
        }
    }
    return $null
}

function Find-NinjaDir {
    $cmd = Get-Command ninja.exe -ErrorAction SilentlyContinue
    if ($cmd) { return Split-Path -Parent $cmd.Source }

    $candidates = @(
        "C:\Program Files\JetBrains\CLion*\bin\ninja\win\x64",
        "C:\Program Files\Microsoft Visual Studio\2022\*\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja"
    )
    foreach ($pattern in $candidates) {
        $found = Get-Item $pattern -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if ($found -and (Test-Path (Join-Path $found.FullName "ninja.exe"))) {
            return $found.FullName
        }
    }
    return $null
}

# Probe available toolchains
$HasMsvc  = $null -ne (Find-VsVars)
$ClangDir = Find-ClangClDir
$HasClang = $HasMsvc -and ($null -ne $ClangDir)
$MinGwDir = Find-MinGwDir
$HasGcc   = $null -ne $MinGwDir
$NinjaDir = Find-NinjaDir

# Expand Toolchain list ("all" -> all detected installed toolchains)
$Toolchains = @()
$ExplicitToolchains = $false
foreach ($tc in $Toolchain) {
    if ($tc -eq "all") {
        if ($HasMsvc  -and ($Toolchains -notcontains "msvc"))  { $Toolchains += "msvc" }
        if ($HasClang -and ($Toolchains -notcontains "clang")) { $Toolchains += "clang" }
        if ($HasGcc   -and ($Toolchains -notcontains "gcc"))   { $Toolchains += "gcc" }
    } else {
        $ExplicitToolchains = $true
        if ($Toolchains -notcontains $tc) { $Toolchains += $tc }
    }
}

if ($Toolchains.Count -eq 0) {
    throw "No supported C++ toolchains found (checked MSVC, Clang-CL, and MinGW GCC)."
}

if ($List) {
    Write-Host "Detected Windows toolchains:" -ForegroundColor Cyan
    Write-Host "  msvc  : $(if ($HasMsvc)  { 'available' } else { 'not found' })"
    Write-Host "  clang : $(if ($HasClang) { "available ($ClangDir)" } else { 'not found' })"
    Write-Host "  gcc   : $(if ($HasGcc)   { "available ($MinGwDir)" } else { 'not found' })"
    Write-Host ""
    Write-Host "Planned builds ($($Toolchains.Count * $Configs.Count)):" -ForegroundColor Cyan
    foreach ($tc in $Toolchains) {
        foreach ($cfg in $Configs) {
            Write-Host "  cmake-build-$($cfg.ToLowerInvariant())-$tc  [$cfg / $tc]"
        }
    }
    exit 0
}

function Enter-ToolchainEnv([string]$tc) {
    if ($tc -eq "gcc") {
        Restore-BaselineEnv
        if (-not $MinGwDir) {
            throw "Could not locate MinGW g++.exe on PATH or in standard JetBrains/MSYS2 locations."
        }
        $env:PATH = "$MinGwDir;$env:PATH"
        if ($NinjaDir -and -not (Get-Command ninja.exe -ErrorAction SilentlyContinue)) {
            $env:PATH = "$NinjaDir;$env:PATH"
        }
    } elseif ($tc -eq "clang") {
        Import-VsDevEnv
        if (-not $ClangDir) {
            throw "Could not locate clang-cl.exe on PATH or in standard LLVM/Visual Studio locations."
        }
        $env:PATH = "$ClangDir;$env:PATH"
    } else {
        Import-VsDevEnv
    }
}

$Results = @()
$RunCandidate = $null
$Failures = 0

Push-Location $RootDir
try {
    foreach ($tc in $Toolchains) {
        foreach ($cfg in $Configs) {
            $buildDirName = "cmake-build-$($cfg.ToLowerInvariant())-$tc"
            $buildDir = Join-Path $RootDir $buildDirName
            $sw = [System.Diagnostics.Stopwatch]::StartNew()
            $status = "PASS"
            $detail = ""

            Write-Host ""
            Write-Host "============================================================" -ForegroundColor DarkCyan
            Write-Host " [$cfg / $tc] $buildDirName" -ForegroundColor Cyan
            Write-Host "============================================================" -ForegroundColor DarkCyan

            try {
                Enter-ToolchainEnv $tc

                if ($Clean -and (Test-Path $buildDir)) {
                    Write-Host "Cleaning $buildDirName..." -ForegroundColor Yellow
                    Remove-Item -Recurse -Force $buildDir
                }

                if (-not (Test-Path (Join-Path $buildDir "CMakeCache.txt"))) {
                    Write-Host "Configuring $buildDirName..." -ForegroundColor Cyan
                    $cmakeArgs = @(
                        "-S", $RootDir,
                        "-B", $buildDir,
                        "-G", "Ninja",
                        "-DCMAKE_BUILD_TYPE=$cfg"
                    )
                    if ($StaticRuntime) {
                        $cmakeArgs += "-DSTATIC_RUNTIME=ON"
                    }
                    if ($tc -eq "clang") {
                        $cmakeArgs += @("-DCMAKE_C_COMPILER=clang-cl", "-DCMAKE_CXX_COMPILER=clang-cl")
                    } elseif ($tc -eq "gcc") {
                        $cmakeArgs += @("-DCMAKE_C_COMPILER=gcc", "-DCMAKE_CXX_COMPILER=g++")
                    } else {
                        $cmakeArgs += @("-DCMAKE_C_COMPILER=cl", "-DCMAKE_CXX_COMPILER=cl")
                    }
                    & cmake @cmakeArgs
                    if ($LASTEXITCODE -ne 0) { throw "CMake configure failed (exit code $LASTEXITCODE)" }
                }

                Write-Host "Building $($BuildTargets -join ', ') in $buildDirName..." -ForegroundColor Cyan
                $buildArgs = @("--build", $buildDir, "--parallel", "--target") + $BuildTargets
                & cmake @buildArgs
                if ($LASTEXITCODE -ne 0) { throw "CMake build failed (exit code $LASTEXITCODE)" }

                if ($Test) {
                    Write-Host "Running CTest in $buildDirName..." -ForegroundColor Cyan
                    & ctest --test-dir $buildDir --output-on-failure
                    if ($LASTEXITCODE -ne 0) { throw "CTest failed (exit code $LASTEXITCODE)" }
                }

                $exePath = Join-Path $buildDir "gerber_viewer\gerber_viewer.exe"
                if (Test-Path $exePath) {
                    $sizeMb = [math]::Round((Get-Item $exePath).Length / 1MB, 2)
                    $detail = "$sizeMb MB ($exePath)"
                    Write-Host "Built: $exePath ($sizeMb MB)" -ForegroundColor Green
                    if ($cfg -eq "Release" -or $null -eq $RunCandidate) {
                        $RunCandidate = $exePath
                    }
                }
            } catch {
                $status = "FAIL"
                $detail = $_.Exception.Message
                $Failures++
                Write-Host "FAILED [$cfg / $tc]: $detail" -ForegroundColor Red
                if (-not $KeepGoing) {
                    $sw.Stop()
                    $Results += [pscustomobject]@{
                        Config    = $cfg
                        Toolchain = $tc
                        Status    = $status
                        Duration  = "{0:N1}s" -f $sw.Elapsed.TotalSeconds
                        Output    = $detail
                    }
                    break
                }
            }

            $sw.Stop()
            $Results += [pscustomobject]@{
                Config    = $cfg
                Toolchain = $tc
                Status    = $status
                Duration  = "{0:N1}s" -f $sw.Elapsed.TotalSeconds
                Output    = $detail
            }
        }
        if ($Failures -gt 0 -and -not $KeepGoing) { break }
    }

    if ($Results.Count -gt 1 -or $Failures -gt 0) {
        Write-Host ""
        Write-Host "Build Summary:" -ForegroundColor Cyan
        $Results | Format-Table -AutoSize | Out-Host
    }

    if ($Failures -gt 0) {
        exit 1
    }

    if ($Run -and $RunCandidate) {
        Write-Host "Launching $RunCandidate..." -ForegroundColor Cyan
        if ($RunArgs -and $RunArgs.Count -gt 0) {
            & $RunCandidate @RunArgs
        } else {
            & $RunCandidate
        }
    }
} finally {
    Restore-BaselineEnv
    Pop-Location
}
