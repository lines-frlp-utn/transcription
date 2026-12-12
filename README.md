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
