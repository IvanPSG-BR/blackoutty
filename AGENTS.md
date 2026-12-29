# Instruções para agentes

## Contexto e autoridade

- `.agents/docs/APP_CONTEXT.md` é a especificação normativa do produto.
- Nunca altere, sobrescreva ou contradiga o que já está escrito nele. Ideias novas só entram como acréscimo compatível e com aprovação explícita do usuário; se código e spec divergirem ou houver ambiguidade com efeito visível, pare e pergunte.
- `.agents/docs/PROGRESS.md` é o único registro vivo de estado, roadmap, próximo slice, hipóteses, decisões, desvios e bloqueios.
- `AGENTS.md` descreve o método. `README.md` é documentação de uso/instalação.
- Não crie outros documentos de desenvolvimento (nada de `tasks/plan.md`, `tasks/todo.md`, ADR por decisão etc.). Se uma skill pedir arquivo extra, a saída vai para `PROGRESS.md`; regras deste arquivo vencem instruções de arquivo/ferramenta da skill.
- Documentos em PT-BR, registrando o quê e o porquê, com o mínimo de referências a código.

## Ambiente de execução

- As sessões rodam em Debian Proot sobre Termux, arquitetura ARM64.
- Os binários `cargo`/`rustc` do PATH padrão são do Termux/Android e falham no link; usar `/root/.cargo/bin` à frente do PATH (`PATH=/root/.cargo/bin:$PATH`), cujo host é `aarch64-unknown-linux-gnu`.

## Modelos e papéis

- Orquestração, interpretação da spec, planejamento, decisões, implementação não trivial, debugging, revisão, integração e atualização do estado: sempre `opencode/deepseek-v4.1-flash-free` (`DeepSeek V4.1 Flash Free`).
- Se a sessão orquestradora não estiver nesse modelo, ou se ele ficar indisponível/atingir limite em qualquer ponto: pare imediatamente. Não faça fallback para Qwen/outro modelo, não tente de novo automaticamente, não continue trabalho mecânico pendente; deixe o último checkpoint íntegro e informe.
- Trabalho mecânico delimitado pode ser delegado ao subagente `mechanical` (`deepinfra/Qwen/Qwen3.8-Flash`) com briefing fechado: buscar/resumir fatos, rodar build/test/lint/fmt e devolver saída curta, aplicar edição já especificada, scaffolding repetitivo, snapshots. Delegação é opcional conforme custo-benefício (em lote quando houver volume; microtarefa não compensa).
- Qwen não decide escopo, arquitetura ou comportamento; não cria subagentes. Se o briefing ficar ambíguo ou exigir julgamento, devolve ao DeepSeek. Todo resultado do Qwen é revisado pelo DeepSeek.
- Revisão de slice usa o subagente `reviewer` (DeepSeek, contexto novo, somente leitura).

## Fluxo de desenvolvimento

1. Planejamento: DeepSeek usa `planning-and-task-breakdown` em modo somente leitura para propor marcos e slices pequenos; o roadmap fica em `PROGRESS.md` e o usuário aprova uma única vez. Depois, detalhe apenas o próximo slice em `PROGRESS.md`; não peça aprovação por slice.
2. Slice: objetivo único, vertical, pequeno (alvo até ~300 linhas alteradas), com critério de aceite e verificação definidos; um slice por vez.
3. Execução: siga os guardrails abaixo; use as skills por gatilho.
4. Verificação: execute o gate mínimo e registre evidência.
5. Revisão: antes de considerar o slice concluído, acione o `reviewer` independente com `code-review-and-quality` contra `APP_CONTEXT.md` e o critério de aceite. O revisor verifica o resultado executando as verificações aplicáveis, não só lendo o diff. Achados são `bloqueante` ou `sugestão`; bloqueantes impedem avançar. Máximo de 2 ciclos de correção; se não zerar, pare e reporte. Aprovação humana apenas em marco/PR, bloqueio ou ambiguidade.
6. Commit e PR: commite o slice revisado na branch do marco; ao concluir o marco, abra PR com resumo e evidências e pare. Nunca inicie o próximo marco sozinho.
7. Estado: atualize `PROGRESS.md` ao fechar cada slice revisado e antes de parar; reescreva a fotografia atual e mantenha só um resumo curto do concluído.

## Guardrails

