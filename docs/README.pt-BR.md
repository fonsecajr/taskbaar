# Taskbaar

Barra de tarefas rolável para o Windows 11, escrita em Rust. Não é outra barra:
é a **sua** barra, completa (Iniciar, fixados, bandeja, relógio), que deixa de
encolher botões e passa a rolar quando não cabe tudo.

- **Nenhum botão encolhe** e nada vai para o «...»: todos ficam em tamanho cheio.
- **A roda do mouse rola os botões**, sobre a barra inteira (botões, bandeja ou
  relógio), 3 botões por passo.
- **Programas em execução logo abaixo do Iniciar**; os só fixados vêm atrás.
- **A visão fica onde você deixou.** Um programa que acaba de abrir é mostrado;
  a janela ativa é trazida para a tela quando ela muda (se estiver fora).
- **Setas opcionais dizem onde a lista continua** (desligadas por padrão; ligue
  `overflow_arrows` no `config.toml`). Um chevron aparece numa ponta da lista
  só enquanto houver botões escondidos ali; clicar nele vai direto àquele fim
  da lista.
- Barra na vertical ou na horizontal: o mesmo código, o eixo trocado; na
  horizontal, com os botões centralizados ou à esquerda.

## Instalar

```
cargo build --release
target\release\taskbaar-ctl.exe install
```

