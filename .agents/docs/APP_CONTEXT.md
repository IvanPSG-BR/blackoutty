# blackoutty — Contexto do Aplicativo

## Propósito

blackoutty é um timer Pomodoro de terminal cujo diferencial é a **pausa forçada**: ao terminar uma sessão de trabalho, suspende o sistema com um alarme de despertar programado para o fim da pausa. O usuário se levanta de verdade e a máquina só volta no horário; ao acordar, o aplicativo avisa que a pausa terminou e espera o usuário iniciar o próximo trabalho.

A reescrita em Rust com TUI busca portabilidade (Linux e Windows) e leveza, mantendo a experiência de terminal e acrescentando controle por CLI para scripts e agentes, bandeja opcional, integração opcional com Super Productivity, configuração simples e notificação sonora.

Por quê:

- impor pausas reais a quem não consegue parar sozinho;
- caber no fluxo de trabalho: terminal, segundo plano/bandeja e automação via CLI;
- integrar opcionalmente com quem já usa Super Productivity para temporização de foco;
- instalar e configurar sem atrito.

## Princípios de funcionamento

- A sessão não pertence à TUI: é compartilhada entre TUI, bandeja e CLI. Fechar a TUI desconecta a interface, não cancela trabalho nem pausa.
- A instância de execução nasce sob demanda e termina quando ociosa e sem TUI ou bandeja conectados; sessão ativa ou bandeja conectada a mantêm viva. `shutdown` encerra tudo.
- Segundo plano é opcional e explícito: sem `--tray` não há ícone de bandeja.
- No modo normal, blackoutty é dono do ciclo. No modo Super Productivity, o SP é dono do ciclo e blackoutty apenas observa e age sobre o estado de pausa.
- Suspensão é o padrão no modo normal, mas pode ser desligada por sessão (`--no-suspend`). Se o sistema não suportar ou a suspensão falhar, o fluxo degrada para contagem de pausa com som e erro visível, sem travar a sessão.
- Configuração única, editável pela TUI ou pela CLI, valendo a partir da próxima sessão.
- A CLI é superfície de controle e consulta; reagir ao estado é responsabilidade de aplicações externas, que consultam o estado sob demanda.

## Modo normal

### Ciclo de trabalho

1. `start` inicia uma sessão de trabalho com as durações configuradas (ou overrides daquela sessão).
2. O trabalho pode ser pausado e retomado; `cancel` aborta a sessão e volta a ocioso sem contar como concluído.
3. Ao terminar o tempo de trabalho:
   - a sessão conta nas estatísticas e avança o ciclo;
   - toca 1 aviso sonoro;
   - com suspensão ativa: programa o despertar para a duração da pausa (curta ou longa) e suspende o sistema;
   - com `--no-suspend`, ou se a suspensão falhar/for indisponível: roda uma pausa com contagem regressiva própria e reporta a falha de forma visível.
4. Fim da pausa:
   - no despertar automático ou no fim da contagem sem suspensão, toca 3 avisos sonoros e entra em “pausa concluída”, aguardando um novo início;
   - acordar manualmente antes do alarme não re-suspende a pausa nem dispara os três toques; o estado mostra o tempo restante que a pausa teria.
5. O próximo trabalho só começa por ação explícita; não há início automático.

`start` com sessão ativa é erro. `cancel` não encerra a instância de fundo. Não existe `skip`.

### Pausa longa

- `long_break = 0` desliga a pausa longa (padrão); qualquer valor maior que zero liga.
- `long_break_every` define a cada quantos trabalhos concluídos a próxima pausa é longa.
- Só trabalho cujo tempo chega ao fim conta e avança o ciclo; `cancel` não conta.
- O progresso do ciclo é persistente entre reinícios e ao atravessar a virada de dia; só zera após concluir uma pausa longa.
- A pausa longa usa o mesmo mecanismo da curta: suspensão com despertar ou contagem regressiva com som.

### Tarefa e estatísticas

- Tarefa é um rótulo manual definido em `start --task` ou editado na TUI quando o estado é ocioso, pausado ou pausa concluída.
- Estatísticas contam trabalhos concluídos: total do dia (reinicia na virada de data) e total acumulado (nunca reinicia).
- Contagem e ciclo são persistidos entre execuções.
- Não existe arquivo de status para painéis; integrações usam `status --json`.

### Som

- Som curto embutido no binário, igual em Linux e Windows, sem depender do tema de sons do sistema. Se o áudio falhar, não bloqueia o fluxo; com TUI, o BEL do terminal é o fallback.
- 1 toque no fim do trabalho; 3 toques no fim da pausa (despertar automático ou fim da contagem).
- Despertar manual antecipado, início, pausa e cancelamento não tocam.
- No modo SP, blackoutty toca só antes de suspender e ao acordar; os sons de foco do SP ficam com o SP.
- Configurável por `sound = true|false`, padrão ligado; sem controle de volume.

