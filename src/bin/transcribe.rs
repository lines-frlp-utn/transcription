use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::blocking::{Client, RequestBuilder};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tracing::{error, info, warn};
use transcription::config::{self, ConfigError, Process, Source};
use transcription::discord::{self, MESSAGE_LIMIT};
use transcription::manifest::{self, Manifest, Outcome};
use transcription::minuta;
use transcription::retention;
use transcription::retry;
use transcription::transcript::{self, Line, TRAMO_MAXIMO};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadParams,
};

const API: &str = "https://discord.com/api/v10";
const USER_AGENT: &str = concat!(
    "DiscordBot (https://github.com/lines-frlp-utn/transcription, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);
const POLL: Duration = Duration::from_secs(2);
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);
const HEARTBEAT: &str = ".heartbeat";
const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);
const MARGEN_DEL_TURNO: Duration = Duration::from_secs(10);
const TRAMO_SONDEO: Duration = Duration::from_millis(50);
const DEVOLUCION_PLAZO: Duration = Duration::from_secs(10);
const MUESTRAS_POR_SEGUNDO: u32 = 16_000;

struct Model {
    label: &'static str,
    env: &'static str,
    file: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const WHISPER: Model = Model {
    label: "whisper large-v3-turbo",
    env: "WHISPER_MODEL",
    file: "ggml-large-v3-turbo.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
    size: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
};

const VAD: Model = Model {
    label: "vad",
    env: "WHISPER_VAD_MODEL",
    file: "ggml-silero-v6.2.0.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin",
    size: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};

#[derive(Debug)]
enum Fail {
    Discord { code: u16, detail: String },
    Message(String),
}

impl From<io::Error> for Fail {
    fn from(err: io::Error) -> Self {
        Fail::Message(err.to_string())
    }
}

impl From<ConfigError> for Fail {
    fn from(err: ConfigError) -> Self {
        Fail::Message(err.to_string())
    }
}

impl Fail {
    fn is_fatal(&self) -> bool {
        matches!(self, Fail::Discord { code, .. } if retry::is_fatal(*code))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Watch,
    Once(PathBuf),
    Tramo(PathBuf),
    Send { mark: String, text: Option<String> },
}

fn parse_command(args: impl IntoIterator<Item = String>) -> Option<Command> {
    let mut args = args.into_iter();
    let command = match args.next()?.as_str() {
        "watch" => Command::Watch,
        "once" => Command::Once(PathBuf::from(args.next()?)),
        "tramo" => Command::Tramo(PathBuf::from(args.next()?)),
        "send" => {
            let mut mark = String::new();
            let mut text = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--mark" => mark = args.next()?,
                    "--text" => text = Some(args.next()?).filter(|text| !text.is_empty()),
                    _ => return None,
                }
            }
            return Some(Command::Send { mark, text });
        }
        _ => return None,
    };
    args.next().is_none().then_some(command)
}

fn main() -> ExitCode {
    config::load_env_files();
    let Some(command) = parse_command(env::args().skip(1)) else {
        eprintln!(
            "uso: transcribe watch | once <manifiesto> | tramo <wav16k> | send [--mark NOMBRE] [--text TEXTO]"
        );
        return ExitCode::from(2);
    };
    if matches!(command, Command::Tramo(_)) {
        transcription::init_logging_to_stderr();
    } else {
        transcription::init_logging();
    }
    let result = match command {
        Command::Watch => watch(),
        Command::Once(path) => once(&path),
        Command::Tramo(path) => transcribe_tramo(&path),
        Command::Send { mark, text } => {
            let text = match text {
                Some(text) => text,
                None => io::read_to_string(io::stdin()).unwrap_or_default(),
            };
            send(&mark, &text)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            error!("{}", describe(&err));
            ExitCode::FAILURE
        }
    }
}

