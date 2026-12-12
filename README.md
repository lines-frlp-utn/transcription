# transcription

Graba el canal de voz General de Discord, transcribe la reunión en español y publica el texto en un canal.

El bot de Rust entra cuando hay alguien en General. Cuando sale la última persona, guarda un wav por hablante y un manifiesto `reunion-<unix>.json`. `transcribe_and_post.py` transcribe ese manifiesto con Whisper small y publica el texto. El contrato del producto está en `plan.md`.

## Configuración

El token no va en el repositorio. El bot lee `ENV_FILE` si existe, después `~/.config/transcription/discord.env`, y después `discord.env` en el directorio actual. El script lee `ENV_FILE` o, si no está, `~/.config/transcription/discord.env`. Una variable que ya venga en el entorno gana.

- `DISCORD_TOKEN`: token del bot.
- `DISCORD_GUILD_ID`: servidor. Lo usa el bot.
- `DISCORD_VOICE_CHANNEL_ID`: canal de voz General. Lo usa el bot.
- `DISCORD_TEXT_CHANNEL_ID`: canal donde se publica. Lo usa el script.
- `RECORDINGS_DIR`: carpeta de los wav y los manifiestos. El bot usa `recordings` si no está definida. El script usa `~/transcription/recordings`. Las dos partes tienen que mirar la misma carpeta.
- `POSTED_DIR`: marcas de lo ya publicado. El script usa `~/transcription/posted` si no está definida.

## Captura

El `Dockerfile` compila opus y el binario `transcription-bot`.

```bash
docker build -t transcription-bot .
docker run --env-file ~/.config/transcription/discord.env \
  -e RECORDINGS_DIR=/recordings \
  -v "$HOME/transcription/recordings:/recordings" \
  transcription-bot
```

En la máquina, con opus disponible para el linker:

```bash
cargo run --release
```

## Transcripción

Hace falta Python 3, `numpy` y `faster-whisper`, con CUDA. El modelo es Whisper small y el idioma va fijado en español.

```bash
python3 transcribe_and_post.py watch
python3 transcribe_and_post.py once recordings/reunion-1710000000.json
python3 transcribe_and_post.py send --text "hola"
```

`watch` publica cada manifiesto nuevo una sola vez.

## Commits

Los commits nuevos y el título del pull request siguen [Conventional Commits](https://www.conventionalcommits.org/):

```text
tipo(alcance): descripción
```

Tipos: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`. El asunto no lleva punto final. Si hay cuerpo, va separado por una línea en blanco.

El mismo workflow rechaza comentarios en `*.rs`, `*.py` y `Dockerfile`, docstrings incluidos. El shebang de un script puede quedar.

```bash
python3 scripts/no_comments.py
python3 scripts/conventional_commits.py
```

Sin variables de CI, el segundo comando revisa los commits que están por delante de `origin/main`.