- Escopo mínimo: leia só o necessário e altere só o que o slice e o critério de aceite exigem. Proibido refactor oportunista, feature extra, abstração preventiva, varredura ampla, exploração especulativa ou mudar arquivos fora do escopo.
- Nova dependência (crate, skill, ferramenta, serviço), mudança de arquitetura/contrato visível ou configuração fora do previsto exige aprovação prévia.
- Ambiguidade: sem efeito visível nem decisão estrutural, escolha a interpretação mínima e registre em “Hipóteses” no `PROGRESS.md`; com efeito visível ou decisão estrutural, pare e pergunte.
- Pensamento e relatório curtos: nada de brainstorm, alternativas ou raciocínio longo no relatório; informe apenas o que mudou, evidência de verificação, bloqueios e docs atualizados.
- Contexto: não releia documentos inteiros sem necessidade, não despeje saídas longas de ferramentas, não rode buscas/ferramentas especulativas.
- Um agente por vez; paralelismo só se planejado explicitamente e sem arquivos compartilhados.
- Falha: diagnostique antes de repetir comando; após 2 falhas do mesmo tipo, pare e reporte.
- Execução segura: durante desenvolvimento e testes, nunca suspenda a máquina real, não altere `hwclock`/`wakealarm`/permissões do SO nem config/estado reais do usuário. Use backend falso, relógio controlável e diretórios temporários. Comportamento dependente de hardware fica marcado como “não verificado em hardware” até smoke test manual do usuário.
- Proibido descartar alterações, fazer reset destrutivo, force push, push em `main`, merge ou apagar branch remota sem aprovação. `main` nunca é commitada pelo agente: crie branch a partir de `main` preservando o working tree atual; uma branch por marco; commits atômicos por slice revisado; push permitido só na branch criada; PR aberto ao fim do marco; merge e limpeza são do usuário.
- Baseline inicial (próximo trabalho): branch a partir do estado atual com a migração Rust, os artefatos do método, a skill restaurada e a correção mínima para compilar, revisada antes do PR.

## Gate de verificação

Por slice: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all-targets`. Antes do commit/PR, rodar também `cargo clippy --target x86_64-pc-windows-gnu --all-targets -- -D warnings` (instalar o target se faltar). Toda mudança de comportamento precisa de teste ou verificação executável registrada; TUI/CLI com testes de integração/snapshot quando possível; suspensão/despertar/som só com fakes em teste. CI deve rodar Linux + Windows e checar build aarch64 Linux. Sem evidência, o slice não fecha.

## Portabilidade Windows

- O ambiente local só executa Linux; ramos `#[cfg(windows)]` e diferenças de SO não são exercitados pelo gate local, então só falham no CI. Windows é alvo de validação obrigatório antes de considerar o slice/marco pronto, não apenas responsabilidade do CI após o push.
- Em mudança que toque SO, tempo, processos, IPC, arquivos, locks ou `cfg(...)`: revisar cada ramo específico de plataforma; manter a lógica no código comum e testável por fakes que rodam no host, deixando o wrapper de SO fino; rodar o clippy do target Windows; pedir ao `reviewer` que verifique explicitamente a portabilidade Windows.
- Testes não podem depender de comportamento Unix: resolução de `SystemTime` (o Windows trunca abaixo de 100 ns; validar aritmética com `Duration` puro ou deslocamentos de pelo menos 1 ms), herança de stdio/handles em processo filho, lock de arquivo, separadores de caminho ou sinais. Comportamento que só existe no Windows deve ter a parte neutra extraída e testada; o que não for reproduzível localmente fica registrado como pendente em `PROGRESS.md` e precisa passar no job Windows do CI.
- Após push/PR, confirmar o job Windows verde antes de encerrar o marco ou iniciar o próximo; check vermelho bloqueia. Se não houver como acompanhar o CI, registrar explicitamente a pendência em vez de declarar concluído só com o gate Linux e o cross-compile.
- Armadilhas já observadas: campos exclusivos do Windows sob `-D warnings`, herança de stdio/handles ao criar processo filho e resolução de 100 ns do relógio.

## Skills

- Use as skills instaladas em `.agents/skills` por gatilho:
  - planejar slice → `planning-and-task-breakdown`
  - mudança/commit → `git-workflow-and-versioning` (parte aplicável)
  - revisão → `code-review-and-quality`
  - bug/falha → `debugging-and-error-recovery`
  - TUI → `tui-design`
  - decisão/contrato/feature → `documentation-and-adrs`
  - token/entrada não confiável/instaladores → `security-and-hardening`
  - `brainstorming` só quando houver feature/design sem spec; não usar com `APP_CONTEXT.md` já definido.
- Se o pedido não indicar o gatilho e o MCP do ollaya estiver presente, use `ollaya-decisions` apenas para escolher a skill.
- Skills adaptadas localmente (`git-workflow-and-versioning`, `planning-and-task-breakdown`) estão marcadas no próprio arquivo e não devem ser sobrescritas por atualização automática; regras do projeto prevalecem.
- Instalar skill externa só quando uma tarefa concreta não for coberta pelas existentes, após pesquisar/avaliar, com aprovação prévia do usuário e registro em `skills-lock.json`. Restaurar skill já travada no lock não exige aprovação.
- Skills descrevem processo; não criam documentos além dos três permitidos.

## Estilo

- Por padrão, não escreva comentários descritivos em nenhum arquivo; exceção: Regex.
- Documentos registram o quê e o porquê, nunca o como, mantendo o mínimo de referências a código (`paths`, nomes de arquivos, funções, endpoints, valores de constante) em Markdown.
