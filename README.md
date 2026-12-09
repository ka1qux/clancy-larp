# Clancy for Intel Arc

**A fork of [Clancy](https://github.com/ka1qux/clancy-larp) with fixes for
Intel Arc graphics cards (Xe2 / Battlemage, e.g. the Arc B580).**

> 🇧🇷 **[Em português abaixo](#em-português)**

Clancy is a compatibility layer that runs an Xbox Series title natively on
Windows, from files you supply: the title's x86-64 code runs directly on the
CPU, and its Direct3D 12.X command streams and shaders are translated to
ordinary Direct3D 12. The upstream project's full documentation (install,
launcher, settings, building) is in **[README.upstream.md](README.upstream.md)**
and applies here unchanged.

Upstream Clancy is developed and tested on NVIDIA and AMD cards. On an Intel
Arc B580 the official build cannot get past the shader preparation, or hangs
the GPU seconds after the world appears. This fork finds those problems and
works around them **only when the card is an Intel one**: on NVIDIA and AMD
it behaves exactly like upstream, and its shader cache is not invalidated.

> **This repository contains no game files, code or assets.** You need your
> own copy of the game. The project is not affiliated with or endorsed by the
> game's developer or publisher.

## Status

| | |
|---|---|
| **Base** | Clancy 1.6.0 (branch [`intel-arc-1.6.0`](../../tree/intel-arc-1.6.0)) |
| **Tested on** | Intel Arc B580 12 GB, driver 32.0.101.9175, Windows 11 |
| **State** | Playable with one remaining lighting defect (see [Known issues](#known-issues)). Each fix was confirmed in game on 1.5.3, then carried over to 1.6.0. |

When it runs on an Intel card, the log (`logs\play.log`) says:

```
host device: Intel GPU detected (Intel workarounds active: ...)
alias pool: members get memory of their own on Intel (CLANCY_ALIAS_SHARE=1 shares it)
```

## What is fixed

| Problem on Arc | Cause | Fix |
|---|---|---|
| **Crash while preparing shaders** (`0x887A0020`, `igc-default64.dll`) | Intel's shader compiler (IGC) crashes building a *mesh* pipeline whose pixel program calls `IsHelperLane`. Clancy emits that call to drop dead quad lanes (`Lower::quad_live`); 458 of ~3,400 of the title's pixel programs use it. | On Intel, the live-quad test does not ask `IsHelperLane`. |
| **GPU hang (TDR, `0x887A0006`) seconds after the world appears** | A ray query's *committed-hit* getters (`CommittedInstanceIndex()` and the like) read on a query that committed nothing. DXR leaves the result undefined; NVIDIA returns garbage, but the Arc waits forever. Found with per-wave progress probes in `Primary_GatherVBuffer_WithFar`: 56 of 64 waves stopped right before that read. | Committed-hit getters are read only on a hit: in the shader translator (`rayquery.rs`, switch `CLANCY_INTEL_COMMITTED_GUARD`) and in the 16 hand-written ray-tracing replacement shaders (`shaders/replace`). |
| **Multicolour "confetti" on glass, and the whole picture washing out to white** | Render targets that share memory in the title's alias pool: on Intel a target picks up the compression state another one left in the same memory. The automatic exposure then reacts to the garbage. | On Intel, every member of the alias pool gets memory of its own (`CLANCY_ALIAS_SHARE=1` turns sharing back on). |

### Diagnostics added along the way

These do nothing unless asked for, and help to investigate the remaining issues:

- **Named DRED reports on hangs.** With `CLANCY_D3D12_DRED=1`, a hang found on
  another thread now still names the stuck command and its program (closed
  lists keep their notes).
- **Capture strips.** `CLANCY_CAPTURE=<folder>` (F7 in game) also writes
  `frame-<n>-strips.txt`: a few pixels around a quarter of the width, after
  every dispatch and draw.
- **Snapshots after chosen programs.** `CLANCY_CAPTURE_AFTER=<hash,...>` copies
  every UAV texture right after those dispatches (`frame-<n>-after-*.raw`).
- **Stencil dumps.** Captures write each stencil plane as a `.pgm` image.

## Known issues

- **Lighting seam at a quarter of the width.** Only on Arc: some lighting
  (street lamps, bounce light) shows only in the left quarter of the picture,
  which can look over-lit or show coloured blocks, with a sharp vertical edge
  at x = width/4. Traced so far to the per-tile light lists made by program
  `bad01f53f53248e5`, which hold data only for tiles x < 40 of 160. Being
  investigated.
- **More video memory.** Giving every alias-pool member its own memory costs
  VRAM. Fine on the 12 GB B580; cards with less memory may run short.
- **The launcher's updater installs upstream Clancy.** An update from the
  launcher replaces `bin\clancy.exe` and `bin\shader-replace\` with the official
  files and removes these fixes. Install this fork's files again afterwards.
- **First start after installing re-translates every shader once** (10 to 30
  minutes). It is not stuck.
- **Smaller descriptor heap.** The Arc cannot create the 2,097,152-descriptor
  heap, so Clancy uses the 1,000,000 one, as on NVIDIA. No visible effect known.
- **Three GPU unit tests of `clancy-shader` fail on Arc**, the same on unmodified
  1.6.0: `med3` with denormals, `perm_b32`, and a typed UAV store to
  R16G16B16A16 through the heap that writes 0.
- Only one card and driver have been tested so far (above). Reports from other
  Arc cards (A-series, B570) are welcome.

## Install

1. Install the **official Clancy 1.6.0** from the
   [upstream releases](https://github.com/ka1qux/clancy-larp/releases/tag/v1.6.0)
   and follow its guide ([README.upstream.md](README.upstream.md#install-and-play)).
2. Close the game and the launcher. Back up `bin\clancy.exe` and `bin\shader-replace\`.
3. Download `Clancy-1.6.0-intel-arc.zip` from this fork's
   [releases](../../releases) and extract it **over** the Clancy folder,
   replacing the files.
4. Start the game from the launcher as usual. The first start translates the
   shaders again.

To undo: put the backed-up files back.

## Building

As upstream ([Building from source](README.upstream.md#building-from-source)), from the
`intel-arc-1.6.0` branch:

```
cargo build --release -p clancy                          # release
cargo build --release -p clancy --features diagnostics   # with DRED markers / record checks
```

`target\release\clancy.exe` and `target\shader-replace\` are the two pieces this
fork changes.

## Switches

| Variable | Default on Intel | Effect |
|---|---|---|
| `CLANCY_INTEL_COMMITTED_GUARD=0` | on | Reads committed-hit getters unguarded again (translated shaders only; re-translates). |
| `CLANCY_ALIAS_SHARE=1` | apart | Alias-pool members share memory again. |
| `CLANCY_D3D12_DRED=1` | off | Device Removed Extended Data, with named commands. |
| `CLANCY_CAPTURE=<folder>` / `CLANCY_CAPTURE_AFTER=<hashes>` | off | Frame capture (F7), strips and snapshots. |

Set them in `launcher.ini`: `extra = CLANCY_D3D12_DRED=1; CLANCY_ALIAS_SHARE=1`.

## License

GPL-3.0-or-later, as upstream ([LICENSE](LICENSE), [NOTICE](NOTICE)). All
credit for Clancy goes to its authors; this fork only adds the Intel Arc fixes.

---

## Em português

**Um fork do [Clancy](https://github.com/ka1qux/clancy-larp) com correções
para placas Intel Arc (Xe2 / Battlemage, como a Arc B580).**

O Clancy roda um jogo de Xbox Series nativamente no Windows, a partir da sua
própria cópia do jogo. Na Arc B580 a versão oficial não passava da preparação
dos shaders ou travava a GPU segundos depois de o mundo aparecer. Este fork
corrige isso **só quando a placa é Intel**. Em NVIDIA e AMD tudo funciona
igual ao original.

**Testado em:** Arc B580 12 GB, driver 32.0.101.9175, Windows 11, sobre o
Clancy 1.6.0. Cada correção foi confirmada no jogo na 1.5.3 e depois levada
para a 1.6.0.

### O que foi corrigido

- **Crash ao preparar os shaders** (`0x887A0020`): o compilador de shaders da
  Intel quebra com `IsHelperLane` em pipelines de mesh shader. Na Intel essa
  chamada não é mais usada.
- **Travamento da GPU (TDR, `0x887A0006`) ao entrar no mundo:** ler o resultado
  de um raio que não acertou nada trava a Arc. Agora esses dados só são lidos
  quando o raio acertou, tanto no tradutor quanto nos 16 shaders de ray
  tracing substituídos.
- **"Confete" colorido nos vidros e imagem estourando para branco:** na Intel,
  as texturas que dividiam memória passam a ter memória própria.

### Problemas conhecidos

- **Emenda na iluminação a 1/4 da largura (só na Arc):** parte da luz (postes,
  luz rebatida) aparece só no quarto esquerdo da tela. A causa está nas listas
  de luz por bloco do programa `bad01f53f53248e5`, que só cobrem os blocos com
  x < 40 de 160. Ainda em investigação.
- **Usa mais memória de vídeo** (cada textura com memória própria). Na B580
  de 12 GB está ok.
- **A atualização automática do launcher instala o Clancy oficial** e apaga
  estas correções. Depois de atualizar, extraia os arquivos deste fork de novo.
- **A primeira abertura traduz os shaders de novo** (de 10 a 30 minutos). Não
  está travado.
- Por enquanto só uma placa e um driver foram testados.

### Como instalar

1. Instale o **Clancy 1.6.0 oficial** ([release](https://github.com/ka1qux/clancy-larp/releases/tag/v1.6.0),
   [guia em português](README.pt-BR.md)).
2. Feche o jogo e o launcher. Faça backup de `bin\clancy.exe` e `bin\shader-replace\`.
3. Baixe `Clancy-1.6.0-intel-arc.zip` nas [releases](../../releases) deste fork
   e extraia **por cima** da pasta do Clancy, substituindo os arquivos.
4. Abra o jogo pelo launcher normalmente.

Para desfazer, basta pôr os arquivos do backup de volta.