O `install` copia o mod e os dois programas de controle para
`%LOCALAPPDATA%\Taskbaar\app\<build>\` (uma pasta por build), faz o Windows
iniciar o vigia silencioso `taskbaar-watch` no logon (chave Run do usuário,
valor `Taskbaar`) e o inicia. Dali em diante o vigia carrega o mod em todo
`explorer.exe` que começa, inclusive a cada logon.

**Começar com o Windows** é uma opção. Na primeira instalação ela fica ligada;
depois fica como você a deixou, e um build novo só toma o lugar do anterior.
Para mudar: o item «Start with Windows» no menu do ícone **T** da bandeja, ou

```
taskbaar-ctl autostart on|off|status
```

O estado fica onde o próprio Windows guarda isso (a chave Run do usuário). Se
você desligar o programa nas Configurações do Windows (Aplicativos >
Inicializar), o Taskbaar lê esse «não» e o menu mostra desmarcado; ligar pelo
menu ou pelo comando limpa o que as Configurações tinham contra.

Para **atualizar**: `cargo build --release` e `install` de novo. O build novo
passa a valer no próximo reinício do `explorer.exe`.

Para **desinstalar**: `taskbaar-ctl uninstall` — tira a chave Run, encerra o
vigia, desativa o mod no `explorer.exe` que está rodando e remove as cópias
(uma cópia ainda carregada só sai quando o `explorer.exe` reiniciar).

## Configurar

O jeito mais curto é o ícone do Taskbaar na área de notificação (dele cuida o
vigia; se não estiver à vista, está na seta de ícones ocultos). O menu tem a
velocidade da roda (lenta, média, rápida), «Abertos no topo» (desmarcado = não
mover os programas abertos), «Seguir a janela ativa», «Inverter a roda»,
«Começar com o Windows» e «Abrir config.toml». Cada escolha dos quatro
primeiros muda só a linha dela no arquivo, comentários inclusos, e vale na
hora. Escolher uma velocidade transforma em comentário os ajustes finos
`buttons_per_notch` e `pace_ms`, que venceriam a velocidade. «Começar com o
Windows» não fica no arquivo: é a opção de inicialização, guardada pelo
Windows (veja **Instalar**).

Tudo o mais fica no arquivo:

`%APPDATA%\taskbaar\config.toml`. O mod relê o arquivo sozinho: mude um valor
e ele vale na próxima rodada da roda, sem reiniciar nada. Linha que ele não
entende é ignorada e anotada no log; o valor anterior continua valendo.

| Chave | Padrão | O que faz |
|---|---|---|
| `[taskbar] running_first` | `true` | Programas em execução logo abaixo do Iniciar. `false` = não mover os abertos: tudo na ordem do Windows. |
| `[taskbar] follow_active` | `true` | Levar o botão da janela ativa para a tela quando a janela ativa muda. |
| `[taskbar] overflow_arrows` | `false` | Um chevron em cada ponta da lista onde houver botões fora da vista, só enquanto houver. Clicar nele vai direto àquele fim da lista. Desligado por padrão, e só se liga aqui (não no menu da bandeja). |
| `[scroll] speed` | `"media"` | Velocidade da roda: `"lenta"` (1 botão por passo, um passo a cada 150 ms no máximo), `"media"` (3 botões, 80 ms) ou `"rapida"` (6 botões, 40 ms). `buttons_per_notch` e `pace_ms` próprios vencem a velocidade. |
| `[scroll] buttons_per_notch` | `3` | Quantos botões cada passo da roda pula (1 a 20). |
| `[scroll] invert` | `false` | Roda para baixo vai em direção ao Iniciar. |
| `[scroll] animation_ms` | `0` | Suavizar a mudança de lugar (0 a 2000). `0` = salto seco. |
| `[log] enabled` | `false` | Gravar o `mod.log` (na hora) e o `crash.log` (a partir do próximo início do Explorer). Ligue para investigar um problema e desligue depois. |
| `[scroll] pace_ms` | `80` | Intervalo mínimo entre dois passos da roda, em ms (0 a 1000). Segura mouses de rolagem suave (Logi Options+), que mandam um passo a cada ~15 ms. `0` = todo passo conta. |

## Comandos

```
taskbaar-ctl install [--dll <path>]            carregar o mod a cada logon
taskbaar-ctl uninstall                         desfazer o install
taskbaar-ctl autostart on|off|status           começar com o Windows: liga, desliga, diz
taskbaar-ctl inject [--force] [--probe] [--dll <path>]   carregar no explorer.exe agora
taskbaar-ctl eject                             desativar o mod
taskbaar-ctl status                            o que o mod está fazendo
taskbaar-ctl log [-n <lines>] [-f]             ver ou seguir o log
taskbaar-ctl watch                             carregar em todo início do explorer, com a trava de queda
taskbaar-ctl safe-mode on|off|status           o botão de emergência
taskbaar-ctl selftest                          exercita o objeto COM do mod aqui mesmo
```

`inject`, `eject`, `status` e `log` também aceitam `--pid <pid>`, para carregar
a sonda em outro programa que hospeda XAML (uma execução de teste, em que uma
queda não custa nada).

## Segurança

- **Trava de queda:** se o `explorer.exe` sair até um minuto depois de uma
  injeção três vezes em dez minutos, o vigia liga o *safe-mode* e para de
  injetar até você rodar `taskbaar-ctl safe-mode off`.
- **Safe-mode:** com a flag presente (`%LOCALAPPDATA%\Taskbaar\safe-mode`) o mod
  carrega e fica inerte. É o botão de emergência.
- **Um lançamento por processo:** uma segunda cópia do mod no mesmo
  `explorer.exe` se recusa a inicializar (o diagnóstico XAML só pode ser lançado
  uma vez por processo).
- **Pânicos não derrubam o shell:** o perfil de release usa `panic = "unwind"`,
  cada entrada vinda do Windows é cercada, e o que escapar é registrado e o mod
  recua sozinho.
- **Atualização do Windows:** o mod se ancora na árvore XAML da barra, não em
  endereços. Se não achar o que espera, fica inerte e escreve no log.

## Limitações conhecidas

- **Com animação ligada**, um botão pode sumir por um instante na borda da tela
  durante o movimento. Por isso o padrão é salto seco.
- **Reordenar fixados arrastando** pode se confundir com a ordem «abertos
  primeiro»: o Windows calcula a posição de soltar pela ordem dele.
- **Com a tecla**, `Win+T` percorre também botões que estão fora da tela.
- **A barra horizontal** foi exercitada num Windows Sandbox (build 26100.10068,
  centralizada e à esquerda) com mensagens de roda e de clique postadas na
  barra, não com um mouse de verdade; nunca numa barra horizontal de uso
  diário.
- **Só um consumidor do Diagnóstico XAML por processo:** não rode junto com
  Taskbar Styler ou TranslucentTB.
- **Testado em uma máquina:** Windows 11 26H2 (build 26300, binários do shell
  26100.10248), barra vertical à esquerda, em 125% e em 200% de escala; e num
  Windows Sandbox (build 26100.10068) com a barra horizontal.
- `eject`/`uninstall` devolvem a barra nativa na próxima arrumação dela, ou no
  próximo reinício do `explorer.exe`.

## Como funciona, por dentro

O mod é uma DLL (`taskbaar-mod`) carregada no `explorer.exe` pela API de
Diagnóstico XAML — o mesmo caminho do UWPSpy e do Taskbar Styler:

1. `InitializeXamlDiagnosticsEx` entrega ao mod as mudanças da árvore visual.
2. Aí ele acha o repetidor da barra (`ItemsRepeater#TaskbarFrameRepeater`) e
   intercepta o layout dele (`TaskbarCollapsibleLayout`, pela vtable), e manda
   arrumar de novo na hora.
