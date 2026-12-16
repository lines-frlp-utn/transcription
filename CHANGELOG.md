# Cambios

El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/) y las versiones siguen [SemVer](https://semver.org/lang/es/). Cada tag `vX.Y.Z` publica las imágenes y usa la sección de esa versión como notas de la release.

## [Unreleased]

### Agregado

- `transcribe` pide un turno a un turnero externo con `TURNERO_URL` antes de cada tramo y lo devuelve al terminar. Sin esa variable transcribe igual.
- `transcribe` corta cada hablante en tramos de hasta cinco minutos, en los silencios de la reunión, y transcribe cada tramo en un proceso hijo (`transcribe tramo`), así la VRAM queda libre al terminar.
- El bot avisa en el chat del canal de voz que está grabando.
- `watch` borra el audio y la transcripción local de las reuniones publicadas después de `RETENTION_DAYS` días (30 por defecto). Las fallidas y las grabaciones cortadas se conservan.
- `compose.yml` levanta el bot y `transcribe` con un volumen compartido. La imagen `transcribe` tiene `HEALTHCHECK`.
- El CI compila, corre clippy, tests, cargo-deny y construye las dos imágenes.

### Cambiado

- `transcribe` publica siempre la minuta como adjunto `minuta-AAAA-MM-DD-HHMM.md`, con la hora de Argentina, en lugar de texto en el canal.
- `transcribe` usa Whisper large-v3-turbo en lugar de small. El modelo pesa 1,6 GB y se baja la primera vez.
- El bot escribe cada hablante a disco mientras graba, en lugar de guardar toda la reunión en memoria.
- Una sola tarea sigue el estado del canal. Una salida y una entrada rápidas ya no pueden dejar al bot afuera con gente adentro.
- El bot guarda la grabación en curso al recibir SIGTERM y vuelve a entrar si se corta la conexión de voz.
- Los dos binarios comparten el manifiesto tipado, la carga de configuración y el default de `RECORDINGS_DIR` (`~/transcription/recordings`).
- `transcribe` respeta los 429 de Discord, reintenta errores de red y 5xx con backoff, y reintenta cada reunión hasta cinco veces antes de marcarla como fallida y avisar en el canal.
- Los mensajes llevan nonce para que un reintento no publique dos veces.
- Los modelos se bajan de una revisión fija y se verifica su sha256, también el de la copia en caché. El tarball de opus también.
- Los logs usan `tracing` y no incluyen el texto de la reunión.
- Las imágenes corren sin root y las actions están fijadas por SHA.

### Corregido

- Las imágenes `bot` y `transcribe` no se armaban: la base no trae certificados y `apt` baja por HTTPS. Ahora los toma de la etapa de compilación.
- `cargo build` en un clon limpio fallaba porque compilaba `transcribe` sin su feature.

## [0.1.0]

- Primera versión: grabación de General, transcripción con Whisper small en español y publicación en el canal de texto.
