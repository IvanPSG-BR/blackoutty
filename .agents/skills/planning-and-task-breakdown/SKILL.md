---
name: planning-and-task-breakdown
description: Breaks work into ordered tasks. Use when you have a spec or clear requirements and need to break work into implementable tasks. Use when a task feels too large to start, when you need to estimate scope, or when parallel work is possible.
---

# Planning and Task Breakdown

## Adaptação local do blackoutty

Esta cópia foi adaptada ao projeto; em conflito, valem `AGENTS.md` e `.agents/docs/APP_CONTEXT.md`.

- Não crie `tasks/plan.md` nem `tasks/todo.md`. O roadmap, o próximo slice e o estado ficam apenas em `.agents/docs/PROGRESS.md`.
- O usuário aprova o roadmap inicial uma única vez; slices seguintes não pedem aprovação individual. Pare apenas em ambiguidade com efeito visível, bloqueio, decisão estrutural ou limite do modelo.
- Planeje slices verticais pequenos (alvo até ~300 linhas alteradas), com objetivo único, critério de aceite e verificação.
- Documentos seguem o quê/porquê com mínimo de referências a código; evite listar caminhos de arquivos no planejamento salvo se indispensável.
- Checkpoints ficam registrados no `PROGRESS.md` e no PR; não há gate humano entre slices.

## Overview

Decompose work into small, verifiable tasks with explicit acceptance criteria. Good task breakdown is the difference between an agent that completes work reliably and one that produces a tangled mess. Every task should be small enough to implement, test, and verify in a single focused session.

## When to Use

- You have a spec and need to break it into implementable units
- A task feels too large or vague to start
- Work needs to be parallelized across multiple agents or sessions
- You need to communicate scope to a human
- The implementation order isn't obvious

**When NOT to use:** Single-file changes with obvious scope, or when the spec already contains well-defined tasks.

## The Planning Process

### Step 1: Enter Plan Mode

Before writing any code, operate in read-only mode:

- Read the spec and relevant codebase sections
- Identify existing patterns and conventions
- Map dependencies between components
- Note risks and unknowns

**Do NOT write code during planning.** O resultado vai para o roadmap e o próximo slice em `.agents/docs/PROGRESS.md`, não para implementação.

### Step 2: Identify the Dependency Graph

Map what depends on what:

```
Database schema
    │
    ├── API models/types
    │       │
    │       ├── API endpoints
    │       │       │
    │       │       └── Frontend API client
    │       │               │
    │       │               └── UI components
    │       │
    │       └── Validation logic
    │
    └── Seed data / migrations
```

Implementation order follows the dependency graph bottom-up: build foundations first.

### Step 3: Slice Vertically

Instead of building all the database, then all the API, then all the UI — build one complete feature path at a time:

**Bad (horizontal slicing):**
```
Task 1: Build entire database schema
Task 2: Build all API endpoints
Task 3: Build all UI components
Task 4: Connect everything
```

**Good (vertical slicing):**
```
Task 1: User can create an account (schema + API + UI for registration)
Task 2: User can log in (auth schema + API + UI for login)
Task 3: User can create a task (task schema + API + UI for creation)
Task 4: User can view task list (query + API + UI for list view)
```

Each vertical slice delivers working, testable functionality.

### Step 4: Write Tasks

Cada task/slice segue esta estrutura condensada em `.agents/docs/PROGRESS.md`:

```markdown
## Slice [N]: [Título curto]

**Objetivo:** Um parágrafo explicando o que este slice entrega.

**Critério de aceite:**
- [ ] [Condição específica e verificável]
- [ ] [Condição específica e verificável]

**Verificação:**
- [ ] Testes: [comando focado do projeto]
- [ ] Build: [comando do projeto]
- [ ] Checagem comportamental: [o que observar]

**Dependências:** [Slices anteriores ou "Nenhuma"]

**Escopo provável:** [Áreas afetadas, sem listar caminhos salvo se indispensável]

**Tamanho estimado:** [Pequeno | Médio | Grande]
```

### Step 5: Order and Checkpoint

Arrange tasks so that:

1. Dependencies are satisfied (build foundation first)
2. Each task leaves the system in a working state
3. Verification checkpoints occur after every 2-3 tasks
4. High-risk tasks are early (fail fast)

Registre checkpoints no `PROGRESS.md` e no PR:

```markdown
## Checkpoint: Após os slices 1-3
- [ ] Todos os testes passam
- [ ] Aplicação compila sem erros
- [ ] Fluxo principal funciona ponta a ponta
- [ ] `PROGRESS.md` atualizado; humano só aprova marco/PR, bloqueio ou ambiguidade
```

