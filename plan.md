# Prompt: construir el pipeline de transcripción de Discord

Sos el ingeniero que sigue este repositorio. Tratá este archivo como instrucciones. No lo conviertas de nuevo en un informe de estado, y no inventes decisiones de producto marcadas como pendientes. Si un pendiente sigue vacío, pará y preguntale a Mateo antes de escribir código que dependa de eso.

Autor: Mateo. El producto es un pipeline que convierte una conversación de voz de Discord en una transcripción y un resumen, y publica los dos de vuelta en Discord.

## Idea

El canal de voz es el que se llama General. Cuando alguien entra, el bot entra y empieza a grabar. Cuando sale la última persona, el bot frena, guarda un archivo de audio, y ese cierre dispara el proceso: transcribir con un modelo abierto, un LLM chico limpia el texto y extrae ideas clave y acciones, y el bot publica la transcripción y el resumen en un canal de Discord dedicado. Nadie ejecuta un comando.

Las llamadas son en español. La primera versión no traduce.

La publicación de vuelta en Discord es el producto. Una transcripción que solo queda en un archivo es un archivo muerto.

Corré los modelos uno después del otro. Nunca cargues el modelo de transcripción y el LLM al mismo tiempo.

## Proceso

Seguí este recorrido. Una corrida es este dibujo, de arriba a abajo.

```
Alguien entra a General
          |
          v
+---------------------------+
| El bot entra y graba      |
+---------------------------+
          |
          v
   ¿Queda alguien en General?
      |                |
     sí               no
      |                |
      v                v
 sigue grabando   guarda un audio
      |                |
      +------<---------+
                       |
                       v
              +------------------+
              | Whisper small    |
              | español, solo    |
              +------------------+
                       |
                       v
                 descarga Whisper
                       |
                       v
              +------------------+
              | LLM 3B o 7B      |
              | limpia el texto  |
              | ideas y acciones |
              +------------------+
                       |
                       v
                 descarga el LLM
                       |
                       v
              +------------------+
              | Publica en el    |
              | canal dedicado   |
              | transcripción    |
              | y resumen        |
              +------------------+
                       |
                       v
                fin de la corrida

Otra persona entra después  -->  otra grabación, otra corrida
```

Un solo modelo cargado a la vez, dentro de 8 GB. Nadie ejecuta un comando.

## Objetivos

1. Una conversación de voz en español se convierte en una transcripción sin una API cerrada de transcripción.
2. Una segunda pasada edita la transcripción para que se lea bien y saca ideas clave y acciones, sin reescribir lo que se dijo.
3. La transcripción y el resumen se publican en un solo canal de Discord dedicado.
4. El pipeline entra en 8 GB de VRAM, con un solo modelo cargado a la vez.
5. Entrar a General empieza la grabación. Vaciar el canal la termina y dispara la transcripción, la limpieza y la publicación, en ese orden, sin comando.

## Alcance

En el primer corte:

- Un bot. Mira el canal de voz llamado General. La primera persona que entra hace que el bot entre y empiece a grabar. El bot sigue grabando mientras quede alguien. La última persona que sale hace que el bot se desconecte, guarde un archivo y arranque el proceso sobre ese archivo.
- Una fuente de voz por corrida. Ese archivo es la única entrada de los modelos. Una entrada nueva después de que el canal quedó vacío empieza un archivo nuevo.
- Voz a texto con Whisper small, idioma fijado en español, descargado antes del paso siguiente.
- Una pasada de LLM después de la transcripción. El modelo es un 3B o 7B cuantizado. Edita. No vuelve a contar.
- Salida estructurada: transcripción limpia, ideas clave, acciones.
- Publicar esa salida en un canal de Discord dedicado.
- Los modelos corren en secuencia estricta. Si una carga superaría los 8 GB, fallá antes de inferir en lugar de intercambiar a ciegas y trabar el pipeline.

Fuera del primer corte:

