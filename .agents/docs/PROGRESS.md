# Progresso do desenvolvimento

## Estado atual

- Marco atual: aguardando aprovação do roadmap inicial
- Status: roadmap inicial proposto
- Último slice revisado: nenhum

## Próximo slice

### Slice 0.1 — Baseline Rust compilável

**Objetivo:** Fechar o estado atual em uma branch de baseline que compila e passa no gate local, preservando a migração Rust, os artefatos do método, a configuração do OpenCode e as skills restauradas/adaptadas, sem iniciar funcionalidades do app.

**Critério de aceite:**
- [ ] Branch criada a partir de `main` preservando o working tree atual; `main` permanece intocada.
- [ ] O binário compila e o esqueleto TUI atual abre e encerra com `Q`/`Ctrl+C` sem erro.
- [ ] Migração Rust, docs do método, configuração `.opencode` e skills ficam no mesmo commit de baseline, sem outras alterações de comportamento.
- [ ] Gate local passa e o slice é revisado antes do PR.

**Verificação:**
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test --all-targets`
- [ ] Execução manual do binário: abrir, confirmar tela inicial e encerrar por `Q`/`Ctrl+C`.

**Dependências:** Nenhuma
**Escopo provável:** Organização mínima do binário Rust e documentação de estado; sem CI e sem funcionalidades novas.
**Tamanho estimado:** Pequeno

## Roadmap aprovado

Status: aguardando aprovação do usuário.

### Marco 0 — Baseline e fundação
- [ ] 0.1 Baseline Rust compilável (próximo slice)
- [ ] 0.2 CI multiplataforma: Linux + Windows com fmt/clippy/test e check de build aarch64 Linux; remover macOS

### Marco 1 — Núcleo, configuração e persistência
- [ ] 1.1 Configuração única no diretório padrão do SO: chaves/padrões, validação, persistência atômica e token com restrição de acesso
- [ ] 1.2 Relógio/ambiente abstratos + regras do ciclo normal e da pausa longa em memória (estados, start/pause/resume/cancel, tarefa, ciclo, estatísticas)
- [ ] 1.3 Persistência de estatísticas e progresso do ciclo: total diário com virada de data, acumulado, retenção/restauração e reset após pausa longa

### Marco 2 — Instância compartilhada e CLI do modo normal
- [ ] 2.1 Instância única sob demanda + protocolo IPC local: attach/controle, `status` não inicia instância, `shutdown`, saída quando ociosa sem UIs
- [ ] 2.2 CLI de ciclo no modo normal: `start` (tarefa, overrides, `--no-suspend`), `pause`, `resume`, `cancel` e erros de estado/sessão ativa
- [ ] 2.3 Consulta e configuração pela CLI: `status [--json]`, `stats [--json]`, `config show/set/reset [--json]`, saída legível, token só por prompt/stdin e mudanças valendo na próxima sessão
- [ ] 2.4 Som curto embutido no binário: reprodução Linux/Windows, falha não bloqueia, gancho de fallback BEL para TUI e abstração testável
- [ ] 2.5 Ciclo completo sem suspensão: fim do trabalho com 1 som e contagem/estatística, pausa curta/longa por contagem com 3 sons ao fim, “pausa concluída” e testes com relógio/som falsos

### Marco 3 — Pausa forçada
- [ ] 3.1 Regras de suspensão na máquina de estados: programar despertar, suspender, falhar para contagem com erro visível, despertar manual antecipado sem re-suspender e sem 3 sons
- [ ] 3.2 Backend Linux de suspensão com alarme de despertar + diagnóstico de suporte/permissão; smoke test manual registrado
- [ ] 3.3 Backend Windows de suspensão com alarme de despertar + diagnóstico; cross-check de compilação e smoke test manual registrado
- [ ] 3.4 Integração do fluxo de pausa forçada na CLI/instância: `--no-suspend`, fallback, relato de estado/erro de suspensão e sons 1/3 conforme o caso

### Marco 4 — TUI
- [ ] 4.1 TUI principal conectada à instância: fase, timer, tarefa, pontos do ciclo, pausa concluída/despertar antecipado, erros e atualização ao vivo
- [ ] 4.2 Controles da TUI: `Space`, edição de tarefa com `E`, cancelamento com `R`, fechamento com `Q`/`Ctrl+C` sem encerrar sessão e fallback BEL quando o áudio falhar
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

## Bloqueios

- Nenhum.