## Task Sizing Guidelines

| Size | Files | Scope | Example |
|------|-------|-------|---------|
| **XS** | 1 | Single function or config change | Add a validation rule |
| **S** | 1-2 | One component or endpoint | Add a new API endpoint |
| **M** | 3-5 | One feature slice | User registration flow |
| **L** | 5-8 | Multi-component feature | Search with filtering and pagination |
| **XL** | 8+ | **Too large — break it down further** | — |

If a task is L or larger, it should be broken into smaller tasks. An agent performs best on S and M tasks.

**When to break a task down further:**
- It would take more than one focused session (roughly 2+ hours of agent work)
- You cannot describe the acceptance criteria in 3 or fewer bullet points
- It touches two or more independent subsystems (e.g., auth and billing)
- You find yourself writing "and" in the task title (a sign it is two tasks)

## Output Files

- **Único destino:** `.agents/docs/PROGRESS.md`.
- **Plan document + task list:** roadmap aprovado, próximo slice e histórico curto ficam em `PROGRESS.md`; não crie `tasks/` nem outro documento.
- **Nunca sobrescreva** o roadmap aprovado ou trabalho em andamento sem necessidade; para replanejar, atualize o slice atual em `PROGRESS.md` e registre desvios.
- **External tracker:** não usar neste projeto.

## Template do roadmap (condensado em `PROGRESS.md`)

```markdown
# Implementation Plan: [Feature/Project Name]

## Overview
[One paragraph summary of what we're building]

## Architecture Decisions
- [Key decision 1 and rationale]
- [Key decision 2 and rationale]

## Task List

### Phase 1: Foundation
- [ ] Task 1: ...
- [ ] Task 2: ...

### Checkpoint: Foundation
- [ ] Tests pass, builds clean

### Phase 2: Core Features
- [ ] Task 3: ...
- [ ] Task 4: ...

### Checkpoint: Core Features
- [ ] End-to-end flow works

### Phase 3: Polish
- [ ] Task 5: ...
- [ ] Task 6: ...

### Checkpoint: Complete
- [ ] All acceptance criteria met
- [ ] Ready for review

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| [Risk] | [High/Med/Low] | [Strategy] |

## Open Questions
- [Question needing human input]
```

O conteúdo acima vai condensado em `PROGRESS.md`; não crie outro arquivo.

## Parallelization Opportunities

Neste projeto, um agente por vez. Só paralelize se planejado explicitamente, sem arquivos compartilhados e com escopo independente.

When multiple agents or sessions are available:

- **Safe to parallelize:** Independent feature slices, tests for already-implemented features, documentation
- **Must be sequential:** Database migrations, shared state changes, dependency chains
- **Needs coordination:** Features that share an API contract (define the contract first, then parallelize)

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "I'll figure it out as I go" | That's how you end up with a tangled mess and rework. 10 minutes of planning saves hours. |
| "The tasks are obvious" | Write them down anyway. Explicit tasks surface hidden dependencies and forgotten edge cases. |
| "Planning is overhead" | Planning is the task. Implementation without a plan is just typing. |
| "I can hold it all in my head" | Context windows are finite. Written plans survive session boundaries and compaction. |
| "O `PROGRESS.md` está velho, vou substituir tudo" | O roadmap aprovado e o slice em andamento são estado vivo. Atualize só o necessário e registre desvios. |

## Red Flags

- Starting implementation without a written task list
- Overwriting `PROGRESS.md` with a different roadmap or discarding in-progress work without asking
- Creating `tasks/plan.md`, `tasks/todo.md` or any extra development document
- Tasks that say "implement the feature" without acceptance criteria
- No verification steps in the plan
- All tasks are XL-sized
- No checkpoints between tasks
- Dependency order isn't considered

## Verification

Before starting implementation, confirm:

- [ ] Every task has acceptance criteria
- [ ] Every task has a verification step
- [ ] Task dependencies are identified and ordered correctly
- [ ] Tasks are recorded in `.agents/docs/PROGRESS.md`
- [ ] No pre-existing approved roadmap or in-progress work was overwritten without explicit user confirmation
- [ ] No slice exceeds ~300 changed lines
- [ ] Checkpoints exist between major phases
- [ ] The user approved the initial roadmap (slices seguintes não exigem aprovação individual)

## See Also

Acceptance criteria are per-task and answer "did we build the right thing?". They sit on top of the project-wide Definition of Done, the standing bar every task clears before it counts as done. See `../_references/definition-of-done.md`.
