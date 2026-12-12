# Frame generation: what clancy does itself, the OptiScaler + MFG Unlocker setup, and AMDNR

clancy generates frames itself (F10 → **Frame generation** and **Frame generator**). This page says what works on which card, and how to add **OptiScaler** and **MFG Unlocker** for 2x–6x on RTX 20/30 cards: from the launcher's Mods page, or yourself.

The OptiScaler + MFG Unlocker method for clancy was worked out and tested by **maraciuca** and **ProcyonVan** (Fluxer thread *Frame Generation Method | MFG Unlocker & Optiscaler*, pack: [chelugrasu/clancycity_mfg](https://github.com/chelugrasu/clancycity_mfg)). Thank you both.

clancy ships none of these third-party files, and their licences do not let us: NVIDIA's DLSS and Streamline binaries, Intel's XeSS binaries and MFG Unlocker (which carries program data derived from Intel's XeSS SDK) each come from their own source under their own terms. Get each from the place named below.

## 1. What works without adding anything

| Card | Frame generator | Multiplier |
|---|---|---|
| RTX 50 | DLSS | 2x–6x |
| RTX 40 | DLSS | 2x; 3x–6x with F10 → Frames → **MFG Unlocker** on (under *Compatibility mods*) (built in, no extra file; needs DLSS-G 310.1 or newer) |
| RTX 20/30, GTX | FSR, or MVFG | FSR 2x; MVFG up to 6x |
| AMD, Intel | FSR, or MVFG | FSR 2x; MVFG up to 6x |

DLSS frame generation does not start on RTX 20/30 cards: NVIDIA's DLSS-G needs an RTX 40 or newer. With no generator named, clancy uses FSR there.

## 2. RTX 20/30: OptiScaler + MFG Unlocker (2x–6x)

How it works: clancy gives DLSS frame generation's inputs (depth, motion vectors, camera) to NVIDIA Streamline. OptiScaler answers in DLSS-G's place and makes the frames with Intel's XeSS frame generation (XeFG), which runs on any DirectX 12 card. MFG Unlocker raises XeFG from 2x to multi-frame on non-Intel cards.

Needs: Windows 11 (Windows 10 is untested), an NVIDIA RTX card, a recent driver, clancy started once, and DLSS as the upscaler.

### From the launcher (1.7.6 and later)

The launcher installs it for you: **Mods** page → **Frame generation: OptiScaler** → on (offered on NVIDIA cards only; on AMD and Intel cards it does nothing, Streamline being NVIDIA's). It asks first, then:

- downloads OptiScaler 0.9.5 from its own release (`Optiscaler_0.9.5-final.20261116.7z`, 70,418,897 bytes, SHA-256 `77e3ed76bed04e1fb32bacb5a72799ff172f3da22ed5231c0cf3e84fe6761662`) and checks its size and SHA-256, then each file taken from it (Intel's two also by Intel's signature);
- puts into `Clancy\bin\`: `OptiScaler.dll` as `dxgi.dll`, `OptiScaler.ini` with the lines of *`OptiScaler.ini`* below set (the rest as shipped), `libxess_fg.dll`, `libxell.dll`, and Intel's licence with a note on OptiScaler's (GPL-3.0) in `bin\optiscaler-licenses\`;
- fetches NVIDIA Streamline 2.14.16 into `bin\streamline\` if it is not there yet.

**MFG Unlocker** (3x–6x) is a second switch under it, off by default: it downloads MFG Unlocker 1.7.3 from its release (`MFGUnlocker-v1.7.3.zip`, SHA-256 checked; MIT, not signed) and puts `MFGUnlocker.dll` into `bin\` as `winmm.dll`, with its licence and notice.

What it installed is listed with each file's SHA-256 in `bin\optiscaler-installed.txt`. Turning the switch off removes those files where they are unchanged; a file changed since (an `OptiScaler.ini` saved from OptiScaler's menu) is left and named. A `dxgi.dll`, `OptiScaler.ini`, `libxess_fg.dll`, `libxell.dll` or `winmm.dll` already in `bin\` that the launcher did not put there (an OptiScaler copied by hand, another mod) is never written over: the launcher says so and installs nothing. These files come from OptiScaler's and MFG Unlocker's own releases under their own licences; Clancy's zip does not carry them.

Then set F10 (or the launcher's Quality page) as in *In the game* below. The steps by hand follow, for other versions or another folder.

**By hand.** The file list below is the pack's, traced back to each file's own release (the pack's DLLs are byte-identical to OptiScaler 0.9.5 and MFG Unlocker 1.7.3). The pack's users report it working on v1.2.6 and v1.3.0 with RTX 2070, 2080, 3070 and 3080 at 1080p.

### Files, and where each comes from

Close the game first. Everything goes into `Clancy\bin\` (the folder of `clancy.exe`).

1. **OptiScaler 0.9.5 or newer** — <https://github.com/optiscaler/OptiScaler/releases> (GPL-3.0). Copy the archive's contents into `Clancy\bin\` (its DLLs, `OptiScaler.ini`, the `D3D12_Optiscaler\` and `Licenses\` folders), then rename `OptiScaler.dll` to **`dxgi.dll`**. The files this setup uses are `dxgi.dll`, `OptiScaler.ini`, and Intel's `libxess_fg.dll` and `libxell.dll`. You do not need its setup script.
2. **MFG Unlocker 1.7.3 or newer** — <https://github.com/dashdogy/MFG-Unlocker/releases>. Copy `MFGUnlocker.dll`, renamed to **`winmm.dll`**. It is unsigned; security software may ask about it.
3. **NVIDIA Streamline 2.14 or newer** (from 1.7 the launcher fetches 2.14.16 for you: *Tools > Status > NVIDIA Streamline > Get it*, signature and SHA-256 checked; or by hand:) — <https://github.com/NVIDIA-RTX/Streamline/releases>. Into **`Clancy\bin\streamline\`**: `sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll` (NVIDIA's signed production DLLs; clancy checks the signature). If that folder already holds them, keep them.

The pack also puts a newer `nvngx_dlss.dll` (DLSS 310.9.16, from <https://github.com/NVIDIA/DLSS>) beside `clancy.exe`. clancy's own DLSS model is the one in `bin\dlss\`; whether OptiScaler needs a copy beside it has not been tested here, so copy it too if DLSS does not come up.

### `OptiScaler.ini`

Change these lines and leave the rest at `auto`:

```ini
[Upscalers]
Dx12Upscaler = dlss

[FrameGen]
Enabled = true
FGInput = dlssg
FGOutput = xefg

[XeFG]
; generated frames to each: 1 = 2x, 2 = 3x, 3 = 4x, 4 = 5x
InterpolationCount = 1
```

Start at 2x. Leave `[DLSS] RenderPresetOverride` at `auto` (see *Known issues*).

### In the game

1. F10: **Upscaler** DLSS, **Frame generator** DLSS, **Frame generation** 2x, Reflex on.
2. Load a save. On the main menu and loading screens no frames are generated.
3. Insert opens OptiScaler's menu (the unlocker's panel is in it). The multiplier is OptiScaler's and the unlocker's to set: `InterpolationCount`, their menu, or with the unlocker's "follow" mode clancy's F10 multiplier.

From this build on, clancy finds the two tools by their version resource at start and does the rest itself:

- MFG Unlocker in `bin\` (as `winmm.dll`), `bin\mfg\` or `Clancy\mfg\` is used without turning on **MFG Unlocker** in F10, and F10 then offers up to 6x.
- With OptiScaler answering for DLSS-G (`FGInput=dlssg` or `nukems`, `Enabled=true`), the Streamline backend is picked. `play.log` says `frame generation: Streamline backend picked for OptiScaler`, and names any Streamline file that is missing.
- The F10 frame generation status says whose frames they are.

On v1.3.0 and older, also turn on F10 → Frames → **MFG Unlocker** (under *Compatibility mods*) and set **Frame generation pacing** to Streamline.

To keep clancy from doing this, put one of these in `Clancy\user.ps1` where your build has that file (updates keep it), else in `Clancy\bin\launch.ps1`:

```powershell
$env:CLANCY_MFG_UNLOCKER = '0'    # do not use an unlocker found in clancy's folder
$env:CLANCY_FG_BACKEND   = 'ngx'  # keep clancy's own frame generation path
```

### Removing it

Installed from the launcher: turn the switch off on the Mods page. Installed by hand: delete from `Clancy\bin\`: `dxgi.dll`, `winmm.dll`, `OptiScaler.ini`, `libxess_fg.dll`, `libxell.dll`, `libxess.dll`, `RTXMFG-*`, `RTX40MFG-*`, and `D3D12_Optiscaler\` if you added it. The game then runs as before.

## 3. Known issues

- **Flicker of things that stand still on screen while the camera moves (a driven car's bumper and wheels), v1.2.5–v1.2.6.** The Streamline backend gave the generator no camera in those versions (#3838). Fixed in v1.3.0: update.
- **Surfaces shimmer or flicker after installing a pack.** Some packs' `OptiScaler.ini` force a DLSS preset (`[DLSS] RenderPresetOverride = true`, `RenderPresetForAll = 1`). Set `RenderPresetOverride = auto`. clancy warns about this line in `play.log`.
- **Black, wrong or late textures, stutter.** XeFG, OptiScaler and DLSS all take video memory that clancy's streaming budget does not know about. On an 8 GB card lower the stream budget by about 1 GB, use 2x or 3x, and DLSS Balanced or Performance. 16 GB of system memory is tight as well.
- **"DLSS frame generation could not start on this GPU" (#4478).** That is MFG Unlocker's own message: its DLSS-G start failed on an RTX 20/30 card and it holds frame generation off. Without OptiScaler it has no other route. Add OptiScaler as above, or set the frame generator to FSR. clancy now says this at start and in F10 when frame generation is on and nothing is generated.
- **Nothing above 2x in F10.** On v1.3.0 and older this is **MFG Unlocker** (F10 → Frames) being off (importing a settings file without it, or resetting the menu): the unlocker's `winmm.dll` is loaded all the same, but clancy holds DLSS at what the card gives. From this build on the unlocker is known by its file. If one of the tools' own files was edited, put the original back.
- **An FPS counter disappears when it is moved out of the top left corner.** Reported once and not traced yet (it is not established whether it was OptiScaler's counter, the unlocker's or clancy's F9 panel). Leave the position at its default.
- **`nv-profile --mb`** sets the NVIDIA driver's shader heap for clancy. It has nothing to do with frame generation and is not needed for this.
- **Generated frames are not free.** They do not lower input delay; 5x on a card that renders 20 frames a second still answers like 20.

## 4. AMD and Intel

FSR frame generation (2x) and MVFG (up to 6x) are built in and need nothing added. FSR's multi-frame mode is not in the FidelityFX runtime clancy loads. The OptiScaler route above starts from DLSS frame generation's inputs, which clancy offers on NVIDIA cards only; it is untested on AMD and Intel. On AMD cards, AMDNR (section 5) is the OptiScaler to use.

## 5. AMD Radeon: AMDNR (OptiScaler for AMD)

[AMDNR](https://github.com/3zwr1/AMD-NR---OptiScaler) is OptiScaler built for AMD Radeon cards by 3zwr1, GIGI756, Emion and Joo: neural rendering (the Mochi runtime, among others), FSR 4 (and its Fast modes), XeFG multi-frame generation and ray regeneration, set from its own menu (Insert; Home turns neural rendering on and off). Where clancy gives OptiScaler DLSS's inputs on NVIDIA cards, AMDNR answers the FidelityFX calls clancy makes for FSR on AMD cards.

**Status: tried once, on an RX 9070 XT (16 GB) with a Ryzen 5 5600X, at 2560x1440, clancy 1.7.8 (December 2026).** AMDNR loaded, its menu opened, and both runtimes below ran on clancy's FSR 4 frames. AMDNR's releases are alpha builds, published every few days; a later one may behave otherwise. If the picture breaks or the game does not start, turn it off on the Mods page.

| Runtime | How it got there | Game fps (frame generation 2x) | 1 % low | Video memory |
|---|---|---|---|---|
| Daniel 0.9.0 (NeuralHub), preset Ultra, 7.5 ms a frame | AMDNR's own launcher | 24 (49) | 11 | 12.5 of 12.9 GB: over its budget; AMDNR warned a gigabyte was in the PC's memory |
| Mochi 0.1.1, NR resolution 75 %, Foveated NR on | AMDNR's own launcher | 25 (50) | 15 | 11.6 of 12.0 GB |

The game's own frame rate hardly moved between the two, or with the render size: in that scene the game, not neural rendering, held it (the busiest CPU core at 84-88 %). Mochi kept the card's memory under its budget, and the 1 % lows show it. Daniel's runtime is nearer to DLSS 5's look; Mochi is the lighter one.

### Which runtime

Neural rendering needs a runtime and its network. Neither is in AMDNR's main package, and both networks come from NVIDIA's DLSS 5 file `nvngx_dlssnr.dll`, which must be **your own** copy (310.8.0.0 or 310.9.16.0, from a game of yours that ships DLSS 5): neither AMDNR nor clancy may ship it.

- **Daniel** (NeuralHub 0.8/0.9, closed): runs DLSS 5's network on Radeon. Installed on the PC with NeuralHub, which takes your `nvngx_dlssnr.dll`; AMDNR finds it there. With NeuralHub installed, the Mods page's AMDNR lists **Daniel 0.9.0** as available (December 2026: Active, 5.1 ms a frame on the RX 9070 XT). See *Daniel's runtime* below.
- **Mochi** (`MochizukiNrRuntime.dll`, MIT): its component carries no network. AMDNR's own launcher makes it on the PC from your `nvngx_dlssnr.dll` (its `MOCHI-README.txt`: "extracts and verifies the Mochi networks locally on the player's PC"); the Mods page installs the component where a release has one, but cannot make the network, and an `nvngx_dlssnr.dll` copied into `bin\` by hand did not make one either. After a Mods-page install AMDNR's menu lists Mochi as *not installed*. For Mochi, install AMDNR with its own launcher.
- **lmxxf** is also listed: AMDNR's own integration of Kien's network.

After a Mods-page install AMDNR's menu shows **Daniel 0.6.0** selected: that entry looks for Daniel's old files. Pick an available runtime in the list once, tick *Enable neural rendering* and press *Save settings*.

### From the launcher (after 1.7.8)

**Mods** page → **Neural rendering: AMDNR (OptiScaler for AMD)** → on (offered on AMD Radeon cards; `CLANCY_LAUNCHER_AMD=1` offers it anywhere, for testing). It asks first, then:

- asks GitHub's API for AMDNR's releases and takes the newest one (prereleases too: AMDNR's are tagged `Alpha…`) that has the core package `AMDNR-v<version>.zip`, and the newest Mochi runtime package (a zip with Mochi in its name, `AMDNR-Mochi-<version>.zip` in AMDNR's README) of AMDNR's last 50 releases, which need not be the same release: Alpha0.3.5.8.31 has none. With no Mochi package anywhere, AMDNR is installed alone and the launcher says so;
- downloads each and checks it against its size and the SHA-256 the release lists (GitHub's `digest` of the asset, or a `<name>.sha256` asset beside it). A package without a listed SHA-256 is not installed. The release is not pinned in the launcher, because AMDNR keeps no fixed address for older builds;
- puts the packages' files into `Clancy\bin\` as they are in the package (one folder around everything is dropped), with `OptiScaler.dll` as `dxgi.dll`. Programs and scripts (`.exe`, `.bat`, `.cmd`, `.ps1`, ...: AMDNR's own launcher's) are left out. Clancy's own files and folders (`clancy.exe`, `D3D12\`, `fsr\`, `dlss\`, `streamline\`, `mods\`, ...) are never written: a package naming one is not installed;
- sets these lines of `OptiScaler.ini`, the rest as shipped:

  | Section | Key | Value | Why |
  |---|---|---|---|
  | `[Inputs]` | `UseFfxInputs` | `true` | clancy's FSR is AMD's FidelityFX API |
  | `[Spoofing]` | `Dxgi` | `false` | a card spoofed as NVIDIA's would send clancy down its DLSS and Streamline paths |
  | `[Spoofing]` | `Vulkan` | `false` | the same |

- writes `bin\AMDNR-Clancy.txt`: which release, from where, and that Clancy does not ship it.

What it installed is listed with each file's SHA-256 in `bin\amdnr-installed.txt`. Turning the switch off removes those files where they are unchanged (and folders left empty); a file changed since (an `OptiScaler.ini` saved from AMDNR's menu) is left, named, and stays listed as the launcher's: turning the switch on again keeps that `OptiScaler.ini`, with AMDNR's menu settings in it, and sets clancy's lines again. A `dxgi.dll`, `OptiScaler.dll` or `OptiScaler.ini` already in `bin\` that this switch did not put there (the NVIDIA OptiScaler of section 2, one copied by hand, another mod) blocks the install: one OptiScaler at a time.

clancy itself knows AMDNR's DLL by its version resource as it knows OptiScaler's (`ProductName` `OptiScaler` or `AMDNR`, or `OriginalFilename` `OptiScaler.dll`), and says in `play.log` what its `OptiScaler.ini` does with frame generation.

### In the game

1. Quality page (or F10): the upscaler on **FSR**. Frame generation: either clancy's own (FSR 2x, XeSS or MVFG), or AMDNR's from its menu, not both.
2. Insert opens AMDNR's menu: neural rendering, its runtime and style, FSR 4, frame generation. F9 and F10 stay clancy's. AMDNR's menu key can be moved next to them with OptiScaler's own setting, `ShortcutKey=0x7A` (F11) under `[Menu]` in `bin\OptiScaler.ini` (not tried with AMDNR).
3. Neural rendering costs GPU time (AMDNR's own figure for Mochi: 2 to 2.5 ms a frame on an RX 9070 XT; Daniel's took 5.1 to 7.5 ms here) and video memory that the layer's stream budget does not count. When AMDNR warns that video memory is short, or F9 shows the card's memory over its budget, in this order:
   1. Launcher, Quality page: lower the **stream budget** by about 2 GB (the Series S's 3977 MB on a 16 GB card).
   2. AMDNR's menu, Neural tab: **Foveated NR** on, **NR resolution** 75 % or lower, a lighter **quality preset**.
   3. Texture detail one step down.
4. With AMDNR in `bin\`, the launcher's suggested settings (Game page, and once right after the Mods page installs it) counts it: the upscaler one mode lighter and, on cards of 9 GB and more, the stream budget at 3977 MB. Nothing changes until you accept it.
5. For a steady rate, type the rate in the Display page's frame-rate cap and turn **Frame generation 2x for a steady rate** on below it (frame generation at 2x and even pacing): 20 typed gives 20 game frames a second, 40 on screen. Pick a cap the game always reaches. Controls still answer at the game's own rate. To hold the screen as well, set AMD Adrenalin's Frame Rate Target Control on `clancy.exe` to the second number.
6. Advanced page, **Performance bar at the top (AMDNR)**: AMDNR's own frame-rate overlay as a slim row along the top of the screen (`[Menu]` `ShowFps=true`, `FpsOverlayHorizontal=true`, `FpsOverlayPos=0` in `OptiScaler.ini`), clancy's panel off at the start. Clancy's own panel is drawn by `clancy.exe` and cannot be made into a bar from the launcher.
7. F10 → HUD → *VRAM by pool* off (a `clancy.exe` built after 1.7.8) keeps F9's medium panel to the card's memory line, for scenes where the panel covers the game's button prompts; F10 also moves the panel to another corner.

### NeuralHub's own mod loader

NeuralHub's *Neural Rendering Supermod* page can install its own mod loader into a game's folder: `bin\winmm.dll`, menu on **End**. Doing so deletes AMDNR's `dxgi.dll` ("an old DLSS-NR on AMD install"), so it is AMDNR or NeuralHub's loader, not both. The launcher names it on the Mods page and will not install AMDNR while it is there.

Tried with clancy 1.6.3 on an RX 9070 XT (December 2026): the loader hooks `clancy.exe` and DLSS-NR ran (8.1 ms a frame, against 5.5 ms through AMDNR at Balanced and 75 %). NeuralHub's upscaler (DLSS-SR, or its own FSR) read *Not running: enable FSR, DLSS or XeSS upscaling in the game* while clancy ran FSR 4.1.2: it does not take clancy's FSR, so DLSS upscaling on AMD does not work with clancy this way. On RDNA 4, FSR 4 is the upscaler to keep. Set NeuralHub's upscaling and ray reconstruction to *Passthrough* and its frame generation to *Off* so clancy's own frame generation and frame-rate cap stay in charge. To go back to AMDNR, remove the loader on NeuralHub's page for the game (the … button) and turn AMDNR on again on clancy's Mods page; keep NeuralHub on the PC, since AMDNR takes Daniel 0.9 from it.

### Daniel's runtime

1. Install [NeuralHub](https://github.com/danielblnc/DLSS-NR-on-AMD/releases) and import your `nvngx_dlssnr.dll` into it. Check the file first: Properties → Digital Signatures → **NVIDIA Corporation**, *This digital signature is OK*. A copy from a DLL site or another project may be patched: one seen here had a signature that no longer matched its content, and NeuralHub took it anyway (it checks only the version).
2. Turn AMDNR on on clancy's Mods page. (AMDNR's own launcher, with **danielblnc 0.9.0 (NeuralHub)** and proxy `dxgi.dll`, works as well; one program manages the folder: turn the Mods switch off first.)
3. Start the game from clancy's launcher. Insert → Neural: pick **Daniel 0.9.0**, which should read *Active*. Do not leave a copy of `nvngx_dlssnr.dll` in `bin\`: Daniel uses NeuralHub's, and a game folder handed to someone else must not carry NVIDIA's file.

Copying NeuralHub's runtime folder (`ffx\`, `.nh_payload`, `neuralhub_host.dll`) into `bin\` by hand was not enough: AMDNR did not find it. While AMDNR's launcher owns the folder, clancy's Mods page shows it as installed by another program and leaves it alone; uninstall it there before turning the Mods switch on.

### By hand

Download `AMDNR-v<version>.zip` from [AMDNR's releases](https://github.com/3zwr1/AMD-NR---OptiScaler/releases/latest), extract it into `Clancy\bin\` (beside `clancy.exe`), rename `OptiScaler.dll` to `dxgi.dll`, and set the `OptiScaler.ini` lines above. To remove it, delete what you copied.
