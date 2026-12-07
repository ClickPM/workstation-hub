# SPDX-License-Identifier: GPL-3.0-or-later
param([switch] $Diagnostics)
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string] $Program, [string[]] $ArgsToPass) {
    & $Program @ArgsToPass
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with $LASTEXITCODE" }
}

function Read-Utf8([string] $Path) {
    return [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
}

$root = $PSScriptRoot
$repo = Split-Path -Parent $root
$out = Join-Path $root 'out'
$tmp = Join-Path $out 'tmp'
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

$envNames = @('TMP', 'TEMP', 'WSUI_OUT', 'WSUI_IMGUI', 'WSUI_BINDINGS')
$envBackup = @{}
foreach ($name in $envNames) {
    $item = Get-Item -Path "Env:$name" -ErrorAction SilentlyContinue
    $envBackup[$name] = if ($null -ne $item) { $item.Value } else { $null }
}

try {
    $env:TMP = $tmp
    $env:TEMP = $tmp

    $pin = (Read-Utf8 (Join-Path $repo 'pins/upstream.json') | ConvertFrom-Json).'odin-imgui'
    $vendor = Join-Path $repo $pin.dest
    $vendorHeadLines = @(& git -C $vendor rev-parse HEAD 2>$null)
    if ($LASTEXITCODE -ne 0) { throw 'Run scripts/fetch-imgui.sh from the repository root first' }
    $vendorHead = if ($vendorHeadLines.Count -gt 0) { [string]$vendorHeadLines[0] } else { '' }
    if (-not $vendorHead) { throw 'Run scripts/fetch-imgui.sh from the repository root first' }
    if ($vendorHead.Trim() -ne $pin.commit) {
        throw "odin-imgui vendor HEAD is $vendorHead, expected $($pin.commit). Run scripts/fetch-imgui.sh from the repository root; this script does not re-fetch vendor."
    }
    $vendorStatus = @(& git -C $vendor status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0) { throw 'Unable to inspect odin-imgui vendor status' }
    if ($vendorStatus.Count -ne 0) { throw 'odin-imgui vendor has modified tracked files; refusing to build' }

    $imguiTag = "v$($pin.dear_imgui)"
    $premakeText = Read-Utf8 (Join-Path $vendor 'premake5.lua')
    $bindingsMatch = [regex]::Match($premakeText, 'dearBindings\s*=\s*"([^"]+)"')
    if (-not $bindingsMatch.Success) { throw 'Unable to derive Dear Bindings release from vendor premake5.lua' }
    $bindingsTag = $bindingsMatch.Groups[1].Value
    if (-not $bindingsTag.EndsWith("_ImGui_$imguiTag", [StringComparison]::Ordinal)) {
        throw 'Dear Bindings release does not match the ImGui pin'
    }

    $imgui = Join-Path $out "deps/imgui-$imguiTag"
    $generator = Join-Path $out "deps/dear-bindings-$bindingsTag"
    $bindings = Join-Path $out "generated/$bindingsTag"
    $venv = Join-Path $out 'venv-dear-bindings'
    $odinDeps = Join-Path $out 'odin'
    $stage = Join-Path $odinDeps 'imgui'
    New-Item -ItemType Directory -Force -Path $bindings, (Join-Path $stage 'backends/dx11'), (Join-Path $stage 'backends/win32') | Out-Null

    $imguiGitDir = Join-Path $imgui '.git'
    if (-not (Test-Path $imguiGitDir)) {
        if ((Test-Path $imgui) -and @(Get-ChildItem -Force $imgui).Count -ne 0) {
            throw "$imgui exists but is not an ImGui git checkout; refusing to reset or delete it"
        }
        Invoke-Checked 'git' @('clone', '--depth', '1', '--branch', $imguiTag, 'https://github.com/ocornut/imgui.git', $imgui)
    }
    $actualImguiTagLines = @(& git -C $imgui describe --tags --exact-match HEAD 2>$null)
    if ($LASTEXITCODE -ne 0) { throw "ImGui checkout does not exactly match $imguiTag" }
    $actualImguiTag = if ($actualImguiTagLines.Count -gt 0) { [string]$actualImguiTagLines[0] } else { '' }
    if ($actualImguiTag.Trim() -ne $imguiTag) {
        throw "ImGui checkout does not exactly match $imguiTag"
    }
    $imguiStatus = @(& git -C $imgui status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0) { throw 'Unable to inspect ImGui checkout status' }
    if ($imguiStatus.Count -ne 0) { throw 'ImGui checkout has modified tracked files; refusing to reset or delete it' }

    $generatorGitDir = Join-Path $generator '.git'
    if (-not (Test-Path $generatorGitDir)) {
        if ((Test-Path $generator) -and @(Get-ChildItem -Force $generator).Count -ne 0) {
            throw "$generator exists but is not a Dear Bindings git checkout; refusing to reset or delete it"
        }
        Invoke-Checked 'git' @('clone', '--depth', '1', '--branch', $bindingsTag, 'https://github.com/dearimgui/dear_bindings.git', $generator)
    }
    $actualBindingsTagLines = @(& git -C $generator describe --tags --exact-match --match $bindingsTag HEAD 2>$null)
    if ($LASTEXITCODE -ne 0) { throw "Dear Bindings generator checkout does not exactly match $bindingsTag" }
    $actualBindingsTag = if ($actualBindingsTagLines.Count -gt 0) { [string]$actualBindingsTagLines[0] } else { '' }
    if ($actualBindingsTag.Trim() -ne $bindingsTag) {
        throw "Dear Bindings generator checkout does not exactly match $bindingsTag"
    }
    $generatorStatus = @(& git -C $generator status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0) { throw 'Unable to inspect Dear Bindings generator checkout status' }
    if ($generatorStatus.Count -ne 0) { throw 'Dear Bindings generator checkout has modified tracked files; refusing to reset or delete it' }

    New-Item -ItemType Directory -Force -Path $bindings | Out-Null
    $dcimguiCpp = Join-Path $bindings 'dcimgui.cpp'
    $dcimguiHeader = Join-Path $bindings 'dcimgui.h'
    if (-not (Test-Path $dcimguiCpp) -or -not (Test-Path $dcimguiHeader)) {
        $venvPython = Join-Path $venv 'Scripts/python.exe'
        if (-not (Test-Path $venvPython)) {
            Invoke-Checked 'python.exe' @('-m', 'venv', $venv)
        }
        if (-not (Test-Path $venvPython)) { throw "Dear Bindings virtualenv python not found at $venvPython" }
        $requirements = Join-Path $generator 'requirements.txt'
        $requirementsDone = Join-Path $venv 'requirements.done'
        if (-not (Test-Path $requirementsDone)) {
            Invoke-Checked $venvPython @('-B','-m', 'pip', 'install', '--disable-pip-version-check','--no-cache-dir', '-r', $requirements)
            New-Item -ItemType File -Force -Path $requirementsDone | Out-Null
        }
        Invoke-Checked $venvPython @('-B',(Join-Path $generator 'dear_bindings.py'), '--nogeneratedefaultargfunctions', '-o', (Join-Path $bindings 'dcimgui'), (Join-Path $imgui 'imgui.h'))
    }
    if (-not (Test-Path $dcimguiCpp) -or -not (Test-Path $dcimguiHeader)) {
        throw 'Generated dcimgui.cpp or dcimgui.h is missing'
    }
    $generatedText = Read-Utf8 $dcimguiCpp
    if (-not ([regex]::IsMatch($generatedText, '(?s)ImGui_SetNextWindowPos\s*\([^)]*ImGuiCond\s+cond[^)]*ImVec2\s+pivot'))) {
        throw 'Generated ImGui_SetNextWindowPos does not match the pinned Capati full signature'
    }
    if (-not ([regex]::IsMatch($generatedText, '(?s)ImDrawList_AddRectFilled\s*\([^)]*float\s+rounding[^)]*ImDrawFlags\s+flags'))) {
        throw 'Generated ImDrawList_AddRectFilled does not match the pinned Capati full signature'
    }

    Copy-Item -LiteralPath (Join-Path $vendor 'imgui.odin') -Destination (Join-Path $stage 'imgui.odin') -Force
    Copy-Item -LiteralPath (Join-Path $vendor 'backends/dx11/imgui_impl_dx11.odin') -Destination (Join-Path $stage 'backends/dx11/imgui_impl_dx11.odin') -Force
    Copy-Item -LiteralPath (Join-Path $vendor 'backends/win32/imgui_impl_win32.odin') -Destination (Join-Path $stage 'backends/win32/imgui_impl_win32.odin') -Force

    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $vsLines = @(& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
    $vs = if ($vsLines.Count -gt 0) { [string]$vsLines[0] } else { '' }
    if (-not $vs) { throw 'MSVC Build Tools installation not found' }
    $msbuild = Join-Path $vs.Trim() 'MSBuild/Current/Bin/MSBuild.exe'
    if (-not (Test-Path $msbuild)) { throw "MSBuild not found at $msbuild" }

    $env:WSUI_OUT = $out
    $env:WSUI_IMGUI = $imgui
    $env:WSUI_BINDINGS = $bindings

    $premakeFile = Join-Path $root 'premake5.lua'
    Push-Location $root
    try {
        Invoke-Checked 'premake5' @("--file=$premakeFile", 'vs2022')
    } finally {
        Pop-Location
    }
    $solution = Join-Path $out 'vs/ws-ui.sln'
    Invoke-Checked $msbuild @($solution, '/nologo', '/m', '/p:Configuration=Release')

    if ($Diagnostics) {
        $diagnosticsOut = Join-Path $out 'diagnostics'
        New-Item -ItemType Directory -Force -Path $diagnosticsOut | Out-Null
        $exe = Join-Path $diagnosticsOut 'ws-ui.exe'
        $pdb = Join-Path $diagnosticsOut 'ws-ui.pdb'
    } else {
        $exe = Join-Path $out 'ws-ui.exe'
        $pdb = Join-Path $out 'ws-ui.pdb'
    }
    $appRc = Join-Path $root 'assets/app.rc'
    $odinFlags = @('build', $root, '-debug', '-o:speed', '-linker:msvc', '-subsystem:windows', "-resource:$appRc", "-collection:wsui_deps=$odinDeps", "-out:$exe", "-pdb-name:$pdb", '-extra-linker-flags:/DEBUG:FULL user32.lib imm32.lib shell32.lib')
    if ($Diagnostics) {
        $odinFlags += '-define:WS_UI_DIAGNOSTICS=true'
    }
    Invoke-Checked 'odin' $odinFlags
    Write-Output "Built $exe"
} finally {
    foreach ($name in $envNames) {
        if ($null -eq $envBackup[$name]) {
            Remove-Item -Path "Env:$name" -ErrorAction SilentlyContinue
        } else {
            Set-Item -Path "Env:$name" -Value $envBackup[$name]
        }
    }
}
