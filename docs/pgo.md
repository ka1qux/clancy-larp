# The release build: whole-program LTO and profile-guided optimization

The published `clancy.exe` is built in two ways that change only the host
machine code, never what it computes:

- **The release profile** (`Cargo.toml`, `[profile.release]`): `lto = "fat"`
  and `codegen-units = 1`. The program is optimized as one unit, so a title
  call that enters `clancy-hle` and crosses into `clancy-gpu` can be inlined
  across both crates. `panic` stays at unwinding: hooks the title calls catch
  a panic instead of ending the game. `diag` and `tracy` inherit it, so their
  measurements stand for the release build.
- **Profile-guided optimization (PGO)**: an instrumented build plays a session
  of the game and counts which branches and calls run; the release build is
  then compiled with those counts (`-Cprofile-use`): hot code laid out
  together and inlined, cold code moved aside.

Neither touches the shader translator's output (the cache key is the
translator's source text, `docs/shader-cache.md`): no shader is translated
again. Rust has no fast-math, so floating-point results are the same.

## Build time and size

PLACEHOLDER

## Steps

`tools\pgo.ps1` runs each stage; several in one call run in this order.

```powershell
# 1. The instrumented program: target\pgo-gen\clancy.exe (its own folder; the
#    release build stays). Adds the toolchain's llvm-tools with rustup if missing.
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Instrument

# 2. A session of the game with it (below), then join the counts into one profile:
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Collect,Merge -GameExe D:\Game\game_scarlett_master.exe -Seconds 600

# 3. The release program with the profile: target\release\clancy.exe and, beside
#    it, clancy.exe.pgo (the program's and the profile's SHA-256, the commit).
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Build

# 4. The launcher alone (building `-p clancy` again would replace the PGO build),
#    then the folder to ship.
cargo build --release -p clancy-launcher
powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Out C:\Games\Clancy
```

`package.ps1` refuses a `clancy.exe` whose SHA-256 is not the one in
`clancy.exe.pgo` (a later `cargo build` replaced it); `-NoPgo` packs a plain
release build. It also refuses a program that holds the user's name.

Options of `pgo.ps1`: `-Jobs` (cargo's parallel jobs, 6 by default),
`-ProfileData <file>` (the profile written by Merge and read by Build;
`target\pgo\clancy.profdata` by default), `-HoldFile <file>` (cargo stages
wait while that file exists, for a machine that also measures),
`-Keep` (Collect adds to the counts of earlier sessions instead of starting
anew), `-Runner <script>` (Collect through a script of one's own that starts
and ends the game; it is given `-Name -Repo -Profile pgo-gen -Seconds -More`,
`-More` holding the environment variables for the game, and `-RunnerArgs`).

## The training session

What the profile should hold is ordinary play where the processor limits the
frame rate: a run of 10 minutes through the city on foot and by car, at
1280x720 so that the graphics card is not what holds the frames back. Use a
shader cache that is already made: a first start that translates every shader
would fill the profile with the translator instead of the game.

- The counters are written every 20 seconds (`apps/clancy/src/pgo.rs`, only
  in the instrumented build): the game ends by `TerminateProcess`, which runs
  no exit handler, so a session ended by force loses at most its last 20 s.
- The instrumented program runs slower on the processor than the release one;
  that changes no count.
- Files: `target\pgo\raw\clancy-*.profraw` (`LLVM_PROFILE_FILE`), joined into
  `target\pgo\clancy.profdata` and its `.sha256`.

## Keeping a release reproducible

The profile is not kept in the repository (PLACEHOLDER MB, a binary file
that changes with every training). It is kept with the release's `.pdb`
files, under the version, with its SHA-256 (also in `clancy.exe.pgo`). The
same commit, the toolchain of `rust-toolchain.toml` and that file build the
same code again:

```powershell
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Build -ProfileData <symbols>\<version>\clancy.profdata
```

An older profile still works on newer sources: a function whose code did
not change keeps its counts, a changed or new one is compiled as without a
profile. Train again for each release whose hot code changed (drawing,
submission, the title's jobs).

## Paths

Every cargo stage of `pgo.ps1` remaps the paths the compiler writes into the
program (`--remap-path-prefix`): the user's folder to `user`, the cargo and
rustup folders to `cargo` and `rustup`, the checkout to `clancy`, and a
`target` folder that is a link to its real place to `clancy\target`. The
training build and the final build then name the same functions whatever
folder the checkout is in, and no path with the user's name reaches the
program: `pgo.ps1 -Stage Build` and `package.ps1` look for the user name in
the program and stop if it is there. The profile itself holds function
names, not paths. The `-Cprofile-use` path is not written into the program.