fn describe(err: &Fail) -> String {
    let raw = match err {
        Fail::Discord { code, detail } => format!("Discord respondió {code}: {detail}"),
        Fail::Message(text) => text.clone(),
    };
    discord::redact(&raw, &env::var("DISCORD_TOKEN").unwrap_or_default())
}

struct Dirs {
    recordings: PathBuf,
    posted: PathBuf,
}

impl Dirs {
    fn from_env() -> Result<Self, Fail> {
        let posted = config::posted_dir(&Process)?;
        fs::create_dir_all(&posted)?;
        Ok(Self {
            recordings: config::recordings_dir(&Process)?,
            posted,
        })
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.posted.join(format!("{name}.posted"))
    }

    fn settled(&self, name: &str) -> bool {
        fs::read_to_string(self.marker(name)).is_ok_and(|body| Outcome::settles(&body))
    }

    fn mark(&self, name: &str, outcome: &Outcome) -> Result<(), Fail> {
        fs::write(self.marker(name), outcome.body())?;
        Ok(())
    }
}

struct Pending {
    failures: u32,
    next_try: Instant,
}

fn watch() -> Result<(), Fail> {
    let dirs = Dirs::from_env()?;
    let keep_days = config::retention_days(&Process)?;
    let discord = Discord::from_env()?;
    info!(
        grabaciones = %dirs.recordings.display(),
        retencion_dias = keep_days.unwrap_or(0),
        "mirando"
    );
    let heartbeat = dirs.posted.join(HEARTBEAT);
    thread::spawn(move || loop {
        if let Err(err) = fs::write(&heartbeat, format!("{}\n", unix_secs())) {
            warn!("no pude escribir el heartbeat: {err}");
        }
        thread::sleep(HEARTBEAT_EVERY);
    });
    let mut pending = HashMap::<String, Pending>::new();
    let mut last_sweep: Option<Instant> = None;
    loop {
        if let Some(days) = keep_days {
            if last_sweep.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
                sweep(&dirs, days);
                last_sweep = Some(Instant::now());
            }
        }
        for manifest in list_manifests(&dirs.recordings)? {
            let Some(name) = file_name(&manifest) else {
                continue;
            };
            if dirs.marker(&name).exists() {
                continue;
            }
            if pending
                .get(&name)
                .is_some_and(|retry| Instant::now() < retry.next_try)
            {
                continue;
            }
            let Err(err) = publish_meeting(&discord, &dirs, &manifest) else {
                pending.remove(&name);
                continue;
            };
            if err.is_fatal() {
                return Err(err);
            }
            let failures = pending.get(&name).map_or(0, |retry| retry.failures) + 1;
            match retry::meeting_backoff(failures) {
                Some(delay) => {
                    warn!(
                        reunion = %name,
                        intento = failures,
                        reintento_en_s = delay.as_secs(),
                        "falló: {}",
                        describe(&err)
                    );
                    pending.insert(
                        name,
                        Pending {
                            failures,
                            next_try: Instant::now() + delay,
                        },
                    );
                }
                None => {
                    error!(reunion = %name, "dejo de reintentar: {}", describe(&err));
                    dirs.mark(&name, &Outcome::Failed)?;
                    pending.remove(&name);
                    let notice = format!(
                        "No pude transcribir {name}. El audio sigue en el servidor para revisarlo."
                    );
                    if let Err(err) = discord.post_text(&notice, &format!("{name}-falla")) {
                        warn!("tampoco pude avisar en el canal: {}", describe(&err));
                    }
                }
            }
        }
        thread::sleep(POLL);
    }
}

fn sweep(dirs: &Dirs, keep_days: u64) {
    let now = unix_secs();
    for path in list_dir(&dirs.recordings) {
        let Some(file) = file_name(&path).and_then(|name| retention::classify(&name)) else {
            continue;
        };
        if !retention::expired(file.started, now, keep_days) {
            continue;
        }
        if dirs.settled(&manifest::manifest_name(file.started)) {
            remove(&path);
        }
    }
    for path in list_dir(&dirs.posted) {
        let Some(started) = file_name(&path).and_then(|name| retention::transcript_started(&name))
        else {
            continue;
        };
        if retention::expired(started, now, keep_days)
            && dirs.settled(&manifest::manifest_name(started))
        {
            remove(&path);
        }
    }
}

