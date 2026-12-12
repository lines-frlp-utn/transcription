# Agentes

Este repo graba una llamada de Discord, la transcribe en español y publica el texto. El token del bot queda en el entorno, normalmente `~/.config/transcription/discord.env`. No lo copies al repo.

## Piezas

- `src/main.rs` entra al canal de voz General cuando hay alguien, graba, y al vaciarse el canal guarda un wav por hablante y un manifiesto `reunion-<unix>.json`.
- `transcribe` mira esos manifiestos, corre Whisper large-v3-turbo en español y publica en el canal de texto. Cada hablante se corta en tramos de hasta cinco minutos, en un proceso hijo (`transcribe tramo`). Si `TURNERO_URL` está definida, pide un turno antes de cada tramo y lo devuelve al terminar.
- Las dos partes leen el mismo `RECORDINGS_DIR`. Sin esa variable, las dos usan `~/transcription/recordings`.
- `src/lib.rs` tiene lo que comparten: el manifiesto tipado, la configuración, la captura a disco, la política de reintentos y la retención. La lógica que se pueda testear sin Discord va ahí, con sus tests.

## Verificación

Antes de abrir un PR, corré lo mismo que el CI:

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --no-default-features --features transcribe -- -D warnings
cargo test --locked
cargo test --locked --no-default-features --features transcribe
python3 scripts/no_comments.py --self-test && python3 scripts/no_comments.py
```

## Código

El código va sin comentarios. El CI corre `python3 scripts/no_comments.py` sobre `*.rs`, `*.py` y `Dockerfile`.

Eso incluye `//`, `/* */`, `#` y docstrings. Un shebang en la primera línea de un script puede quedar. Los atributos de Rust (`#[tokio::main]`) pueden quedar.

## Commits y pull requests

Cada commit y el título del pull request usan Conventional Commits. El CI corre `python3 scripts/conventional_commits.py`.

```text
tipo(alcance): descripción
```

Tipos: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`. El alcance, si va, es minúscula. El asunto no termina en punto y entra en 100 caracteres. Si hay cuerpo, una línea en blanco lo separa del asunto.

```text
feat(bot): guarda un wav por hablante

El vaciado de General escribe el manifiesto que lee transcribe.
```

## Límites del producto

Un vaciado de General es una corrida: guardar, descargar Whisper si falta, transcribir, publicar. Un modelo a la vez, dentro de 8 GB. Whisper large-v3-turbo con el idioma fijado en español. La publicación en el canal dedicado es el resultado.
