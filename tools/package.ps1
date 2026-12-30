<#
  Makes a folder ready to play from a release build of this repository:

    <Out>\Clancy Launcher.exe           target\release\clancy-launcher.exe (the launcher)
    <Out>\Clancy.cmd                    opens it (launcher\; older launchers reopen by it)
    <Out>\nvidia-shader-heap.cmd        launcher\
    <Out>\bin\clancy.exe                 target\release\clancy.exe
    <Out>\bin\clancy-crash-dump.exe      target\release\clancy-crash-dump.exe (writes a crash's dump)
    <Out>\bin\shader-replace\            target\shader-replace (both heap sizes)
    <Out>\bin\D3D12\                     to fill: the Agility SDK (below)
    <Out>\bin\fsr\                       optional: AMD FidelityFX (below)
    <Out>\README.txt

  Nothing from the game and no third-party binary is copied: the two folders
  to fill get a note of where their files come from.

  Usage:  powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Build,Launcher   (docs/pgo.md)
          powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Out C:\Games\Clancy

  clancy.exe is the profile-guided build of tools\pgo.ps1: the note it leaves beside the
  program (clancy.exe.pgo) has to name this very file. A later `cargo build --release -p clancy`
  (also one with `-p clancy-launcher`) replaces it with a plain build, and this script refuses.
  -NoPgo: pack a release build without a profile (tools\pgo.ps1 -Stage Plain).
  No program may hold the user's name: a plain `cargo build` leaves the paths of the
  user's folders in it; tools\pgo.ps1 builds with them remapped (--remap-path-prefix, and
  /d1trimfile for C and C++). The one exception is the launcher's PIX code
  (apps\clancy-launcher\src\paths.rs, PIX_CODE), which names the receiver on purpose:
  exactly that text is allowed in the launcher, nothing else.

  -Native <folder>: pack the native engine too (tools\pgo.ps1 -Stage Native; off without it).

  -Approved <folder>: a folder of launchers already shipped and found clean by antivirus
  programs, each named <key>.exe. The key is of the launcher's sources (apps\clancy-launcher,
  crates\clancy-net at HEAD) and of the versions of the libraries it is built with (Cargo.lock
  without Clancy's own crates), not of Clancy's version: while they do not change, the approved
  launcher is shipped as it was (the same file, the same SHA-256, nothing for an antivirus
  vendor to look at again), else the new build, and the key is printed to file it under once
  it is found clean. A build of the same sources is not the same file (the crates' version is
  in its symbols), hence the folder.
#>
param([Parameter(Mandatory = $true)][string]$Out, [string]$Approved, [switch]$NoPgo, [string]$Native)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = Join-Path $repo 'target\release\clancy.exe'
$crashDump = Join-Path $repo 'target\release\clancy-crash-dump.exe'
$launcher = Join-Path $repo 'target\release\clancy-launcher.exe'
$replace = Join-Path $repo 'target\shader-replace'
if (-not (Test-Path -LiteralPath $exe)) { throw "no ${exe}: run tools\pgo.ps1 -Stage Build (or Plain) first" }
if (-not (Test-Path -LiteralPath $crashDump)) { throw "no ${crashDump}: run tools\pgo.ps1 -Stage Build (or Plain) first" }
if (-not (Test-Path -LiteralPath $launcher)) { throw "no ${launcher}: run tools\pgo.ps1 -Stage Launcher first" }
if (-not (Test-Path -LiteralPath $replace)) { throw "no ${replace}: the release build makes it" }

# The profile-guided build (see -NoPgo).
if (-not $NoPgo) {
    $note = "$exe.pgo"
    if (-not (Test-Path -LiteralPath $note)) { throw "no ${note}: build clancy.exe with tools\pgo.ps1 -Stage Build (docs/pgo.md), or pass -NoPgo" }
    $want = @(@(Get-Content -LiteralPath $note | Where-Object { $_ -like 'exe_sha256=*' }) -replace '^exe_sha256=', '')
    $have = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash.ToLowerInvariant()
    if ($want.Count -ne 1) { throw "$note has no single exe_sha256 line: run tools\pgo.ps1 -Stage Build again" }
    if ($want[0] -ne $have) { throw "$exe is not the one tools\pgo.ps1 built (a later cargo build replaced it): run tools\pgo.ps1 -Stage Build again, or pass -NoPgo" }
    "clancy.exe: profile-guided ($((Get-Content -LiteralPath $note | Where-Object { $_ -like 'profile_sha256=*' })))"
    if (Get-Content -LiteralPath $note | Where-Object { $_ -eq 'dirty=true' }) { 'WARNING: built from sources with changes not committed (dirty=true): it cannot be made again' }
} else {
    'clancy.exe: a plain release build (-NoPgo)'
}

# The user's name in a program means a path the build did not remap. Any case, narrow or
# wide; only the exact texts of -Allowed (ordinal, case kept) are taken out first.
function Test-NoUserName([string]$file, [string[]]$Allowed = @()) {
    $name = $env:USERNAME
    if (-not $name -or $name.Length -lt 3) { return }
    $bytes = [IO.File]::ReadAllBytes($file)
    $narrow = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
    $wide = [Text.Encoding]::Unicode.GetString($bytes) + [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    foreach ($t in $narrow, $wide) {
        foreach ($a in $Allowed) { if ($a) { $t = $t.Replace($a, '') } }
        if ($t.IndexOf($name, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "$file holds the user name: build it with the paths remapped (tools\pgo.ps1 -Stage Build, Plain or Launcher; by hand, RUSTFLAGS with --remap-path-prefix for the user's folder, .cargo, .rustup and the checkout, and CFLAGS/CXXFLAGS with /d1trimfile)"
        }
    }
}
Test-NoUserName $exe
Test-NoUserName $crashDump

# The launcher's key (see -Approved).
function Get-LauncherKey {
    $trees = & git -C $repo rev-parse 'HEAD:apps/clancy-launcher' 'HEAD:crates/clancy-net'
    if ($LASTEXITCODE -ne 0) { throw 'git could not name the launcher sources' }
    $lock = [IO.File]::ReadAllText((Join-Path $repo 'Cargo.lock')) -replace "`r", ''
    $others = ($lock -split "`n`n" | Where-Object { $_ -notmatch '(?m)^name = "clancy' }) -join "`n`n"
    $bytes = [Text.Encoding]::UTF8.GetBytes(($trees -join "`n") + "`n" + $others)
    $sha = [Security.Cryptography.SHA256]::Create().ComputeHash($bytes)
    return (($sha | ForEach-Object { $_.ToString('x2') }) -join '').Substring(0, 16)
}
if ($Approved) {
    $key = Get-LauncherKey
    $pinned = Join-Path $Approved "$key.exe"
    if (Test-Path -LiteralPath $pinned) {
        $launcher = $pinned
        "launcher: the approved one ($key)"
    } else {
        "launcher: a new build; once it is found clean, copy it to $pinned"
    }
}

# The launcher's PIX code names the receiver on purpose: that exact text, and only it.
$pix = [regex]::Match([IO.File]::ReadAllText((Join-Path $repo 'apps\clancy-launcher\src\paths.rs')), 'PIX_CODE: &str = "([^"]+)"').Groups[1].Value
if (-not $pix) { throw 'PIX_CODE not found in apps\clancy-launcher\src\paths.rs' }
Test-NoUserName $launcher -Allowed $pix

$bin = Join-Path $Out 'bin'
New-Item -ItemType Directory -Force $bin, (Join-Path $bin 'D3D12'), (Join-Path $bin 'fsr') | Out-Null
Copy-Item -LiteralPath $exe, $crashDump -Destination $bin -Force
# The native engine's own files (-Native: the folder of its release build, with render.pipelines, the
# created-pipelines.bin of our own long runs: hashes and states only). The rest is made on
# the player's PC, from the player's own game.
if ($Native) {
    $folder = Join-Path $bin 'native'
    New-Item -ItemType Directory -Force $folder | Out-Null
    foreach ($name in 'clancy_native.dll', 'clancy-native.exe', 'render.pipelines') {
        $file = Join-Path $Native $name
        if (-not (Test-Path -LiteralPath $file)) { throw "no ${file}: tools\pgo.ps1 -Stage Native (render.pipelines: copied there by hand)" }
        Test-NoUserName $file
        Copy-Item -LiteralPath $file -Destination $folder -Force
    }
    Copy-Item -LiteralPath (Join-Path $repo 'native\NOTICE.md'), (Join-Path $repo 'native\THIRD-PARTY-NOTICES.md') -Destination $folder -Force
}
$target = Join-Path $bin 'shader-replace'
if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
Copy-Item -LiteralPath $replace -Destination $target -Recurse
Copy-Item -LiteralPath $launcher -Destination (Join-Path $Out 'Clancy Launcher.exe') -Force
$launcherFiles = 'Clancy.cmd', 'nvidia-shader-heap.cmd' | ForEach-Object { Join-Path $repo "launcher\$_" }
Copy-Item -LiteralPath $launcherFiles -Destination $Out -Force
# The license (GPL-3.0-or-later) and where the code came from, with every copy.
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE'), (Join-Path $repo 'NOTICE'), (Join-Path $repo 'VERSION') -Destination $Out -Force

$agility = @'
Clancy Launcher.exe (in the folder above) puts them here: it downloads them
from nuget.org and checks their SHA-256 and Microsoft's signature. By hand:
D3D12Core.dll and d3d12SDKLayers.dll of Microsoft's Agility SDK
1.620.2: the NuGet package Microsoft.Direct3D.D3D12, version 1.620.2
(https://www.nuget.org/packages/Microsoft.Direct3D.D3D12/1.620.2), folder
build\native\bin\x64 inside the .nupkg (a zip). Without them no device is made.
'@
$fsr = @'
Optional. Clancy Launcher.exe (in the folder above) puts them here: it
downloads them from AMD's GitHub and checks their SHA-256 and AMD's signature. By hand,
for FSR as anti-aliasing: amd_fidelityfx_loader_dx12.dll and
amd_fidelityfx_upscaler_dx12.dll (and amd_fidelityfx_framegeneration_dx12.dll
for its frame generation) from AMD's FidelityFX SDK, folder
Kits\FidelityFX\signedbin (https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK).
Without them the game's own anti-aliasing is used.
'@
[IO.File]::WriteAllText((Join-Path $bin 'D3D12\WHAT-GOES-HERE.txt'), $agility)
[IO.File]::WriteAllText((Join-Path $bin 'fsr\WHAT-GOES-HERE.txt'), $fsr)

$readme = @'
Clancy - how to install and play   (em portugues: LEIA-ME.txt)
================================

Clancy runs the Xbox Series game on Windows, using YOUR copy of the game
(the folder with game_scarlett_master.exe). The game is not included.

1. Double-click  Clancy Launcher.exe
   The first time it asks to download DirectX 12 (from Microsoft) and FSR
   (from AMD), and checks the files are the genuine ones. Answer Yes.
   You only do this once.

2. NVIDIA GeForce RTX only (GeForce GTX is not supported) - DO NOT SKIP
   if you use the Normal (classic) engine:
   right-click  nvidia-shader-heap.cmd  > Run as administrator, once.
   It raises the driver's shader heap for clancy.exe to 2048 MB. Without it
   the game closes after a while with "Device Lost" (0x887A0005). In the
   default Native engine, set it from F1 > Memory > NVIDIA shader heap.
   AMD and Intel cards skip this step.

3. In the Clancy Launcher window, on the "Home" page, press "Browse..." and pick the folder of your copy of
   the game. Open "Status", on the same page: every dot should turn green.

4. Press  PLAY

   The first time takes 10 to 30 minutes: Clancy prepares the game's shaders
   for your graphics card (a counter shows at the top of the window). This
   happens only once; afterwards the game starts in seconds.

If Windows says "Windows protected your PC": click "More info", then
"Run anyway".

In the game: F10 (or F1) opens Clancy's menu; F3 shows/hides the performance
panel and F9 cycles its size (Normal engine: F10 and F9).
Your saves stay in the data\ folder here.

Full guide and help: https://github.com/ka1qux/clancy-larp#install-and-play
'@
[IO.File]::WriteAllText((Join-Path $Out 'README.txt'), $readme)
# The same in Portuguese, UTF-8 with a byte-order mark so Notepad shows its accents.
$leia = [IO.File]::ReadAllText((Join-Path $repo 'launcher\LEIA-ME.txt'), [Text.Encoding]::UTF8)
[IO.File]::WriteAllText((Join-Path $Out 'LEIA-ME.txt'), $leia, [Text.UTF8Encoding]::new($true))
"Ready: $Out (Clancy Launcher.exe there offers the DLLs at its first open)"