fn remove(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => info!(archivo = %path.display(), "borrado por retención"),
        Err(err) => warn!("no pude borrar {}: {err}", path.display()),
    }
}

fn list_dir(directory: &Path) -> Vec<PathBuf> {
    match fs::read_dir(directory) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(err) => {
            if err.kind() != io::ErrorKind::NotFound {
                warn!("no pude leer {}: {err}", directory.display());
            }
            Vec::new()
        }
    }
}

fn file_name(path: &Path) -> Option<String> {
    path.file_name()?.to_str().map(str::to_string)
}

fn list_manifests(directory: &Path) -> Result<Vec<PathBuf>, Fail> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut manifests = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.is_file() && file_name(&path).is_some_and(|name| manifest::is_manifest_name(&name))
        {
            manifests.push(path);
        }
    }
    manifests.sort();
    Ok(manifests)
}

fn once(path: &Path) -> Result<(), Fail> {
    publish_meeting(&Discord::from_env()?, &Dirs::from_env()?, path)
}

fn send(mark_name: &str, text: &str) -> Result<(), Fail> {
    let discord = Discord::from_env()?;
    let channel = discord.channel_label()?;
    let key = if mark_name.is_empty() {
        text
    } else {
        mark_name
    };
    let ids = discord.post_text(text, key)?;
    if !mark_name.is_empty() {
        let dirs = Dirs::from_env()?;
        dirs.mark(mark_name, &Outcome::Published(ids.clone()))?;
        fs::write(
            dirs.posted.join(format!("{mark_name}.txt")),
            format!("{}\n", text.trim()),
        )?;
    }
    info!(canal = %channel, caracteres = text.trim().chars().count(), mensajes = ids.len(), "publicado");
    Ok(())
}

