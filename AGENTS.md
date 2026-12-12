# Agentes

Este repo graba una llamada de Discord, la transcribe en español y publica el texto. `plan.md` es el contrato del producto. Si un pendiente de ese archivo sigue vacío, pará y preguntale a Mateo. El token del bot queda en el entorno, normalmente `~/.config/transcription/discord.env`. No lo copies al repo.

## Piezas

- `src/main.rs` entra al canal de voz General cuando hay alguien, graba, y al vaciarse el canal guarda un wav por hablante y un manifiesto `reunion-<unix>.json`.
- `transcribe_and_post.py` mira esos manifiestos, corre Whisper small en español y publica en el canal de texto.
- Las dos partes tienen que usar el mismo `RECORDINGS_DIR`. El bot cae en `recordings`. El script cae en `~/transcription/recordings`.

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

El vaciado de General escribe el manifiesto que lee el script.
```

## Límites del producto

Un vaciado de General es una corrida: guardar, transcribir, descargar Whisper, limpiar, publicar. Un modelo a la vez, dentro de 8 GB. Whisper small con el idioma fijado en español. La pasada de limpieza edita y extrae. La publicación en el canal dedicado es el resultado.
