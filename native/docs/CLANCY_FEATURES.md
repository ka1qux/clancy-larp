# What Clancy has, and the native program

As of 2026-12-23. "Missing" is still to be ported: nothing is meant to stay so. Found by reading both sources; "there" means the code is there and its
tests pass, not that it was seen in the game. What other branches bring is named with its branch and not judged here.

| Feature | State | Notes |
| --- | --- | --- |
| Saves and settings.ini | there | the same data folder |
| Mods folder (.dll, .asi) | there | reads `mods` beside the native program; Clancy's own `mods` folder: nat-mods |
| Mouse and keyboard, mouse camera, map, menus, driving | there | `clancy-native-input` |
| Keys from bindings.ini, changed live | there | taken over once from Clancy's controls.ini, by its layout (`clancy-native-input/src/{controls_ini,layouts}.rs`) |
| DualSense, DualShock 4: triggers, light bar, haptics (USB; Bluetooth not tried on a pad yet), touchpad | there | `playstation.rs`, `touchpad.rs`, `haptics.rs` (what the actuators get of the sound: `haptics/felt.rs`; what a PlayStation 5 does in another way: `haptics/ps5.rs`) |
| Steam Controller of 2026 on its dongle: haptics in the grips, trigger vibration on the touchpads, gyro aiming | there; seen in the game by SMT, who wrote it, not in this form | `clancy-native-grips`, `clancy-native-input` (`sdl/gyro.rs`, `haptics.rs`, `playstation.rs`) |
| First person, field of view, crowds, screen effects | there | `engine/` |
| Rain and weather fixes | there | the weather fix only with `CLANCY_WEATHER_FIX=1` |
| Sound: other endpoint, mix unlock | there | `clancy-native-sound` |
| Range allocator race, turn limit | there | `engine/ranges.rs`, `small.rs` |
| Record set guard, record pool room, script call on a gone object | there | added here |
| List of visible objects kept within its room | there | added here; not seen in the game yet |
| Achievements: kept, notice, list in the menu | there | added here; not seen in the game yet |
| Achievements: pictures, page, pins, pause menu entries | there | added here; not seen in the game yet |
| Screenshot key (F12 or controls.ini's) | there | added here; not seen in the game yet. The menu's folder choice: `screenshot::set_folder`, for nat-menu's row; the pad's button is nat-keys' |
| Object detail distance held (LOD scale) | nat-hud | its settings commit names draw distance; whether the scale is held is not checked |
| Switch, 8BitDo, generic and Stadia pads | there | added here: with `SDL3.dll` beside the program (or in the folder above) SDL reads every pad but Sony's, else XInput and our HID readers. SDL's start was tried on a PC without a pad; no such pad was tried. Without SDL these pads do not rumble, as in Clancy |
| Pad buttons bound anew, macros, pad hotkeys | there | `clancy-native-input/src/{pad_bindings,hotkeys,chord_gate}.rs`; not seen in the game yet. An action of the trainer: logged only |
| What F5 to F8 and the sensitivity keys did, on the picture | there | not seen in the game yet |
| Walk key, keys' push on the map | there | `Walk`, `WalkScale`; `CLANCY_KEY_STICK_MENU` |
| Keys for one game action each (indicators, radio, holster, phone, ...), puzzle drag, aircraft throttle, roll and fire, radio wheel, left click as melee, wheel turned round | missing | the first group needs the script hook |
| Vibration (strengths, switches), key press strength, L2/R2 strength, Xbox impulse triggers | there | added here; no pad was connected, not seen in the game yet |
| Trainer, with time and weather | nat-mods | `trainer.rs`, `trainer/`, `scripthook.rs`; `scene/natives.rs` here calls script natives already |
| Co-op and multiplayer | nat-coop | `clancy-native-coop`, `clancy-native-mp` |
| Update notice | there | added here; asks only in a program built with a release's name (`CLANCY_BUILD_ID`) |
| Log zip from inside the game | nat-size | `clancy zip-logs` takes the native log too |
| Ultrawide | nat-size | `mods.rs` says so itself |
| Key presets | there | Classic PC, Modern PC: `layouts::set_layout`; saved `.ini` presets in the F1 menu: `panels/f1/keybinds.rs` |
| Settings export and import | there | with the F1 menu (`panels/f1/share.rs`) |
| Save export and import | nat-size | |
| F1 menu, F3 overlay | nat-menu, nat-f3 | |
| HUD, exposure, language, Frame Warp | nat-hud | |
| Reflex, HDR | nat-rx | |
| Frame generation; upscalers, sharpening, ray reconstruction; DLSS 5 | nat-fg; nat-rr; nat-nr | |
| Shader translation, console memory, descriptor and heap fixes | not needed | the native renderer and memory take their place; not checked one by one |