fn publish_meeting(discord: &Discord, dirs: &Dirs, manifest_path: &Path) -> Result<(), Fail> {
    let raw = fs::read_to_string(manifest_path)
        .map_err(|err| Fail::Message(format!("no pude leer {}: {err}", manifest_path.display())))?;
    let manifest = Manifest::parse(&raw).map_err(|err| {
        Fail::Message(format!(
            "{} no es un manifiesto: {err}",
            manifest_path.display()
        ))
    })?;
    let name = file_name(manifest_path).unwrap_or_else(|| "reunion.json".to_string());
    info!(reunion = %name, hablantes = manifest.speakers.len(), "transcribiendo");
    let parent = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let lines = transcribe_speakers(parent, &manifest)?;
    let text = transcript::render_transcript(&lines);
    let body = if text.is_empty() {
        String::new()
    } else {
        format!("{text}\n")
    };
    fs::write(dirs.posted.join(format!("{name}.txt")), body)?;
    if text.is_empty() {
        dirs.mark(&name, &Outcome::Empty)?;
        info!(reunion = %name, "sin texto");
        return Ok(());
    }
    let channel = discord.channel_label()?;
    let started = retention::classify(&name).map_or_else(unix_secs, |file| file.started);
    let attachment = minuta::file_name(started);
    let ids = discord.post_file(&attachment, &minuta::render(started, &lines), &name)?;
    dirs.mark(&name, &Outcome::Published(ids.clone()))?;
    info!(reunion = %name, canal = %channel, caracteres = text.chars().count(), mensajes = ids.len(), "publicado");
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct Segmento {
    inicio_cs: i64,
    texto: String,
}

fn transcribe_speakers(dir: &Path, manifest: &Manifest) -> Result<Vec<Line>, Fail> {
    if manifest.speakers.is_empty() {
        return Ok(Vec::new());
    }
    let modelos = [
        (WHISPER.env, ensure_model(&WHISPER)?),
        (VAD.env, ensure_model(&VAD)?),
    ];
    let turnero = ClienteTurnero::from_env()?;
    info!(
        modelo = WHISPER.label,
        idioma = "es",
        dispositivo = if cfg!(feature = "cuda") {
            "cuda"
        } else {
            "cpu"
        },
        turnero = turnero.is_some(),
        "transcribiendo de a tramos"
    );
    let wav = Temporal(env::temp_dir().join(format!("transcribe-{}-tramo.wav", process::id())));
    let mut lines = Vec::new();
    for speaker in &manifest.speakers {
        let name = if speaker.name.is_empty() {
            "hablante"
        } else {
            speaker.name.as_str()
        };
        let audio = load_wav(&dir.join(&speaker.wav))?;
        let cortes = transcript::tramos(&speaker.ranges, audio.len(), TRAMO_MAXIMO);
        for (numero, tramo) in cortes.iter().enumerate() {
            write_wav_16k(&wav.0, &audio[tramo.desde..tramo.hasta])?;
            let inicio = Instant::now();
            let segmentos = {
                let turno = turnero.as_ref().map(ClienteTurnero::pedir).transpose()?;
                correr_tramo(&wav.0, &modelos, turno.as_ref().map(|turno| turno.plazo))?
            };
            info!(
                hablante = name,
                tramo = numero + 1,
                tramos = cortes.len(),
                segundos = (tramo.hasta - tramo.desde) as u32 / MUESTRAS_POR_SEGUNDO,
                demora_ms = inicio.elapsed().as_millis() as u64,
                "tramo transcripto"
            );
            let desde_s = tramo.desde as f64 / f64::from(MUESTRAS_POR_SEGUNDO);
            for segmento in segmentos {
                lines.push(Line {
                    at_ms: transcript::meeting_ms(
                        &speaker.ranges,
                        desde_s + segmento.inicio_cs as f64 / 100.0,
                    ),
                    speaker: name.to_string(),
                    text: segmento.texto,
                });
            }
        }
    }
    Ok(lines)
}

struct Temporal(PathBuf);

impl Drop for Temporal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_wav_16k(path: &Path, audio: &[f32]) -> Result<(), Fail> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: MUESTRAS_POR_SEGUNDO,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let fail =
        |err: hound::Error| Fail::Message(format!("no pude escribir {}: {err}", path.display()));
    let mut writer = hound::WavWriter::create(path, spec).map_err(fail)?;
    for sample in audio {
        let sample = (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        writer.write_sample(sample).map_err(fail)?;
    }
    writer.finalize().map_err(fail)
}

fn correr_tramo(
    wav: &Path,
    modelos: &[(&str, PathBuf)],
    plazo: Option<Duration>,
) -> Result<Vec<Segmento>, Fail> {
    let mut hijo = process::Command::new(env::current_exe()?)
        .arg("tramo")
        .arg(wav)
        .envs(modelos.iter().map(|(name, path)| (name, path)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let salida = hijo
        .stdout
        .take()
        .ok_or_else(|| Fail::Message("el tramo no tiene stdout".into()))?;
    let lector = thread::spawn(move || io::read_to_string(salida));
    let limite = plazo.map(|plazo| (Instant::now() + plazo, plazo));
    let estado = loop {
        if let Some(estado) = hijo.try_wait()? {
            break estado;
        }
        if let Some((_, plazo)) = limite.filter(|(limite, _)| Instant::now() >= *limite) {
            let _ = hijo.kill();
            let _ = hijo.wait();
            return Err(Fail::Message(format!(
                "whisper no terminó el tramo en {} s",
                plazo.as_secs()
            )));
        }
        thread::sleep(TRAMO_SONDEO);
    };
    let texto = lector
        .join()
        .map_err(|_| Fail::Message("no pude leer la salida del tramo".into()))??;
    if !estado.success() {
        return Err(Fail::Message(format!(
            "el tramo de whisper falló: {estado}"
        )));
    }
    texto
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|err| {
                Fail::Message(format!("el tramo devolvió algo que no es json: {err}"))
            })
        })
        .collect()
}

