# blackoutty

[![MIT License](https://img.shields.io/badge/license-MIT-green)](./LICENSE)

## Sobre

**blackoutty** é um timer Pomodoro de terminal cujo diferencial é a **pausa forçada**: ao terminar uma sessão de trabalho, suspende o sistema com um alarme de despertar programado para o fim da pausa. O usuário se levanta de verdade, a máquina só volta no horário e o aplicativo avisa quando a pausa terminou, esperando um novo início explícito.

Existe para impor pausas reais a quem não consegue parar sozinho e para caber no fluxo de quem trabalha no terminal — em primeiro plano, em segundo plano/bandeja e por automação via CLI —, com integração opcional com o Super Productivity. A reescrita em Rust busca portabilidade entre sistemas, leveza e instalação/configuração sem atrito. Como side-project, o programa é mantido deliberadamente simples, com pouca manutenção e baixa carga cognitiva.

## Desenvolvimento

Requer toolchain Rust estável. Para executar a TUI localmente:

```sh
cargo run
```

Verificações do projeto:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

---

## Licença

MIT © 2026 — [LICENSE](./LICENSE)
