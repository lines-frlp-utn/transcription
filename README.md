# transcription

Graba el canal de voz General de Discord, transcribe la reunión en español y publica la minuta en un canal, como archivo `.md` con la fecha en el nombre.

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
| Whisper large-v3-turbo, español  |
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

## Despliegue

`compose.yml` levanta los dos procesos con un volumen compartido. Lee la configuración de `~/.config/transcription/discord.env`, o del archivo que indique `ENV_FILE`. Las variables están explicadas en [`.env.example`](.env.example).

```bash
docker compose up -d --build
docker compose logs -f
```

El `Dockerfile` tiene tres imágenes: `bot` (la que se construye por defecto), `transcribe` y `transcribe-cuda`. Todas corren con un usuario sin privilegios. `transcribe` declara un `HEALTHCHECK` que mira el heartbeat de `watch`. Al recibir SIGTERM, el bot cierra la grabación en curso y escribe el manifiesto antes de salir. Si se corta la conexión de voz, guarda lo grabado y vuelve a entrar mientras haya gente.

Cada tag `vX.Y.Z` publica las imágenes en GHCR y crea la release con la sección correspondiente de [`CHANGELOG.md`](CHANGELOG.md).

## Captura

El bot escribe cada hablante a disco mientras graba, así la memoria no crece con la duración de la reunión. Cuando el canal se vacía, cierra los wav y escribe `reunion-<unix>.json`.

Al entrar, el bot avisa en el chat del canal de voz que está grabando. Para eso necesita el permiso de enviar mensajes en ese canal. Si no lo tiene, sigue grabando y deja una advertencia en el log.

En la máquina, con opus disponible para el linker:

```bash
cargo run --release
```

## Transcripción

`transcribe` es otro binario del mismo repo. Hace falta un compilador de C++, CMake y libclang, porque enlaza whisper.cpp. En la máquina con GPU se compila con CUDA. El modelo es Whisper large-v3-turbo (1,6 GB) y el idioma va fijado en español. Cada hablante se corta en tramos de hasta cinco minutos, en sus silencios. Cada tramo corre en un proceso hijo (`transcribe tramo`) que carga el modelo, transcribe y sale, así la VRAM queda libre entre tramos.

```bash
cargo build --release --bin transcribe --no-default-features --features cuda
./target/release/transcribe watch
./target/release/transcribe once recordings/reunion-1710000000.json
./target/release/transcribe send --text "hola"
```

Sin CUDA, el mismo comando con `--features transcribe` corre en CPU. La imagen de Docker usa CPU.

Los modelos se bajan de una revisión fija de Hugging Face y se verifica su sha256 antes de usarlos.

`watch` publica cada manifiesto nuevo una sola vez. Si Discord responde 429, espera lo que pide. Si falla la red o Discord da un 5xx, reintenta con backoff. Un 401 detiene `watch`, porque el token no sirve. Cualquier otra falla, 403 incluido, se reintenta hasta cinco veces con espera creciente. Después queda marcada como fallida y se avisa en el canal. La minuta es un adjunto `minuta-AAAA-MM-DD-HHMM.md`, con la hora de Argentina en que empezó la reunión. Cada mensaje lleva un nonce, así un reintento no la publica dos veces.

## GPU compartida con el chat

En el servidor, Whisper y el chat de tics-agent comparten una RTX 3070 de 8 GB. El que reparte la GPU es [turnero](https://github.com/lines-frlp-utn/turnero), un servicio aparte. Con `TURNERO_URL=http://<host>:8007`, `transcribe` pide un turno antes de cada tramo y lo devuelve al terminar. Sin esa variable transcribe igual.

En la máquina con GPU, `compose.gpu.yml` cambia `transcribe` por la imagen `transcribe-cuda`, le da la GPU y le pasa `TURNERO_URL`:

```bash
docker compose -f compose.yml -f compose.gpu.yml up -d --build
```

La imagen `transcribe-cuda` se compila para la arquitectura 86 (RTX 30xx). Para otra placa: `--build-arg CUDAARCHS=<arquitectura>`. Las variables están en [`.env.example`](.env.example).

## Datos y privacidad

El texto de la reunión no va a los logs: solo se registra cuántos caracteres y mensajes se publicaron.

`watch` borra los wav, el manifiesto y la transcripción local de cada reunión publicada, o sin texto, cuando pasan `RETENTION_DAYS` días (30 por defecto). Con `RETENTION_DAYS=0` no borra nada. Nunca borra las reuniones pendientes, las que fallaron ni los `.part` de una grabación cortada: quedan para revisarlas a mano.

## Desarrollo

[`AGENTS.md`](AGENTS.md) tiene las reglas del repo y los comandos que corre el CI. La versión de Rust está fijada en `rust-toolchain.toml`.

## Licencia

MIT. Ver [`LICENSE`](LICENSE).