fn transcribe_tramo(path: &Path) -> Result<(), Fail> {
    let model_path = ensure_model(&WHISPER)?;
    let vad_path = ensure_model(&VAD)?;
    let audio = load_wav(path)?;
    let parameters = WhisperContextParameters {
        use_gpu: cfg!(feature = "cuda"),
        ..WhisperContextParameters::default()
    };
    let context = WhisperContext::new_with_params(&model_path, parameters)
        .map_err(|err| Fail::Message(format!("no pude cargar whisper: {err}")))?;
    let mut state = context
        .create_state()
        .map_err(|err| Fail::Message(err.to_string()))?;
    state
        .full(whisper_params(&vad_path)?, &audio)
        .map_err(|err| Fail::Message(format!("whisper: {err}")))?;
    let mut stdout = io::stdout().lock();
    for segment in state.as_iter() {
        let texto = segment.to_string();
        let texto = texto.trim();
        if texto.is_empty() {
            continue;
        }
        let segmento = Segmento {
            inicio_cs: segment.start_timestamp(),
            texto: texto.to_string(),
        };
        serde_json::to_writer(&mut stdout, &segmento)
            .map_err(|err| Fail::Message(err.to_string()))?;
        writeln!(stdout)?;
    }
    stdout.flush()?;
    Ok(())
}

struct ClienteTurnero {
    client: Client,
    url: String,
}

struct Turno<'a> {
    turnero: &'a ClienteTurnero,
    id: u64,
    plazo: Duration,
}

impl ClienteTurnero {
    fn from_env() -> Result<Option<Self>, Fail> {
        let Some(url) = Process.get("TURNERO_URL") else {
            return Ok(None);
        };
        let client = Client::builder()
            .timeout(None)
            .user_agent(USER_AGENT)
            .build()
            .map_err(|err| Fail::Message(err.to_string()))?;
        Ok(Some(Self {
            client,
            url: url.trim_end_matches('/').to_string(),
        }))
    }

    fn pedir(&self) -> Result<Turno<'_>, Fail> {
        let mut intento = 0;
        loop {
            let fallo = match self.client.post(format!("{}/turno", self.url)).send() {
                Ok(response) if response.status().is_success() => {
                    let body: Value = response.json().map_err(|err| {
                        Fail::Message(format!("el turnero no devolvió json: {err}"))
                    })?;
                    let id = body
                        .get("turno")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| Fail::Message("el turnero no devolvió un turno".into()))?;
                    let vence = body
                        .get("vence_en_s")
                        .and_then(Value::as_u64)
                        .map(Duration::from_secs)
                        .ok_or_else(|| Fail::Message("el turnero no dijo cuándo vence".into()))?;
                    return Ok(Turno {
                        turnero: self,
                        id,
                        plazo: vence.saturating_sub(MARGEN_DEL_TURNO),
                    });
                }
                Ok(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE => {
                    format!(
                        "el turnero respondió 503: {}",
                        response.text().unwrap_or_default()
                    )
                }
                Ok(response) => {
                    return Err(Fail::Message(format!(
                        "el turnero respondió {}",
                        response.status()
                    )))
                }
                Err(err) => format!("el turnero no responde: {err}"),
            };
            let Some(delay) = retry::turno_delay(intento) else {
                return Err(Fail::Message(fallo));
            };
            warn!(reintento_en_s = delay.as_secs(), "{fallo}");
            thread::sleep(delay);
            intento += 1;
        }
    }
}

impl Drop for Turno<'_> {
    fn drop(&mut self) {
        let url = format!("{}/turno/{}", self.turnero.url, self.id);
        let result = self
            .turnero
            .client
            .delete(&url)
            .timeout(DEVOLUCION_PLAZO)
            .send()
            .and_then(|response| response.error_for_status());
        if let Err(err) = result {
            warn!(turno = self.id, "no pude devolver el turno: {err}");
        }
    }
}