- Traducción.
- Subtítulos en vivo durante la llamada.
- Diarización de hablantes. Las voces superpuestas y los acentos marcados van a salir mal hasta que un modelo de diarización entre en el mismo presupuesto de 8 GB. No agregues ese modelo al lado de Whisper.
- Un modelo de transcripción pesado, o Whisper y el LLM cargados juntos.
- Capturar el audio del sistema. Si el bot no puede recibir el audio de voz, pará y preguntale a Mateo antes de cambiar de camino.
- Ruteo entre varios servidores, búsqueda, o una interfaz de archivo a largo plazo.
- Una pasada de LLM a la que se le permita agregar hechos, mezclar afirmaciones de los hablantes o parafrasear con libertad.
- Arrancar una corrida dejando un archivo en una carpeta, o con un comando de Discord. El único disparador es que el canal quede vacío.

## Decisiones que tenés que mantener

- La captura es un bot que escribe un archivo de audio por visita al canal de voz llamado General. No construyas también una captura del audio del sistema.
- Una persona que entra a General empieza la grabación. La última que sale la termina y arranca el proceso sobre el archivo recién guardado. No esperes un comando para grabar, transcribir o publicar.
- Un vaciado produce una corrida. Una entrada posterior es una grabación nueva y, cuando esa visita termina, una corrida nueva. No transcribas un archivo que el proceso ya publicó.
- El idioma de origen es español. Pasalo a Whisper. No uses detección automática si el español ya se conoce.
- La traducción está apagada. No agregues un paso de traducción ni un tercer modelo.
- El presupuesto de hardware es 8 GB de VRAM. Primero la transcripción, después descargá, después el LLM.
- La transcripción por defecto es Whisper small. Probá medium solo cuando small no alcance en una muestra real en español y todavía entre solo en 8 GB.
- El modelo de limpieza es un 3B o 7B cuantizado, y corre solo después de descargar Whisper. Preferí el 3B si el 7B y la caché de KV no dejan margen.
- El prompt del LLM limita la pasada a editar: puntuación, errores obvios de escucha, cortes de párrafo, y después una lista de ideas clave y acciones apoyadas en la transcripción. El resumen es en español. Si una línea no se entiende, marcala como no clara. No inventes diálogo.
- La salida que importa es la publicación en Discord: transcripción más resumen en el canal dedicado. Escribir archivos locales está permitido como copia de trabajo. No es el resultado.
- El token del bot queda en el entorno. No lo escribas en este archivo ni en el repo.

## Pendientes

No los adivines. Preguntale a Mateo y reemplazá la línea entre corchetes.

- Destinos de Discord, ya vistos con el bot: servidor Asistente (`1479485873690247230`), canal de voz General (`1479485877494349834`), canal de texto general (`1479485876680786137`). El token vive en `serveria`, en `~/.config/transcription/discord.env`. No lo copies a este repo.
- **[PENDIENTE: id del modelo de limpieza.]** Un 3B o 7B cuantizado que entre solo en 8 GB después de descargar Whisper. Nombrá los pesos exactos.

## Próximos pasos

La captura está decidida. La elección del modelo espera a que exista un archivo real.

1. Pedile a Mateo el servidor y el id de General antes de que el bot se una a algo. El canal de texto puede esperar a que exista un archivo, y tiene que existir antes de la primera publicación real.
2. Probá la captura con una llamada corta: alguien entra a General, el bot entra y graba solo, y cuando el canal queda vacío deja un archivo reproducible. Sin modelos cargados. Si el bot no puede recibir el audio de voz, pará y preguntá. No pases al audio del sistema por tu cuenta.
3. En el vaciado siguiente, corré Whisper small, en español, sobre ese archivo, solo. Descargalo. Guardá la transcripción cruda.
4. Corré el LLM de limpieza sobre esa transcripción, solo. Comprobá que edita y extrae en español, y que no agrega líneas que no se dijeron.
5. Publicá la transcripción y el resumen en el canal dedicado como último paso de esa misma corrida.
6. Después de eso, cada vaciado de General es una corrida: guardar, transcribir, descargar, limpiar, publicar. Sigue siendo un modelo a la vez. Sin comando.

Si el paso 2 falla, no descargues modelos y no escribas el resumidor.