3. **A mentira do tamanho:** o layout nativo é medido e arrumado como se a barra
   tivesse comprimento para todos os botões, e nunca colapsa nada. O que ele
   pedir de volta é recortado para a barra de verdade.
4. Depois da arrumação nativa, o mod dispõe os botões do jeito dele (abertos
   primeiro) e os mostra por uma janela do tamanho do espaço entre o Iniciar e a
   bandeja; os demais vão para um canto fora da tela. Numa barra com os botões
   centralizados, o Iniciar, a Busca e o Modo de Exibição ficam onde o Windows
   os centralizou enquanto os botões cabem depois deles; quando deixam de caber,
   esse grupo vai para a ponta esquerda da barra, que é para onde o próprio
   Windows o leva quando a lista cresce além do espaço.
5. A roda de um mouse de verdade não passa pela fila de mensagens da thread da
   barra: o XAML a recebe por outro caminho, e um `WH_GETMESSAGE` só vê roda
   postada à mão. Por isso uma thread do mod mantém um gancho de mouse de nível
   baixo (`WH_MOUSE_LL`), que vê toda roda e repassa à thread da barra (como a
   mensagem `Taskbaar.Wheel`) as que estão sobre uma janela dela; nada é
   engolido. O `WH_GETMESSAGE` continua recebendo a roda postada e as
   mensagens do próprio mod (a janela de entrada do XAML não pode ser
   subclasseada: `inputsite.dll` derruba o processo se for). A posição do mouse
   é medida a partir da janela da barra, não da janela a que a mensagem foi
   endereçada.
6. O layout nativo guarda a posição de cada item (um `std::vector<Rect>` do
   objeto dele) e, no fim da arrumação, avisa a barra, que repassa as posições
   ao `explorer.exe`: é por elas que o menu do botão direito e as miniaturas
   abrem. Como o mod mexe nos botões depois disso, ele regrava o vetor com os
   lugares dele e repete o aviso. Onde ficam o vetor e o aviso é lido do
   próprio código do layout (o override que o gancho substituiu e a
   implementação que ele chama), só com sequências exatas de instruções; se
   uma atualização do Windows mudar esse código, o mod deixa as posições como
   estão (os menus voltam a abrir no lugar antigo) e diz isso no log.
7. «Aberto» é lido do indicador de execução do próprio botão
   (`RunningIndicator`); «janela ativa», do indicador mais comprido. A troca de
   janela ativa chega por um `WinEvent` de primeiro plano.
8. As setas são elementos do próprio mod, postos por cima da barra como o
   último filho do painel onde a lista está. Cada uma só aparece enquanto há
   botões escondidos além dela, e clicar nela vai direto àquele fim da lista.

Um programa em execução é reconhecido pelo botão, não por lista de processos:
funciona para qualquer app, inclusive os da Store.

## Onde olhar quando algo não bate

Com `[log] enabled = true` no `config.toml` (desligado por padrão):

- `%LOCALAPPDATA%\Taskbaar\mod.log` — o log do mod (o que muda na barra;
  `taskbaar-ctl log -f` segue).
- `%LOCALAPPDATA%\Taskbaar\watch.log` — o que o vigia fez.
- `%LOCALAPPDATA%\Taskbaar\crash.log` — toda exceção de primeira chance no
  `explorer.exe`, com módulo e deslocamento dos endereços de retorno.

## Layout do repositório

```
crates/taskbaar-mod/      a DLL que roda dentro do explorer.exe
crates/taskbaar-ctl/      taskbaar-ctl (console) e taskbaar-watch (silencioso)
crates/taskbaar-testwin/  janelas de teste fora da tela, para a lista crescer
tools/inspect-taskbar.ps1 diagnóstico só-leitura da barra (etapa 0)
tools/refs/               fontes de referência (ItemsRepeater etc.)
```

Tudo em Rust. PowerShell e Python só aparecem como descartáveis de diagnóstico
em `tools/out`.

## Documentação do projeto

`EXPORT\playbook.md` (decisões e medições por versão), `EXPORT\prompt-total.md`
(briefing para retomar o projeto com qualquer agente) e
`EXPORT\conversa-<data>.md` (sessões curadas), com o diário cru em
`EXPORT\_diario\`. A pasta `EXPORT\` fica só na máquina de quem desenvolve,
fora do git.