fn whisper_params(vad_path: &Path) -> Result<FullParams<'_, '_>, Fail> {
    let mut params = FullParams::new(SamplingStrategy::BeamSearch {
        beam_size: 5,
        patience: 1.0,
    });
    let threads = thread::available_parallelism()
        .map(|count| i32::try_from(count.get()).unwrap_or(1))
        .unwrap_or(1)
        .max(1);
    params.set_n_threads(threads as std::ffi::c_int);
    params.set_translate(false);
    params.set_language(Some("es"));
    params.set_detect_language(false);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    let vad = vad_path
        .to_str()
        .ok_or_else(|| Fail::Message("la ruta del vad no es utf-8".into()))?;
    params.set_vad_model_path(Some(vad));
    let mut vad_params = WhisperVadParams::new();
    vad_params.set_threshold(0.5);
    vad_params.set_min_speech_duration(250);
    vad_params.set_min_silence_duration(2000);
    vad_params.set_speech_pad(400);
    params.set_vad_params(vad_params);
    params.enable_vad(true);
    Ok(params)
}

fn load_wav(path: &Path) -> Result<Vec<f32>, Fail> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|err| Fail::Message(format!("no pude leer {}: {err}", path.display())))?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err(Fail::Message(format!("{} no es pcm 16", path.display())));
    }
    let samples = reader
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| Fail::Message(err.to_string()))?;
    Ok(transcript::decimate_to_16k(&samples, spec.sample_rate))
}

fn ensure_model(model: &Model) -> Result<PathBuf, Fail> {
    if let Ok(path) = env::var(model.env) {
        let path = PathBuf::from(path);
        if !path.is_file() {
            return Err(Fail::Message(format!(
                "{} apunta a {}, que no existe",
                model.env,
                path.display()
            )));
        }
        return Ok(path);
    }
    let path = config::cache_dir(&Process)?.join(model.file);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() == model.size) {
        if sha256_of(&path)? == model.sha256 {
            return Ok(path);
        }
        warn!(
            modelo = model.label,
            "el modelo en caché no coincide, lo bajo de nuevo"
        );
    }
    download(model, &path)?;
    Ok(path)
}

fn sha256_of(path: &Path) -> Result<String, Fail> {
    let mut sink = Hashing {
        inner: io::sink(),
        hasher: Sha256::new(),
        bytes: 0,
    };
    io::copy(&mut File::open(path)?, &mut sink)?;
    Ok(hex_digest(&sink.hasher.finalize()))
}

