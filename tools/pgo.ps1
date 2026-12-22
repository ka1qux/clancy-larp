<#
  The profile-guided release build of clancy.exe (docs/pgo.md).

    Instrument  cargo build --profile pgo-gen -p clancy with -Cprofile-generate:
                target\pgo-gen\clancy.exe, which counts what it runs.
    Collect     one session of the game with that program; its counters land in
                target\pgo\raw\*.profraw (written every 20 s, apps\clancy\src\pgo.rs).
    Merge       llvm-profdata (the toolchain's llvm-tools) joins them into one
                .profdata (default target\pgo\clancy.profdata) and prints its SHA-256.
    Build       cargo build --release -p clancy with -Cprofile-use: the release
                target\release\clancy.exe, with a note beside it (clancy.exe.pgo)
                that tools\package.ps1 checks.
    Plain       the release target\release\clancy.exe without a profile, its paths
                remapped all the same (tools\package.ps1 -NoPgo packs it).
    Launcher    cargo build --release -p clancy-launcher, paths remapped the same way
                (it does not touch target\release\clancy.exe).

  Several stages run in the order above: -Stage Instrument,Collect,Merge,Build.
  Every cargo stage uses the same flags apart from the profile ones, paths remapped
  (the user's folders and this checkout's never reach the program; C and C++
  sources built by crates get /d1trimfile for theirs): the functions of the
  training build and of the final build then have the same names.

  Cargo stages (and Collect with -GameExe) wait while the hold file exists (a
  measurement running): -HoldFile, else the repository's git setting
  clancy.holdFile (git config clancy.holdFile <file>, kept out of the sources).

  Collect, either way:
    -Runner <script>  a script with the parameters -Name -Repo -Profile -Seconds -More
                      (-More a hashtable of environment variables for the game) that
                      starts the game from <Repo>\target\<Profile>\clancy.exe and ends it;
                      -RunnerArgs (a hashtable) adds its other parameters.
    -GameExe <file>   the title's executable: clancy.exe run <file> --execute, ended
                      after -Seconds.
  A run ended by force loses at most its last 20 s of counts.

  Usage:
    powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Instrument
    powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Collect -GameExe D:\Game\game_scarlett_master.exe -Seconds 600
    powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Merge,Build
    powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Build -ProfileData D:\symbols\1.12.0\clancy.profdata
    powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Plain,Launcher
#>
param(
    # Instrument, Collect, Merge, Build (or Plain), Launcher: one or several, in that order.
    [Parameter(Mandatory = $true)][string[]]$Stage,
    # The merged profile: written by Merge, read by Build.
    [string]$ProfileData,
    # Parallel jobs for cargo (a build of the whole program as one unit is heavy).
    [int]$Jobs = 6,
    # A file whose presence means "no build now" (a measurement running): cargo
    # stages wait until it is gone. Default: git config clancy.holdFile.
    [string]$HoldFile,
    # Collect:
    [string]$Runner,
    [hashtable]$RunnerArgs = @{},
    [string]$GameExe,
    [int]$Seconds = 600,
    [string]$Name = 'pgo-train',
    [hashtable]$More = @{},
    # Collect: keep the counts of earlier sessions (Instrument always clears them).
    [switch]$Keep
)

$ErrorActionPreference = 'Stop'
# (from -File, "a,b" comes as one string)
$Stage = @($Stage | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$known = 'Instrument', 'Collect', 'Merge', 'Build', 'Plain', 'Launcher'
foreach ($s in $Stage) { if ($s -notin $known) { throw "-Stage takes $($known -join ', '), not '$s'" } }
$Stage = @($known | Where-Object { $_ -in $Stage })
if ('Build' -in $Stage -and 'Plain' -in $Stage) { throw '-Stage takes Build or Plain, not both' }
$repo = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
# git names the default hold file and the commit in the release note.
$git = [bool](Get-Command git -ErrorAction SilentlyContinue)
if (-not $git) {
    if (-not $HoldFile) { throw 'git is not on the PATH: the hold file (git config clancy.holdFile) cannot be read. Put Git on the PATH, or pass -HoldFile <file>' }
    if ('Build' -in $Stage) { throw 'git is not on the PATH: -Stage Build writes the commit into the note beside clancy.exe. Put Git on the PATH' }
}
if (-not $HoldFile) { $HoldFile = (& git -C $repo config --get clancy.holdFile) | Select-Object -First 1 }
if ($HoldFile) { "hold file: $HoldFile" }
$pgoDir = Join-Path $repo 'target\pgo'
$raw = Join-Path $pgoDir 'raw'
if (-not $ProfileData) { $ProfileData = Join-Path $pgoDir 'clancy.profdata' }
$ProfileData = [IO.Path]::GetFullPath($ProfileData)
$genExe = Join-Path $repo 'target\pgo-gen\clancy.exe'
$relExe = Join-Path $repo 'target\release\clancy.exe'

function Get-Sha256([string]$path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }

# The toolchain's llvm-profdata (the same LLVM as rustc's), added with rustup when missing.
function Get-Profdata {
    $ErrorActionPreference = 'Continue'
    Push-Location $repo
    try {
        $sysroot = (& rustc --print sysroot).Trim()
        $host_ = ((& rustc -vV) | Where-Object { $_ -like 'host:*' }) -replace '^host:\s*', ''
        $tool = Join-Path $sysroot "lib\rustlib\$host_\bin\llvm-profdata.exe"
        if (-not (Test-Path -LiteralPath $tool)) {
            Write-Host 'llvm-profdata missing: rustup component add llvm-tools'
            & rustup component add llvm-tools | Out-Host
            if ($LASTEXITCODE -ne 0) { throw 'rustup component add llvm-tools failed' }
        }
        if (-not (Test-Path -LiteralPath $tool)) { throw "no $tool after rustup component add llvm-tools" }
        return $tool
    } finally { Pop-Location }
}

# The paths of the user's folders and of this checkout, as the program will name them.
function Get-RemapFlags {
    $cargoHome = $env:CARGO_HOME; if (-not $cargoHome) { $cargoHome = Join-Path $env:USERPROFILE '.cargo' }
    $rustupHome = $env:RUSTUP_HOME; if (-not $rustupHome) { $rustupHome = Join-Path $env:USERPROFILE '.rustup' }
    $pairs = [ordered]@{}
    $pairs[$env:USERPROFILE] = 'user'
    $pairs[[IO.Path]::GetFullPath($cargoHome)] = 'cargo'
    $pairs[[IO.Path]::GetFullPath($rustupHome)] = 'rustup'
    $pairs[$repo] = 'clancy'
    # A target folder that is a link to another disk: its real path too.
    $target = Get-Item -LiteralPath (Join-Path $repo 'target') -ErrorAction SilentlyContinue
    if ($target -and $target.LinkType) { $pairs[[string]@($target.Target)[0]] = 'clancy\target' }
    # rustc takes the last prefix that matches: the wider folders first.
    foreach ($from in $pairs.Keys) { '--remap-path-prefix'; "$from=$($pairs[$from])" }
}

# The same for C and C++ sources the crates build with cl.exe (__FILE__ in their asserts).
function Get-TrimFlags {
    $from = @($env:USERPROFILE, $repo)
    $target = Get-Item -LiteralPath (Join-Path $repo 'target') -ErrorAction SilentlyContinue
    if ($target -and $target.LinkType) { $from += [string]@($target.Target)[0] }
    # (the cc crate splits these variables at spaces)
    ($from | Where-Object { $_ -and $_ -notmatch '\s' } | ForEach-Object { "/d1trimfile:$($_.TrimEnd('\'))\" }) -join ' '
}

# -Game: before a session of the game, a hold that is a training run's own (its first line
# names pgo) or a queue's (it names fila, the queue that hands it over) is not waited for:
# the measurement holding it is this one. Before cargo every hold is waited for.
function Test-OwnHold {
    $first = Get-Content -LiteralPath $HoldFile -TotalCount 1 -ErrorAction SilentlyContinue
    return [bool]($first -match 'pgo|fila')
}
function Wait-Clear([switch]$Game) {
    if ($HoldFile) {
        while ((Test-Path -LiteralPath $HoldFile) -and -not ($Game -and (Test-OwnHold))) {
            "$(Get-Date -Format HH:mm:ss) waiting: $HoldFile is there"
            Start-Sleep -Seconds 60
        }
    }
    if (Get-Process clancy -ErrorAction SilentlyContinue) { throw 'clancy.exe is running: not beside the game' }
}

# cargo with this script's flags only (any RUSTFLAGS and CFLAGS of the shell set aside, then
# put back). CARGO_ENCODED_RUSTFLAGS also wins over a `rustflags` of .cargo/config.toml (there is
# none today): one added there has to be added here too.
function Invoke-Cargo([string[]]$CargoArgs, [string[]]$Flags) {
    Wait-Clear
    # cargo writes its progress to stderr: not an error of the script's.
    $ErrorActionPreference = 'Continue'
    $saved = @{}
    foreach ($k in 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_INCREMENTAL', 'CFLAGS', 'CXXFLAGS') { $saved[$k] = [Environment]::GetEnvironmentVariable($k) }
    if ($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS -or $env:CFLAGS -or $env:CXXFLAGS) { 'note: the shell''s RUSTFLAGS and CFLAGS are not used here' }
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    $env:CARGO_ENCODED_RUSTFLAGS = (@(Get-RemapFlags) + $Flags) -join [char]0x1f
    $env:CFLAGS = Get-TrimFlags
    $env:CXXFLAGS = $env:CFLAGS
    $env:CARGO_INCREMENTAL = '0'
    Push-Location $repo
    $start = Get-Date
    try {
        # (its lines as text: a caller that joins the streams sees no error records)
        & cargo @CargoArgs -j $Jobs --locked 2>&1 | ForEach-Object { "$_" }
        if ($LASTEXITCODE -ne 0) { throw "cargo $($CargoArgs -join ' ') failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
        foreach ($k in $saved.Keys) {
            if ($null -eq $saved[$k]) { Remove-Item "Env:$k" -ErrorAction SilentlyContinue } else { Set-Item "Env:$k" $saved[$k] }
        }
    }
    'cargo {0}: {1:N1} min' -f ($CargoArgs -join ' '), ((Get-Date) - $start).TotalMinutes
}

# The user's name must not be in a program that is given out, in any case, narrow or wide.
function Test-NoUserName([string]$exe) {
    $name = $env:USERNAME
    if (-not $name -or $name.Length -lt 3) { return }
    $bytes = [IO.File]::ReadAllBytes($exe)
    $narrow = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
    $wide = [Text.Encoding]::Unicode.GetString($bytes) + [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    foreach ($t in $narrow, $wide) {
        if ($t.IndexOf($name, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$exe holds the user name: a path was not remapped" }
    }
    "no user name in $exe"
}

# The note beside the release program: its hash, the profile's (or none), the commit and
# whether the sources had changes not committed (such a build cannot be made again).
function Write-Note([string]$file, [string]$profileSha) {
    $commit = (& git -C $repo rev-parse --short=12 HEAD).Trim()
    $dirty = [bool](& git -C $repo status --porcelain --untracked-files=no)
    if ($dirty) { 'WARNING: the sources have changes not committed: this build cannot be made again (dirty=true in the note)' }
    @(
        "exe_sha256=$(Get-Sha256 $relExe)"
        "profile_sha256=$profileSha"
        "commit=$commit"
        "dirty=$($dirty.ToString().ToLower())"
        "built=$(Get-Date -Format s)"
    ) | Out-File -Encoding ascii $file
    Get-Content -LiteralPath $file
}

function Invoke-Instrument {
    $null = Get-Profdata
    New-Item -ItemType Directory -Force $raw | Out-Null
    Invoke-Cargo @('build', '--profile', 'pgo-gen', '-p', 'clancy') @("-Cprofile-generate=$raw", '--cfg', 'clancy_pgo_gen')
    # Build scripts and macros were instrumented too and wrote their counts while building: not the game's.
    Get-ChildItem -LiteralPath $raw -Filter *.profraw | Remove-Item -Force
    "instrumented: $genExe ($([math]::Round((Get-Item $genExe).Length / 1MB, 1)) MB)"
}

function Invoke-Collect {
    if (-not (Test-Path -LiteralPath $genExe)) { throw "no $genExe`: run -Stage Instrument first" }
    New-Item -ItemType Directory -Force $raw | Out-Null
    if (-not $Keep) { Get-ChildItem -LiteralPath $raw -Filter *.profraw | Remove-Item -Force }
    # %m: the runtime adds each write to the file; %p: a file for each process.
    $env_ = @{ LLVM_PROFILE_FILE = (Join-Path $raw 'clancy-%m_%p.profraw') }
    foreach ($k in $More.Keys) { $env_[$k] = $More[$k] }
    $start = Get-Date
    if ($Runner) {
        & $Runner -Name $Name -Repo $repo -Profile 'pgo-gen' -Seconds $Seconds -More $env_ @RunnerArgs
    } elseif ($GameExe) {
        Wait-Clear -Game
        foreach ($k in $env_.Keys) { Set-Item "Env:$k" $env_[$k] }
        $p = Start-Process -FilePath $genExe -ArgumentList @('run', $GameExe, '--execute') -PassThru -WorkingDirectory $pgoDir
        if (-not $p.WaitForExit($Seconds * 1000)) { Stop-Process -Id $p.Id -Force }
    } else {
        throw 'Collect needs -Runner or -GameExe'
    }
    $files = @(Get-ChildItem -LiteralPath $raw -Filter *.profraw)
    if ($files.Count -eq 0) { throw "no counts in $raw`: the game did not run long enough (20 s) or not from $genExe" }
    'collected: {0} file(s), {1:N1} MB, {2:N1} min' -f $files.Count, (($files | Measure-Object Length -Sum).Sum / 1MB), ((Get-Date) - $start).TotalMinutes
}

function Invoke-Merge {
    $tool = Get-Profdata
    $ErrorActionPreference = 'Continue'
    $files = @(Get-ChildItem -LiteralPath $raw -Filter *.profraw)
    if ($files.Count -eq 0) { throw "no .profraw in $raw`: run -Stage Collect first" }
    New-Item -ItemType Directory -Force (Split-Path -Parent $ProfileData) | Out-Null
    # Into a new file first: the profile there is replaced only by a merge that worked. A
    # file cut short by a run ended during a write is left out (failure mode all: only all
    # of them bad fails), and named.
    $new = "$ProfileData.new"
    Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
    & $tool merge --failure-mode=all -o $new @($files.FullName) 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $new)) { throw "llvm-profdata merge failed ($LASTEXITCODE)" }
    Move-Item -LiteralPath $new -Destination $ProfileData -Force
    & $tool show $ProfileData | Where-Object { $_ -match 'Total functions|Maximum function count' }
    $sha = Get-Sha256 $ProfileData
    "$sha  $(Split-Path -Leaf $ProfileData)" | Out-File -Encoding ascii "$ProfileData.sha256"
    'profile: {0} ({1:N1} MB) sha256 {2}' -f $ProfileData, ((Get-Item $ProfileData).Length / 1MB), $sha
}

function Invoke-Build {
    if (-not (Test-Path -LiteralPath $ProfileData)) { throw "no $ProfileData`: run -Stage Merge first, or give -ProfileData" }
    Remove-Item -LiteralPath "$relExe.pgo" -Force -ErrorAction SilentlyContinue
    Invoke-Cargo @('build', '--release', '-p', 'clancy') @("-Cprofile-use=$ProfileData")
    Test-NoUserName $relExe
    'release (profile-guided): {0} ({1:N1} MB)' -f $relExe, ((Get-Item $relExe).Length / 1MB)
    Write-Note "$relExe.pgo" (Get-Sha256 $ProfileData)
}

function Invoke-Plain {
    Remove-Item -LiteralPath "$relExe.pgo" -Force -ErrorAction SilentlyContinue
    Invoke-Cargo @('build', '--release', '-p', 'clancy') @()
    Test-NoUserName $relExe
    'release (no profile): {0} ({1:N1} MB)' -f $relExe, ((Get-Item $relExe).Length / 1MB)
}

function Invoke-Launcher {
    Invoke-Cargo @('build', '--release', '-p', 'clancy-launcher') @()
    'launcher: {0}' -f (Join-Path $repo 'target\release\clancy-launcher.exe')
}

foreach ($s in $Stage) {
    "== $s"
    switch ($s) {
        'Instrument' { Invoke-Instrument }
        'Collect' { Invoke-Collect }
        'Merge' { Invoke-Merge }
        'Build' { Invoke-Build }
        'Plain' { Invoke-Plain }
        'Launcher' { Invoke-Launcher }
    }
}
