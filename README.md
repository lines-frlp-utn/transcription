# transcription

Graba el canal de voz General de Discord, transcribe la reunión en español y publica el texto en un canal.

## Sistema

```text
      Alguien entra a General
                 |
                 v
+----------------------------------+
| transcription-bot                |
| graba mientras quede alguien     |
| al vaciarse, un wav por hablante |
| y reunion-<unix>.json            |
+----------------------------------+
                 |
                 | RECORDINGS_DIR
                 v
+----------------------------------+
| transcribe                       |
| Whisper small, en español        |
| suelta el modelo                 |
+----------------------------------+
                 |
                 v
+----------------------------------+
| canal de texto                   |
| una sola vez                     |
+----------------------------------+
```

`transcription-bot` y `transcribe` son dos procesos. El manifiesto en `RECORDINGS_DIR` es el único paso entre los dos.

## Configuración

El token no va en el repositorio. El bot lee `ENV_FILE` si existe, después `~/.config/transcription/discord.env`, y después `discord.env` en el directorio actual. `transcribe` lee `ENV_FILE` o, si no está, `~/.config/transcription/discord.env`. Una variable que ya venga en el entorno gana.

- `DISCORD_TOKEN`: token del bot.
- `DISCORD_GUILD_ID`: servidor. Lo usa el bot.
- `DISCORD_VOICE_CHANNEL_ID`: canal de voz General. Lo usa el bot.
- `DISCORD_TEXT_CHANNEL_ID`: canal donde se publica. Lo usa `transcribe`.
- `RECORDINGS_DIR`: carpeta de los wav y los manifiestos. El bot usa `recordings` si no está definida. `transcribe` usa `~/transcription/recordings`. Las dos partes tienen que mirar la misma carpeta.
- `POSTED_DIR`: marcas de lo ya publicado. `transcribe` usa `~/transcription/posted` si no está definida.
- `WHISPER_MODEL` y `WHISPER_VAD_MODEL`: rutas de los pesos. Si no están, `transcribe` descarga Whisper small y el VAD a `~/.cache/transcription`.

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

`transcribe` es otro binario del mismo repo. Hace falta un compilador de C++ y CMake, porque enlaza whisper.cpp. En la máquina con GPU se compila con CUDA. El modelo es Whisper small y el idioma va fijado en español. Cada reunión carga el modelo y lo suelta antes de publicar.

```bash
cargo build --release --bin transcribe --no-default-features --features cuda
./target/release/transcribe watch
./target/release/transcribe once recordings/reunion-1710000000.json
./target/release/transcribe send --text "hola"
```

Sin CUDA, el mismo comando con `--features transcribe` corre en CPU. `watch` publica cada manifiesto nuevo una sola vez.
