# Clancy - guia em português

**Clancy roda o jogo de Xbox Series no Windows**, usando a **sua própria cópia**
do jogo. Ele não vem com o jogo: você precisa ter a pasta do jogo.

> 🇺🇸 [Read in English](README.md)

> [!IMPORTANT]
> **Placa NVIDIA (GeForce GTX / RTX): um passo obrigatório, uma vez só.** Na pasta
> do Clancy, clique com o botão direito em **`nvidia-shader-heap.cmd`** >
> **Executar como administrador**. Sem isso o driver da NVIDIA reserva só 512 MB
> para os shaders do jogo, e o jogo **fecha depois de um tempo com "Device Lost" /
> `0x887A0005`** ("O GPU não responderá a mais comandos"). Leva um segundo e só
> mexe na configuração do `clancy.exe`. Detalhes no
> [Passo 4](#passo-4---só-placas-nvidia-aumente-o-espaço-de-shaders-do-driver).

## Instalar e jogar

Nada de programar nem compilar: uns 10 minutos seus, mais uma espera maior na
primeira vez que o jogo abre.

**Antes de começar, você precisa de:**
- Windows 10 ou 11 (64 bits) e uma placa de vídeo **DirectX 12 Ultimate** com 8 GB ou mais: AMD RX 6000 ou mais nova, NVIDIA GTX 16 ou RTX 20 ou mais nova, ou Intel Arc. Placas mais antigas (RX 400/500/5000, GTX 10 e anteriores) não rodam o jogo: ele usa mesh shaders e ray tracing.
- **A sua cópia do jogo**: a pasta que tem o `game_scarlett_master.exe` dentro.
- Uns 3 GB livres no disco onde você colocar o Clancy (ele guarda ali o cache
  de shaders).

### Passo 1 - Baixe o Clancy

Abra a página de [Releases](https://github.com/ka1qux/clancy-larp/releases/latest)
e baixe o arquivo **`Clancy-<versão>.zip`** (em *Assets*).

### Passo 2 - Extraia

Clique com o botão direito no zip > **Extrair tudo...** e escolha uma pasta só
para ele, por exemplo **`D:\Clancy`**.

> Evite `Arquivos de Programas` e não abra direto de dentro do zip: o Clancy
> grava os saves, os ajustes e o cache ao lado dele, então precisa de uma pasta
> normal.

### Passo 3 - Abra o Clancy Launcher e deixe ele baixar o DirectX e o FSR

Dentro da pasta, dê dois cliques em **`Clancy Launcher.exe`**. Na primeira vez
ele pergunta se pode baixar estes arquivos direto de quem os fez, e confere se
cada arquivo é o original (pela assinatura digital e pela impressão digital do
arquivo):

| O quê | De onde | Precisa? |
|---|---|---|
| DirectX 12 Agility SDK | Microsoft (nuget.org) | **Sim** |
| AMD FSR (imagem mais nítida) | AMD (GitHub) | Recomendado |
| NVIDIA DLSS (só placas NVIDIA RTX; nas outras é pulado) | NVIDIA (GitHub) | Recomendado em RTX |

Responda **Sim**: o download roda dentro da janela, que avisa quando terminar
(uns 95 MB, uma vez só). Os botões **Baixar** do painel **Status** baixam de
novo um arquivo de cada vez.

### Passo 4 - Só placas NVIDIA: aumente o espaço de shaders do driver

> [!WARNING]
> **Não pule este passo numa placa NVIDIA.** É uma causa comum de crash na
> NVIDIA ("Device Lost", `0x887A0005`, "O GPU não responderá a mais comandos").

1. Abra a pasta do Clancy.
2. Clique com o botão direito em **`nvidia-shader-heap.cmd`** > **Executar como
   administrador**, e responda **Sim** na pergunta do Windows.
3. A janela mostra a nova configuração do driver (2048 MiB); aperte qualquer tecla para fechar.

Ele aumenta o espaço de shaders do driver da NVIDIA para o `clancy.exe` de 512 MB
para 2048 MB (só para o `clancy.exe`; os outros jogos não mudam). É feito uma vez;
faça de novo se o jogo voltar a fechar com "Device Lost" depois de atualizar o
driver. O launcher também lembra você ao abrir, se ainda não foi feito.

Placas AMD e Intel pulam este passo.

### Passo 5 - Escolha o jogo

Na janela do Clancy Launcher (`Clancy Launcher.exe`; o `Clancy.cmd` também a
abre):

1. Na página **Jogo**, clique em **Procurar...** e escolha a pasta da sua
   cópia do jogo (a que tem o `game_scarlett_master.exe`).
2. Olhe o painel **Status**: todas as linhas devem ficar com a **bolinha
   verde**. Se alguma ficar vermelha, o botão **Baixar** ao lado instala o que
   falta.
3. O idioma da janela fica no canto superior direito (English / Português).

### Passo 6 - Jogue

Aperte o botão grande **JOGAR**.

**A primeira vez demora** (de 10 a 30 minutos): o Clancy prepara todos os
shaders do jogo para a sua placa de vídeo. Um contador no topo da janela do
jogo mostra o progresso, e o jogo espera na primeira tela até chegar a 100%.
**Isso só acontece uma vez**: da próxima vez o jogo abre em segundos.

### Se o Windows mostrar um aviso azul

Na primeira vez pode aparecer *"O Windows protegeu o computador"*, porque o
Clancy é um projeto gratuito, sem certificado de assinatura pago. Clique em
**Mais informações** > **Executar assim mesmo**. Tudo no zip é compilado a
partir do código deste repositório.

## O que é o clancy.exe?

O `clancy.exe` (dentro de `bin\`) é o Clancy em si: o programa que carrega o
executável do jogo e o roda, respondendo às chamadas que o jogo faz ao sistema
do Xbox e transformando os gráficos dele em DirectX 12. **Você não precisa
abri-lo**: o `Clancy Launcher.exe` é o launcher, e o botão **JOGAR** inicia o
`clancy.exe` com as suas escolhas. Se você der dois cliques nele, ele só mostra
a ajuda de linha de comando e fecha.

## Bom saber

- **Configurações recomendadas** (página Jogo): o launcher lê a memória da
  placa de vídeo, a tela e a RAM e sugere a resolução, o modo do FSR, o
  limite de FPS e o detalhe das texturas; nada muda se você não aceitar. Uma
  pasta nova pergunta uma vez, na primeira abertura.
- **F10** no jogo abre o menu do Clancy (imagem, controles, limite de FPS,
  SDR/HDR); **F9** mostra o painel de desempenho.
- **F6** solta e recaptura o mouse; **[** e **]** mudam a sensibilidade;
  **F7** liga e desliga a primeira pessoa.
- O modo do upscaler (nativo, qualidade, desempenho...) pode ser trocado no
  F10 durante o jogo: a imagem para por um instante enquanto o jogo refaz as
  texturas de tela, e o FPS volta em seguida.
- As **opções gráficas do próprio jogo** no F10 (iluminação global, reflexos,
  espelhos...) ainda estão em teste: trocá-las com o jogo rodando pode
  estragar a imagem ou derrubar o FPS. Depois de mudar uma delas, reinicie o
  jogo.
- **F9** mostra, além do FPS: a resolução em que o jogo desenha, a de saída,
  o upscaler ativo e a RAM do jogo e do PC; o painel completo mostra também o
  uso e o clock da CPU e da placa de vídeo, a temperatura, a ventoinha e o
  consumo da placa (o que o driver informar) e a memória de vídeo.
- **Placas AMD Radeon: AMDNR.** Na página **Mods** do launcher, a opção
  *Renderização neural: AMDNR (OptiScaler para AMD)* baixa a versão mais nova
  do [AMDNR](https://github.com/3zwr1/AMD-NR---OptiScaler) (FSR 4, geração de
  quadros, renderização neural), confere o SHA-256 e instala em `bin\`;
  desligar a opção remove o que foi instalado. Deixe o upscaler em FSR; no
  jogo, **Insert** abre o menu do AMDNR e **Home** liga e desliga. A
  renderização neural precisa de um runtime com a rede dele, que vem do
  `nvngx_dlssnr.dll` da NVIDIA (uma cópia sua, assinada): com o **NeuralHub**
  instalado no PC, o **Daniel 0.9** aparece no menu e funciona; o **Mochi** só
  é preparado pelo launcher do próprio AMDNR. Se a memória de vídeo faltar,
  baixe o orçamento de streaming. São versões alfa. Detalhes em
  [docs/frame-generation.md](docs/frame-generation.md#5-amd-radeon-amdnr-optiscaler-for-amd).
- **FPS estável.** Na página **Tela**, digite no *Limite de FPS* o valor que
  quer travar (por exemplo 20) e ligue logo abaixo *Geração de quadros 2× para
  FPS estável*: 20 quadros do jogo, 40 na tela. Escolha um valor que o jogo
  sempre alcança.
- **Configurações recomendadas** (página Jogo): consideram o modelo da placa,
  a memória dela, as threads do processador e a tela. É uma estimativa, não
  uma medição.
- **Liberar o PC** (página Ferramentas): lista navegadores, Discord, outros
  launchers e programas parecidos que estão abertos, com a memória de cada um;
  você marca quais fechar. Programas do Windows, drivers e antivírus nunca
  aparecem.
- **Com o AMDNR:** *Barra de desempenho no topo* (página Avançado). O
  carregador do próprio NeuralHub (`winmm.dll`, menu no End) ocupa o lugar do
  AMDNR: é um ou outro. O DLSS de upscaling pelo NeuralHub não pega o FSR do
  Clancy; em placas RDNA 4, fique com o FSR 4.
- Os seus saves ficam na pasta do Clancy (`data\`). **Atualizações:** o
  launcher procura uma versão nova ao abrir; em *Ferramentas > Atualizações*
  ele baixa, confere o SHA-256 e instala por cima da pasta (saves,
  configurações, cache e DLLs ficam). As versões são numeradas (`v1.1.0`,
  ...); a sua aparece no topo da janela e no arquivo `VERSION`. (Quem tem a
  primeira, v1.0.0, extrai o zip novo por cima da pasta uma vez.)

## Desempenho: o que esta versão muda

Cada mudança abaixo tem uma variável `CLANCY_*`, para poder ser desligada numa
comparação. Nenhuma muda a imagem. Medido num Intel Core i5-13600KF com AMD
Radeon RX 7800 XT e 32 GB, nos dois primeiros minutos no mundo, duas execuções
de cada versão alternadas (A/B/B/A), 1.7.0 contra 1.7.1:

| Variável | Padrão | O que faz |
|---|---|---|
| `CLANCY_BUFOBJ_MAPPED` | ligado (`0` desliga) | As cópias dos buffers do jogo ficam na memória da placa que o processador escreve direto (Resizable BAR), na hora em que o jogo escreve, em vez de passar pela fila de cópia antes de cada envio; sem Resizable BAR fica o caminho antigo |
| `CLANCY_ZERO_LOOPS` | ligado (`0` desliga) | Em processadores sem a instrução `clzero` do console (Intel), os laços do jogo que limpam memória rodam como código comum do Clancy, em vez de uma exceção interceptada por laço (cerca de 30 mil por segundo) |

| Saída | FPS médio | Quadro mediano | 1% mais lento (P99) |
|---|---|---|---|
| 1280x720, desenhado em 640x360 (FSR Desempenho) | 38,4 para 43,3 (+13 %) | 24,7 para 23,0 ms (-7 %) | 40,7 para 30,3 ms (-26 %) |
| 1280x720 | 38,0 para 42,3 (+11 %) | 25,2 para 23,3 ms (-7 %) | 41,2 para 30,1 ms (-27 %) |
| 2560x1440 | 29,1 para 29,5 (o limite é a placa) | 34,2 para 33,8 ms | 43,4 para 36,4 ms (-16 %) |

O ganho é do lado do processador: onde a placa é o limite (2560x1440 nessa
placa) ele aparece como menos quadros lentos, não como FPS médio maior; numa
resolução menor, ou com um processador mais lento, aparece como mais FPS.

## Deu problema?

| O que acontece | O que fazer |
|---|---|
| Fecha na hora / "no device" | Falta o DirectX: clique em **Baixar** no painel **Status** do launcher. |
| Placa NVIDIA: fecha com "Device Lost" / 0x887A0005 depois de um tempo | O espaço de shaders do driver está no padrão de 512 MB. Clique com o botão direito em **`nvidia-shader-heap.cmd`**, na pasta do Clancy > **Executar como administrador**: ele ajusta para 2048 MB só para o `clancy.exe` (um perfil do driver chamado "Clancy (shader heap)"). Uma vez basta. |
| Fecha ou trava depois de um tempo, sem erro de placa | Memória virtual: o jogo usa de 24 a 30 GB numa sessão longa. A RAM e o arquivo de paginação juntos precisam de pelo menos 40 GB; desde a 1.7.3 o launcher não abre o jogo com menos e mostra o passo a passo, com os tamanhos a digitar (Iniciar, digite "Exibir configurações avançadas do sistema", Desempenho: Configurações, Avançado, Memória virtual: Alterar). |
| A primeira abertura demora muito | É a preparação dos shaders: acompanhe o contador. |
| Imagem borrada num monitor 1440p ou 1080p | Na página **Tela**, deixe ligado *Imagem no tamanho da tela*; use o FSR nativo. |
| Pequenos engasgos na primeira vez que vê um lugar | Normal: o Clancy guarda o que foi preparado para as próximas vezes. |
| Controle de PlayStation não funciona | Feche o Steam e o DS4Windows, que pegam o controle. |
| Outro problema | Na página **Ferramentas**, em *Logs para relatar um bug*, clique em **Gerar zip** e abra uma [issue](https://github.com/ka1qux/clancy-larp/issues) com ele. |

O resto da documentação (opções avançadas, como funciona, compilar a partir
do código) está no [README em inglês](README.md).
