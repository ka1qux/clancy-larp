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

Measured on the development machine, `cargo build -p clancy -j 6` from an
empty `target` folder (dependencies included), `CARGO_INCREMENTAL=0`:

| Build | Time | `clancy.exe` | `clancy.pdb` |
|---|---|---|---|
| release before (`lto = "thin"`, 16 units) | 5.3 min | 34.1 MB | 84.1 MB |
| release now (`lto = "fat"`, 1 unit) | 10.9 min (5.9 min with the machine otherwise idle, `pgo.ps1 -Stage Plain`) | 27.4 MB | 69.3 MB |
| `pgo.ps1 -Stage Instrument` (profile `pgo-gen`) | 13.2 min | 43.6 MB | |
| `pgo.ps1 -Stage Build` (`-Cprofile-use`) | 8.4 min | 21.8 MB | |

The last line was built with a profile of two short command-line runs, not of
the game (to test the stages): nearly everything counted as never run is
optimized for size, which is why it is small and quick. With a profile of a
game session its time and size come near the plain release ones. After a change to
`apps/clancy` alone (the dependencies built), the release build takes 7.3 min
and the instrumented one 8.4 min: the whole program is optimized again at
each link. A release
with PGO takes about 25 minutes of building (instrumented build and final
build) plus the training session. The `diag` and `tracy` builds take as long
as the release one, which they inherit.

## Steps

`tools\pgo.ps1` runs each stage; several in one call run in this order.

```powershell
# 1. The instrumented program: target\pgo-gen\clancy.exe (its own folder; the
#    release build stays). The toolchain's llvm-tools come with rust-toolchain.toml.
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Instrument

# 2. A session of the game with it (below), then join the counts into one profile
#    (the profile is replaced only by a merge that worked; check that the session
#    reached the world before merging):
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Collect -GameExe D:\Game\game_scarlett_master.exe -Seconds 600
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Merge

# 3. The release program with the profile: target\release\clancy.exe and, beside
#    it, clancy.exe.pgo (the program's and the profile's SHA-256, the commit, and
#    dirty=true when the sources had changes not committed). Then the launcher
#    alone, its paths remapped too (building `-p clancy` again would replace the
#    PGO build), and the folder to ship.
powershell -ExecutionPolicy Bypass -File tools\pgo.ps1 -Stage Build,Launcher
powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Out C:\Games\Clancy
```

Without a profile: `pgo.ps1 -Stage Plain,Launcher` (the same remapped build,
no `-Cprofile-use`), then `package.ps1 -Out <folder> -NoPgo`.

`package.ps1` refuses:
- a `clancy.exe` whose SHA-256 is not the single `exe_sha256=` line of
  `clancy.exe.pgo` (a later `cargo build` replaced it), unless `-NoPgo`;
- a program that holds the user's name, in any case, narrow or wide. A plain
  `cargo build` leaves the paths of the user's folders in it (panic locations
  of the crates under `.cargo\registry`): build through `pgo.ps1`, or by hand
  with `RUSTFLAGS` holding `--remap-path-prefix` for the user's folder,
  `.cargo`, `.rustup` and the checkout, and `CFLAGS`/`CXXFLAGS` holding
  `/d1trimfile:` for the same folders. The one text allowed is the launcher's
  PIX code (`PIX_CODE` in `apps/clancy-launcher/src/paths.rs`), which names
  the receiver on purpose: exactly that text, in the launcher only.

Options of `pgo.ps1`: `-Jobs` (cargo's parallel jobs, 6 by default),
`-ProfileData <file>` (the profile written by Merge and read by Build;
`target\pgo\clancy.profdata` by default), `-HoldFile <file>` (cargo stages
and Collect with `-GameExe` wait while that file exists, for a machine that
also measures; by default the file named by `git config clancy.holdFile`, a
setting of the local clone and of its worktrees, not of the sources; Collect
does not wait for a hold whose first line names `pgo` or `fila`, the training
run's own or a queue's; without git on the PATH, `-HoldFile` has to be given,
and Build refuses, its note needing the commit),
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
- A session ended while its counters were being written leaves its file cut
  short: Merge leaves such a file out (llvm-profdata `--failure-mode=all`,
  the file named in its output) and fails only when every file is bad.

## Keeping a release reproducible

The profile is not kept in the repository (about 8.5 MB for the 25,326
functions counted, a binary file that changes with every training). It is kept with the release's `.pdb`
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
`target` folder that is a link to its real place to `clancy\target`. C and
C++ sources the crates build get `/d1trimfile:` for the same folders
(`CFLAGS`, `CXXFLAGS`). The
training build and the final build then name the same functions (checked:
only `main` differed, before the call that starts the timer was made the
same in both builds), and no path with the user's name reaches the
program: `pgo.ps1 -Stage Build` and `package.ps1` look for the user name in
the program and stop if it is there. The profile itself holds function
names, not paths. The `-Cprofile-use` path is not written into the program.