fn hex_digest(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct Hashing<W> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn download(model: &Model, dest: &Path) -> Result<(), Fail> {
    info!(modelo = model.label, "descargando");
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let client = http_client(Duration::from_secs(30 * 60))?;
    let mut response = client
        .get(model.url)
        .send()
        .map_err(|err| Fail::Message(format!("no pude descargar {}: {err}", model.label)))?;
    if !response.status().is_success() {
        return Err(Fail::Message(format!(
            "la descarga de {} respondió {}",
            model.label,
            response.status()
        )));
    }
    let tmp = dest.with_extension("part");
    let mut sink = Hashing {
        inner: File::create(&tmp)?,
        hasher: Sha256::new(),
        bytes: 0,
    };
    io::copy(&mut response, &mut sink)?;
    sink.inner.sync_all()?;
    let digest = hex_digest(&sink.hasher.finalize());
    if sink.bytes != model.size || digest != model.sha256 {
        let _ = fs::remove_file(&tmp);
        return Err(Fail::Message(format!(
            "la descarga de {} no coincide: {} bytes, sha256 {digest}",
            model.label, sink.bytes
        )));
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn http_client(timeout: Duration) -> Result<Client, Fail> {
    Client::builder()
        .timeout(timeout)
        .user_agent(USER_AGENT)
        .build()
        .map_err(|err| Fail::Message(err.to_string()))
}

struct Discord {
    client: Client,
    token: String,
    channel: u64,
}

impl Discord {
    fn from_env() -> Result<Self, Fail> {
        Ok(Self {
            client: http_client(Duration::from_secs(30))?,
            token: config::required(&Process, "DISCORD_TOKEN")?,
            channel: config::required_id(&Process, "DISCORD_TEXT_CHANNEL_ID")?,
        })
    }

    fn call(&self, build: impl Fn(&Client) -> Result<RequestBuilder, Fail>) -> Result<Value, Fail> {
        let mut attempt = 0;
        loop {
            let request =
                build(&self.client)?.header("Authorization", format!("Bot {}", self.token));
            let (status, retry_after, body) = match request.send() {
                Ok(response) => {
                    let status = response.status();
                    let retry_after = response
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_string);
                    let body = response.text().unwrap_or_default();
                    if status.is_success() {
                        if body.is_empty() {
                            return Ok(json!({}));
                        }
                        return serde_json::from_str(&body)
                            .map_err(|err| Fail::Message(err.to_string()));
                    }
                    (Some(status.as_u16()), retry_after, body)
                }
                Err(err) => (None, None, err.to_string()),
            };
            let detail = discord::redact(&body.chars().take(400).collect::<String>(), &self.token);
            let Some(delay) = retry::discord_delay(status, retry_after.as_deref(), &body, attempt)
            else {
                return Err(match status {
                    Some(code) => Fail::Discord { code, detail },
                    None => Fail::Message(detail),
                });
            };
            warn!(
                estado = status.unwrap_or(0),
                reintento_en_ms = delay.as_millis() as u64,
                "Discord no respondió bien: {detail}"
            );
            thread::sleep(delay);
            attempt += 1;
        }
    }

    fn messages_url(&self) -> String {
        format!("{API}/channels/{}/messages", self.channel)
    }

    fn channel_label(&self) -> Result<String, Fail> {
        let url = format!("{API}/channels/{}", self.channel);
        let body = self.call(|client| Ok(client.get(&url)))?;
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.channel.to_string());
        Ok(format!("#{name}"))
    }

    fn post_text(&self, text: &str, key: &str) -> Result<Vec<String>, Fail> {
        let url = self.messages_url();
        let mut ids = Vec::new();
        for (part, chunk) in discord::chunks(text, MESSAGE_LIMIT).into_iter().enumerate() {
            let payload = json!({
                "content": chunk,
                "nonce": discord::nonce(key, part),
                "enforce_nonce": true,
            });
            let body = self.call(|client| Ok(client.post(&url).json(&payload)))?;
            ids.push(message_id(&body));
        }
        Ok(ids)
    }

    fn post_file(&self, filename: &str, body: &str, key: &str) -> Result<Vec<String>, Fail> {
        let url = self.messages_url();
        let payload = json!({
            "nonce": discord::nonce(key, 0),
            "enforce_nonce": true,
            "attachments": [{ "id": 0, "filename": filename }],
        })
        .to_string();
        let response = self.call(|client| {
            let json_part = reqwest::blocking::multipart::Part::text(payload.clone())
                .mime_str("application/json")
                .map_err(|err| Fail::Message(err.to_string()))?;
            let file_part = reqwest::blocking::multipart::Part::text(body.to_string())
                .file_name(filename.to_string())
                .mime_str("text/markdown; charset=utf-8")
                .map_err(|err| Fail::Message(err.to_string()))?;
            let form = reqwest::blocking::multipart::Form::new()
                .part("payload_json", json_part)
                .part("files[0]", file_part);
            Ok(client.post(&url).multipart(form))
        })?;
        Ok(vec![message_id(&response)])
    }
}

fn message_id(body: &Value) -> String {
    match body.get("id") {
        Some(Value::String(id)) => id.clone(),
        Some(Value::Number(id)) => id.to_string(),
        _ => String::new(),
    }
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse_command(args(&["watch"])), Some(Command::Watch));
        assert_eq!(
            parse_command(args(&["once", "r.json"])),
            Some(Command::Once(PathBuf::from("r.json")))
        );
        assert_eq!(
            parse_command(args(&["tramo", "t.wav"])),
            Some(Command::Tramo(PathBuf::from("t.wav")))
        );
        assert_eq!(
            parse_command(args(&["send", "--mark", "m", "--text", "hola"])),
            Some(Command::Send {
                mark: "m".into(),
                text: Some("hola".into())
            })
        );
        assert_eq!(
            parse_command(args(&["send", "--text", ""])),
            Some(Command::Send {
                mark: String::new(),
                text: None
            })
        );
    }

    #[test]
    fn rejects_bad_usage() {
        assert_eq!(parse_command(args(&[])), None);
        assert_eq!(parse_command(args(&["watch", "extra"])), None);
        assert_eq!(parse_command(args(&["once"])), None);
        assert_eq!(parse_command(args(&["tramo"])), None);
        assert_eq!(parse_command(args(&["tramo", "a.wav", "b.wav"])), None);
        assert_eq!(parse_command(args(&["send", "--mark"])), None);
        assert_eq!(parse_command(args(&["send", "--otro"])), None);
        assert_eq!(parse_command(args(&["borrar"])), None);
    }

    #[test]
    fn retention_deletes_only_settled_meetings_past_the_window() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            recordings: root.path().join("rec"),
            posted: root.path().join("posted"),
        };
        fs::create_dir_all(&dirs.recordings).unwrap();
        fs::create_dir_all(&dirs.posted).unwrap();
        let touch = |dir: &Path, name: &str| fs::write(dir.join(name), "x").unwrap();
        touch(&dirs.recordings, "reunion-100.json");
        touch(&dirs.recordings, "reunion-100-1.wav");
        touch(&dirs.recordings, "reunion-200.json");
        touch(&dirs.recordings, "reunion-200-1.wav");
        touch(&dirs.recordings, ".reunion-300-1.wav.part");
        touch(&dirs.recordings, "reunion-400.json");
        touch(&dirs.recordings, "reunion-400-1.wav");
        dirs.mark("reunion-400.json", &Outcome::Failed).unwrap();
        touch(&dirs.recordings, "notas.txt");
        let fresh = unix_secs();
        touch(&dirs.recordings, &format!("reunion-{fresh}.json"));
        dirs.mark("reunion-100.json", &Outcome::Empty).unwrap();
        dirs.mark(&format!("reunion-{fresh}.json"), &Outcome::Empty)
            .unwrap();
        touch(&dirs.posted, "reunion-100.json.txt");
        touch(&dirs.posted, "reunion-200.json.txt");
        touch(&dirs.posted, "standup.txt");

        sweep(&dirs, 1);

        let mut left: Vec<_> = list_dir(&dirs.recordings)
            .iter()
            .filter_map(|path| file_name(path))
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                ".reunion-300-1.wav.part".to_string(),
                "notas.txt".to_string(),
                format!("reunion-{fresh}.json"),
                "reunion-200-1.wav".to_string(),
                "reunion-200.json".to_string(),
                "reunion-400-1.wav".to_string(),
                "reunion-400.json".to_string(),
            ]
        );
        assert!(!dirs.posted.join("reunion-100.json.txt").exists());
        assert!(dirs.posted.join("reunion-200.json.txt").exists());
        assert!(dirs.posted.join("standup.txt").exists());
        assert!(dirs.marker("reunion-100.json").exists());
    }

    #[test]
    fn hashing_writer_counts_and_hashes_what_it_writes() {
        let mut sink = Hashing {
            inner: Vec::new(),
            hasher: Sha256::new(),
            bytes: 0,
        };
        sink.write_all(b"abc").unwrap();
        assert_eq!(sink.bytes, 3);
        assert_eq!(
            hex_digest(&sink.hasher.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
