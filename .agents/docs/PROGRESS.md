# Progresso do desenvolvimento

## Estado atual

- Marco atual: Marco 4 — TUI (branch `feature/marco-4` a partir de `main` com PR #11 mesclado)
- Status: Marcos 0, 1, 2 e 3 concluídos; Marco 4 em andamento
- Último slice revisado: 4.2 — controles da TUI
- Concluído: configuração única validada com escrita atômica; relógio/ambiente abstratos e ciclo em memória com start/pause/resume/cancel, tarefa, pausa longa, progresso e estatísticas; persistência atômica de estatísticas e progresso com virada de data e reset só após pausa longa; instância única com endpoint local autenticado, attach/detach, `status` sem iniciar, `shutdown`, saída ociosa e restauração de estado; CLI de ciclo com start/tarefa/overrides/--no-suspend, pause/resume/cancel, erros de estado e config recarregada a cada sessão; status/stats/config com saída legível e JSON, token por stdin/prompt e ajustes valendo na próxima sessão; som curto WAV embutido com reprodução Linux/Windows, falha não bloqueante e gancho BEL; ciclo normal completo sem suspensão com 1/3 toques, `sound=false`, pausa concluída, persistência e testes com relógio/som falsos; regras de suspensão no ciclo com prazo de despertar, falha para contagem com erro, despertar automático/antecipado sem re-suspensão e `--no-suspend`; backend Linux de suspensão com alarme RTC, escolha `mem`/`freeze`, diagnóstico e testes em sysfs temporário; backend Windows com timer de despertar, privilégio de desligamento, diagnóstico e cross-check de compilação; integração da suspensão na instância com persistência antes de suspender, fallback para contagem com erro visível, status texto/JSON com erro e despertar antecipado e testes com fakes; TUI principal conectada à instância com atualização ao vivo, exibição de fase/timer/tarefa/ciclo/pausa concluída/despertar antecipado/erros de suspensão, terminal pequeno e desconexão sem encerrar sessão; controles da TUI com Space/E/R/Q/Ctrl+C, edição de tarefa nos estados permitidos, `EDIT_TASK` no IPC, contador de falhas de áudio com fallback BEL e testes; 91 testes unitários e 13 de integração passam e gate Linux + cross Windows limpo.

## Próximo slice

### Slice 4.3 — Tela de settings da TUI

**Objetivo:** abrir a tela de settings com `S`, editar as mesmas chaves da configuração com validação, token mascarado e gravação atômica cujo efeito fica para a próxima sessão.

**Critério de aceite:**
- [ ] `S` na TUI principal abre settings; `Esc`/`S` voltam à tela principal e `Q`/`Ctrl+C` fecham a TUI.
- [ ] Lista mostra `work`, `break`, `long_break`, `long_break_every`, `sound` e `sp_token`, com seleção e edição por teclado.
- [ ] Valores inválidos são rejeitados com mensagem, sem alterar configuração em memória nem arquivo; valores válidos são gravados no arquivo de configuração.
- [ ] Token existente aparece mascarado, token em digitação também é mascarado e nunca aparece em tela nem em mensagens.
- [ ] Alterações não são aplicadas à sessão em andamento; próxima sessão lê o novo valor.
- [ ] Testes cobrem abertura/fechamento, edição, navegação, validação, máscara de token e gravação.

**Verificação:**
- [ ] Testes: `cargo test --all-targets`
- [ ] Gate: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, clippy cross `x86_64-pc-windows-gnu`
- [ ] Checagem comportamental: renderização com token secreto não contém o segredo; arquivo salvo recarrega com os valores novos.

**Dependências:** Slice 4.2

**Escopo provável:** módulo de TUI e testes com arquivo de configuração temporário.

**Tamanho estimado:** Médio

## Roadmap aprovado

Status: Marcos 0, 1, 2 e 3 concluídos; Marco 4 em andamento; demais marcos pendentes.

### Marco 0 — Baseline e fundação
- [x] 0.1 Baseline Rust compilável
- [x] 0.2 CI multiplataforma: Linux + Windows com fmt/clippy/test e check de build aarch64 Linux; remover macOS

### Marco 1 — Núcleo, configuração e persistência
- [x] 1.1 Configuração única no diretório padrão do SO: chaves/padrões, validação, persistência atômica e token com restrição de acesso
- [x] 1.2 Relógio/ambiente abstratos + regras do ciclo normal e da pausa longa em memória (estados, start/pause/resume/cancel, tarefa, ciclo, estatísticas)
- [x] 1.3 Persistência de estatísticas e progresso do ciclo: total diário com virada de data, acumulado, retenção/restauração e reset após pausa longa

### Marco 2 — Instância compartilhada e CLI do modo normal
- [x] 2.1 Instância única sob demanda + protocolo IPC local: attach/controle, `status` não inicia instância, `shutdown`, saída quando ociosa sem UIs
- [x] 2.2 CLI de ciclo no modo normal: `start` (tarefa, overrides, `--no-suspend`), `pause`, `resume`, `cancel` e erros de estado/sessão ativa
- [x] 2.3 Consulta e configuração pela CLI: `status [--json]`, `stats [--json]`, `config show/set/reset [--json]`, saída legível, token só por prompt/stdin e mudanças valendo na próxima sessão
- [x] 2.4 Som curto embutido no binário: reprodução Linux/Windows, falha não bloqueia, gancho de fallback BEL para TUI e abstração testável
- [x] 2.5 Ciclo completo sem suspensão: fim do trabalho com 1 som e contagem/estatística, pausa curta/longa por contagem com 3 sons ao fim, “pausa concluída” e testes com relógio/som falsos

### Marco 3 — Pausa forçada
- [x] 3.1 Regras de suspensão na máquina de estados: programar despertar, suspender, falhar para contagem com erro visível, despertar manual antecipado sem re-suspender e sem 3 sons
- [x] 3.2 Backend Linux de suspensão com alarme de despertar + diagnóstico de suporte/permissão; smoke test manual registrado
- [x] 3.3 Backend Windows de suspensão com alarme de despertar + diagnóstico; cross-check de compilação e smoke test manual registrado
- [x] 3.4 Integração do fluxo de pausa forçada na CLI/instância: `--no-suspend`, fallback, relato de estado/erro de suspensão e sons 1/3 conforme o caso

### Marco 4 — TUI
- [x] 4.1 TUI principal conectada à instância: fase, timer, tarefa, pontos do ciclo, pausa concluída/despertar antecipado, erros e atualização ao vivo
- [x] 4.2 Controles da TUI: `Space`, edição de tarefa com `E`, cancelamento com `R`, fechamento com `Q`/`Ctrl+C` sem encerrar sessão e fallback BEL quando o áudio falhar
- [ ] 4.3 Tela de settings: mesmas chaves da configuração, validação, token mascarado e efeito na próxima sessão

### Marco 5 — Super Productivity
- [ ] 5.1 Cliente somente leitura da API local do SP: leitura do Focus Mode, tratamento de conexão/token inválido e novas tentativas
- [ ] 5.2 Modo SP na instância: `sp`/`sp stop`, SP como dono do ciclo, bloqueio de comandos de ciclo, tarefa/estatísticas desligadas
- [ ] 5.3 Suspensão no modo SP: agir só em pausa em andamento com tempo restante, não re-suspender após despertar antecipado, sons só antes de suspender e ao acordar
- [ ] 5.4 TUI no modo SP: estado espelhado, controles de ciclo desabilitados, settings e saída ainda funcionais

### Marco 6 — Bandeja e ciclo de vida das interfaces
- [ ] 6.1 Bandeja explícita com `--tray`: iniciar/anexar sem TUI, combinável com `sp`, refletir estado e modo SP, manter instância viva e encerrar com `shutdown`
- [ ] 6.2 Ciclo de vida completo com TUI/bandeja: fechar TUI desconecta sem cancelar; sessão ativa ou bandeja mantém instância viva; ociosa sem UIs encerra; `shutdown` encerra tudo

### Marco 7 — Instalação e entrega
- [ ] 7.1 Empacotamento dos binários para Linux x86_64/aarch64 e Windows x86_64
- [ ] 7.2 Instalador Linux via curl: instalar no PATH do sistema, habilitar suporte a alarme de despertar do relógio de hardware, configurar permissão de suspensão e oferecer desinstalação
- [ ] 7.3 Instalador Windows via curl.exe/irm: instalar em diretório de programas do usuário, adicionar ao PATH e oferecer desinstalação
- [ ] 7.4 Revisão final contra a spec, documentação de uso/instalação e registro de smoke tests manuais de hardware

## Hipóteses, decisões e desvios

- Slices que excederem ~300 linhas ou tocarem subsistemas demais serão subdivididos ao serem detalhados como próximo slice.
- Dependências novas (bandeja, áudio, IPC nativo etc.) exigem aprovação prévia antes de adicionar.
- Suspensão real, despertar e instalação em hardware ficam para smoke test manual do usuário; desenvolvimento e testes usam fakes.
- Reprodução de áudio real no Linux/Windows está implementada mas não verificada em hardware neste ambiente; smoke test manual fica pendente.
- Suspensão real no Linux está implementada mas não verificada em hardware neste ambiente; smoke test manual de suspensão/despertar RTC fica pendente.
- Suspensão real no Windows está implementada e teve apenas cross-check de compilação neste ambiente; smoke test manual de suspensão/despertar fica pendente.
- `Cargo.lock` permanece não versionado; se a reprodução de builds exigir, versionar e usar `--locked` em slice próprio.
- Formato do arquivo de configuração: texto `chave = valor`, uma chave por linha, comentários com `#`; chaves ausentes usam o padrão. No Windows a restrição do arquivo de configuração usa a ACL herdada de `%APPDATA%` (o perfil do usuário), sem API nativa adicional; em Unix o arquivo fica com modo 0600.
- Override `--break` da sessão altera a pausa curta; a pausa longa continua vindo de `long_break` da configuração. `start` sem tarefa mantém a tarefa já definida no estado (que pode ter sido editada antes).
- Estado persistido fica em arquivo `chave = valor` no diretório de dados padrão do SO (`date`, `daily`, `total`, `cycle`) e guarda apenas estatísticas e progresso do ciclo; fase ativa, tarefa e timer reiniciam ociosos após restauração. A virada de data é normalizada ao carregar e só é regravada no próximo salvamento.
- Despertar antecipado não toca aviso ao acordar; o tempo restante da pausa continua em contagem e, ao fim, a pausa conclui com os 3 avisos.
- Falha de suspensão vira contagem regressiva com erro visível na fase de pausa; o erro some quando a pausa conclui ou é cancelada.
- Falhas recorrentes só no CI Windows vinham de validar apenas Linux localmente; o método em `AGENTS.md` agora exige revisão de portabilidade Windows, clippy do target Windows, testes neutros de resolução/lock/stdio e confirmação do job Windows antes de encerrar o marco.

## Bloqueios

- Nenhum.
