# music — Rust

Player de música para terminal, com busca YouTube/SoundCloud, biblioteca local, histórico, fila, downloads e sincronização opcional.

Projeto independente em `~/Projects/music-rust`. Não depende dos fontes ou do executável Go. A versão anterior e os registros da migração ficam em `~/Projects/music-go`.

## Compilar e instalar

Requer Rust estável 1.97 ou superior, Cargo, `mpv`, `yt-dlp` e FFmpeg (`ffmpeg` e `ffprobe`) no PATH. Validado com rustc/cargo 1.100.0 estável no Linux x86_64.

```sh
cd ~/Projects/music-rust
make install
music
music djavan oceano
```

`make install` compila em modo release com LTO e dependências fixadas no `Cargo.lock`, e instala um executável em `~/.local/bin/music`. Esse diretório deve estar no PATH. O app abre diretamente, sem executar Cargo ou Go. Para somente compilar: `make build`. Binário: `target/release/music`.

A instalação inicial guarda o executável Go em `~/.local/bin/music-go`. Para abrir a versão antiga, use esse caminho. Para restaurar o comando anterior:

```sh
install -m755 ~/.local/bin/music-go ~/.local/bin/music
```

Configuração e históricos continuam nos mesmos caminhos XDG da versão anterior. A instalação não altera esses dados. Evite executar as duas versões simultaneamente, pois compartilham os arquivos.

## Verificação

```sh
make test
RUSTUP_TOOLCHAIN=/usr make check
make build
python3 tests/pty_smoke.py
music --help
music --version
```

Neste computador, `RUSTUP_TOOLCHAIN=/usr` seleciona o Clippy do Rust estável instalado pelo sistema, evitando o shim de rustup sem esse componente. Em instalações normais por rustup, basta `make check`.

O teste PTY usa o binário release, ferramentas simuladas e HOME/XDG temporários. `MUSIC_TEST_BINARY=/caminho/music python3 tests/pty_smoke.py` permite verificar outro executável. Os testes de transição mantêm os casos gravados e as diferenças autorizadas da migração; os testes de duração usam `ffprobe` real. Serviços remotos e reprodução audível precisam de validação no ambiente real.

## Uso

- F1/F2/F3: YouTube, SoundCloud e biblioteca local.
- F4/F5/F6: histórico, fila e downloads; F8: ajuda completa.
- ↑/↓ selecionam; Enter abre/toca; ←/→ navegam por pastas; PgUp/PgDn mudam de página.
- Space com busca vazia pausa/retoma; Ctrl+P abre o player completo; Esc volta.
- Alt+↑/↓ ajusta volume; Alt+←/→ busca dez segundos.
- Ctrl+C encerra com limpeza do terminal e dos subprocessos.

A configuração de sincronização só é alterada por solicitação explícita: `music --sync-setup ORIGEM`.

## Estrutura

`src/` contém a interface Ratatui e o runtime. `crates/` contém os módulos de formatação, armazenamento, busca, player e sincronização. Todos os caminhos de dependência são internos ao projeto. `MIGRATION_RULES.md` preserva as decisões de comportamento da migração.