### Configuração

- Arquivo único no diretório de configuração padrão do SO, editável pela TUI (tela de settings) e pela CLI. Mudanças valem para a próxima sessão, não alteram a sessão em andamento e não exigem reiniciar a instância.
- Chaves e padrões:
  - `work`: 25 minutos
  - `break`: 5 minutos
  - `long_break`: 0 (desligada)
  - `long_break_every`: 4
  - `sound`: `true`
  - `sp_token`: token de acesso à API local do Super Productivity, com permissão restrita e nunca visível em argumentos de linha de comando
- `start --work` e `start --break` aceitam override apenas daquela sessão, sem persistir.

## Modo Super Productivity

- Integração opcional e separada: `blackoutty sp` ativa o modo na instância em execução (combinável com `--tray`), que permanece viva observando o SP até `blackoutty sp stop` ou `shutdown`.
- No modo SP, o SP é dono do ciclo: blackoutty não tem relógio próprio nem inicia, pausa ou encerra o foco do SP. A API local do SP é somente leitura e não expõe o conteúdo da tarefa.
- Regra de suspensão: observa o estado do Focus Mode; quando há pausa em andamento com tempo restante, programa a suspensão para esse tempo restante. Trabalho, overtime, pausa pausada e API indisponível não suspendem.
- Depois de um despertar antecipado, não re-suspende a mesma pausa; só volta a agir quando o SP sair daquela pausa e entrar em outra.
- TUI e bandeja apenas refletem esse estado; a TUI continua com settings e saída.
- `start`, `pause`, `resume` e `cancel` retornam erro nesse modo; tarefa manual e estatísticas do blackoutty ficam desligadas e não incrementam.
- Token configurado por campo mascarado na TUI ou por prompt/stdin na CLI; nunca por argumento visível.
- Falhas de conexão aparecem no estado como SP indisponível ou token inválido, sem suspender, com novas tentativas.
- Pausa longa e ciclo vêm do próprio SP.

## Interface de linha de comando

- `blackoutty` ou `blackoutty tui`: abre a TUI conectada à sessão/instância.
- `blackoutty --tray`: anexa ou inicia a bandeja sem TUI; combinável com `sp`.
- `blackoutty start [--task <nome>] [--work <min>] [--break <min>] [--no-suspend]`
- `blackoutty pause`, `blackoutty resume`, `blackoutty cancel`
- `blackoutty status [--json]`: não inicia a instância; sem ela, informa que não há execução. Reporta fonte (normal/SP), estado ou fase, tempo restante, tarefa, ciclo, estado da suspensão e conexão com o SP.
- `blackoutty stats [--json]`: contagem diária e total.
- `blackoutty config show [--json]`, `blackoutty config set <chave> <valor>`, `blackoutty config reset [chave]`
- `blackoutty sp`, `blackoutty sp stop`
- `blackoutty shutdown`: encerra a instância e a bandeja.
- Saída legível por padrão; `--json` em `status`, `stats` e `config show` para scripts e agentes. Não há stream de eventos.
- Comandos de ciclo em modo SP retornam erro; `start` com sessão ativa retorna erro.

## TUI

- Teclas: `Space` inicia, pausa ou retoma; `E` edita tarefa (quando permitido); `R` cancela a sessão; `S` abre settings; `Q`/`Ctrl+C` fecham apenas a TUI, desconectando sem encerrar a sessão.
- Exibe fase, timer, tarefa, pontos do ciclo, estado de pausa concluída ou despertar antecipado, erros de suspensão e, no modo SP, o estado espelhado com controles de ciclo desabilitados.
- Settings edita as mesmas chaves da configuração, com token mascarado.

## Plataformas, suspensão e instalação

- Alvos iniciais: Linux x86_64 e aarch64; Windows x86_64.
- Suspensão com despertar é funcionalidade de primeira classe nos dois sistemas; quando o SO bloquear (permissão, timers de despertar desligados, ambiente virtualizado), cai no fallback de pausa com som e erro visível.
- Linux: instalador shell obtido via `curl`, instala no PATH do sistema, garante o suporte ao alarme de despertar do relógio de hardware e configura a permissão necessária para suspender com despertar.
- Windows: instalador PowerShell obtido via `curl.exe` ou `irm`, instala em diretório de programas do usuário e adiciona ao PATH; `winget` fica como caminho opcional futuro.
- Ambos os instaladores oferecem desinstalação.
- Sons embutidos evitam dependências de mídia; não há runtime externo.

## Fora do escopo atual

- Arquivo de status para painéis (usar `status --json`).
- Controle de volume.
- Eventos ou streaming na CLI.
- Windows arm64 e `winget`.
