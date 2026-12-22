# Weather and rain fixes (game build 1.0.2.1)

Two faults of the title's own weather, on the consoles as here; the layer causes neither.

- **Weather fix** (`weather_fix`): the weather can stay on one preset (usually clear and sunny), and its season on
  the first chapter's winter, for a whole playthrough.
- **Rain fix** (`rain_fix`): when the weather is rain, often none falls, or it falls under a clear sky.

Both are **on by default** since 2.0. They need each other little: the weather fix lets the wet seasons come, the
rain fix makes their rain fall. Either works without the other.

## Turning them off (or on again)

- `F10` → *Weather fix* and *Rain fix* (New Look: Display → Weather; Classic: the Picture page), at once, or
- `weather_fix = off`, `rain_fix = off` in `data\7952987A\settings.ini`, or
- `CLANCY_WEATHER_FIX=0`, `CLANCY_RAIN_FIX=0`, which win over the file.

An `off` someone chose is kept; only `default` (nothing chosen) became on. `play.log` has one line for each at the
start, `weather fix: for build 1.0.2.1 ...` and `rain fix: for build 1.0.2.1 ...`, or why one was left out. On any
other game build nothing is read or changed. With both variables at `0` no code of the title is touched.

## The weather fix changes the season your saves keep

**Read this if you want your save exactly as it is.** When the story is further on than the season, the fix asks the
title for the season of the furthest chapter reached. The title writes the season it has into every save it makes from
then on, and **turning the fix off later does not bring the old one back**. To keep the old season, turn the fix off
before you load the save.

Before the fix does anything for the first time, the saves are copied whole into `backups\before-weather-fix-<time>`,
next to the data folder (by the launcher, or by `clancy.exe` where it is started without it). Copying that folder's
`saves` and `storage` back over the data folder's, with the game closed, brings the old season back. Where the copy
cannot be made, the fix stays off for that run and `play.log` says why. The copy is recorded in the title's
`launcher_weather.ini` (`saves_kept`), so it is made once.

- It never goes past the season of the chapter the story has reached, and never backwards.
- It is asked for once the same save has been played for about 15 seconds outside missions, not while it loads.
- After a save is loaded, the story is read again from scratch, and only where the title was seen clearing its story
  flags since the load before (or it is the first load of the run). A game that goes back with no load and no
  clear seen (an earlier date or season, nine or more flags fewer: a new game), outside missions and cutscenes,
  counts the same; the log names the sign (`the game went back ... why=...`). Otherwise the season is left as it is, and
  `play.log` says `this save's story flags were not seen cleared before it loaded`.
- A load is told by the title reading a whole game save of 64 KiB or more: `play.log` says `game save: read` with its
  size.
- `play.log` says it once a run: `weather fix: the season set to the story's ... before=winter, cycle 0 after=spring,
  cycle 1`, or that it was already there.

## What the weather fix does

| The title's fault | What the fix does |
|---|---|
| A timed weather hold is only cleared after its end time on a path the weather update skips while a weather type is forced or frozen, so the hold stays. | Clears a hold the title's own test says is past, as the title does. |
| Scripts force or freeze the weather (missions and activities do, on purpose) and some never let go. | Lets go of it through the title's own release when it is still on six in-game hours after a save, or has been on for a whole in-game day. A script that forces the same weather again is still at work: nothing is let go of for a day then. Never during a mission or a cutscene, whose time and saves do not count, and never while a timed transition or hold runs. |
| The season stays the first chapter's winter whatever the story's progress, and saves keep it. | As above. Never over a season a script has picked since. |

Which weather a day gets stays the title's schedule: four seasons of two cycles each, every cycle dozens of
authored 24-hour patterns. An in-game day is about 48 minutes. Winter is mostly clear by design; the later seasons
bring the showers and storms. So expect the sky to start changing within an in-game day or two, not at once.

## What the rain fix does

Each weather type of the title names its data (how much it rains, its clouds, fog, wind) and a few modifiers of the
picture. Most of the seasons' wet types name data with no rain in it, and some a clear, high pressure sky.

While such a type is part of the weather, outside missions and cutscenes, the fix gives it the data of the title's own
type that rains for its kind (rain, drizzle, shower, thunderstorm, hurricane), and that type's sky, and sets the rain
at the camera to what the blend of the types says. A type whose own data rains keeps it. The strength follows the
type's precipitation modifier too, which is what the sound of the rain follows.

- Missions and cutscenes keep the weather they set: what was changed is put back the moment one starts. If it was
  raining because of the fix, the sky can change at that moment.
- Nothing of it is in a save. Turned off, the title's own values are back at the next frame.
- A rain that something else set (a mod, a trainer) is left alone.

## What they touch

- One hook at the title's weather update, on its thread. Before it is placed, 48 instructions of the title that use
  the addresses involved, and the bytes of the functions called and of the records' layout, are compared with build
  1.0.2.1's. One difference leaves out the fix that needs it.
- The weather fix looks every three seconds; the rain fix reads two or three records of the title's an update, with no
  call into the system. No save is edited; the only files written are the copy of the saves and its record
  (`launcher_weather.ini`), once, before the weather fix first acts.
- The title's tables behind pointers are bounded by the title's own counts; one that is not as expected is left alone.

`CLANCY_WEATHER_TEST=<rain, heavyrain, shower, drizzle, thunder, thunderstorm or a type's number>` holds one wet
weather outside missions, to test the rain fix with, and writes the time the two fixes take to the log every ten
seconds. It is for tests, not for playing.
