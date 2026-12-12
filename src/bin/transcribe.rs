use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{self, copy, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use serde_json::Value;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadParams,
};

const API: &str = "https://discord.com/api/v10";
const WHISPER_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin";
const VAD_URL: &str =
    "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin";

enum Fail {
    Discord { code: u16, detail: String },
    Message(String),
}

fn main() {
    load_env();
    let mut args = env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("watch") => {
            if args.next().is_some() {
                usage();
            }
            watch()
        }
        Some("once") => {
            let Some(path) = args.next() else {
                usage();
            };
            if args.next().is_some() {
                usage();
            }
            once(&path)
        }
        Some("send") => {
            let (mark, text) = parse_send(args);
            send(&mark, &text)
        }
        _ => usage(),
    };
    if let Err(err) = result {
        eprintln!("{}", describe(&err));
        process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("uso: transcribe watch | once <manifiesto> | send [--mark NOMBRE] [--text TEXTO]");
    process::exit(2);
}

fn parse_send(args: impl Iterator<Item = String>) -> (String, String) {
    let mut mark = String::new();
    let mut text = String::new();
    let mut got_text = false;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mark" => {
                let Some(value) = args.next() else {
                    usage();
                };
                mark = value;
            }
            "--text" => {
                let Some(value) = args.next() else {
                    usage();
                };
                text = value;
                got_text = true;
            }
            _ => usage(),
        }
    }
    if !got_text || text.is_empty() {
        text = io::read_to_string(io::stdin()).unwrap_or_default();
    }
    (mark, text)
}

fn load_env() {
    let path = if let Ok(path) = env::var("ENV_FILE") {
        PathBuf::from(path)
    } else {
        let Ok(home) = env::var("HOME") else {
            return;
        };
        PathBuf::from(home).join(".config/transcription/discord.env")
    };
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if env::var(key).is_err() {
            env::set_var(key, value);
        }
    }
}

fn home() -> Result<PathBuf, Fail> {
    env::var("HOME")
        .map(PathBuf::from)
        .map_err(|_| Fail::Message("falta HOME".into()))
}

fn recordings_dir() -> Result<PathBuf, Fail> {
    if let Ok(path) = env::var("RECORDINGS_DIR") {
        Ok(PathBuf::from(path))
    } else {
        Ok(home()?.join("transcription/recordings"))
    }
}

fn posted_dir() -> Result<PathBuf, Fail> {
    let path = if let Ok(path) = env::var("POSTED_DIR") {
        PathBuf::from(path)
    } else {
        home()?.join("transcription/posted")
    };
    fs::create_dir_all(&path).map_err(|err| Fail::Message(err.to_string()))?;
    Ok(path)
}

fn cache_dir() -> Result<PathBuf, Fail> {
    let base = if let Ok(path) = env::var("XDG_CACHE_HOME") {
        PathBuf::from(path)
    } else {
        home()?.join(".cache")
    };
    Ok(base.join("transcription"))
}

fn marker_path(name: &str) -> Result<PathBuf, Fail> {
    Ok(posted_dir()?.join(format!("{name}.posted")))
}

fn say(text: &str) {
    println!("{text}");
    let _ = io::stdout().flush();
}

fn redact_text(text: &str) -> String {
    let token = env::var("DISCORD_TOKEN").unwrap_or_default();
    transcription::redact(text, &token)
}

fn describe(err: &Fail) -> String {
    let raw = match err {
        Fail::Discord { code, detail } => format!("Discord respondió {code}: {detail}"),
        Fail::Message(text) => text.clone(),
    };
    redact_text(&raw)
}

fn device_name() -> &'static str {
    if cfg!(feature = "cuda") {
        "cuda"
    } else {
        "cpu"
    }
}

fn watch() -> Result<(), Fail> {
    let directory = recordings_dir()?;
    say(&format!("mirando {}", directory.display()));
    let client = http_client(Duration::from_secs(30))?;
    let mut sizes = HashMap::<String, u64>::new();
    let mut failures = HashMap::<String, u32>::new();
    loop {
        for manifest in list_manifests(&directory)? {
            let Some(name) = manifest
                .file_name()
                .and_then(|value| value.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if marker_path(&name)?.exists() {
                continue;
            }
            let size = fs::metadata(&manifest)
                .map_err(|err| Fail::Message(err.to_string()))?
                .len();
            let previous = sizes.get(&name).copied();
            sizes.insert(name.clone(), size);
            if !transcription::size_is_stable(previous, size) {
                continue;
            }
            if let Err(err) = publish_meeting(&client, &manifest) {
                let fatal = matches!(
                    err,
                    Fail::Discord {
                        code: 401 | 403,
                        ..
                    }
                );
                let discord = matches!(err, Fail::Discord { .. });
                let line = describe(&err);
                if discord {
                    say(&line);
                } else {
                    say(&format!("falló {name}: {line}"));
                }
                if fatal {
                    process::exit(1);
                }
                let count = failures.entry(name.clone()).or_insert(0);
                *count += 1;
                if *count >= 2 {
                    mark(&name, "falló", "")?;
                    say(&format!("dejo {name} sin reintentar"));
                }
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn list_manifests(directory: &Path) -> Result<Vec<PathBuf>, Fail> {
    let mut manifests = Vec::new();
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(manifests),
        Err(err) => return Err(Fail::Message(err.to_string())),
    };
    for entry in entries {
        let entry = entry.map_err(|err| Fail::Message(err.to_string()))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if path.is_file() && name.starts_with("reunion-") && name.ends_with(".json") {
            manifests.push(path);
        }
    }
    manifests.sort();
    Ok(manifests)
}

fn once(path: &str) -> Result<(), Fail> {
    let client = http_client(Duration::from_secs(30))?;
    publish_meeting(&client, Path::new(path))
}

fn send(mark_name: &str, text: &str) -> Result<(), Fail> {
    let client = http_client(Duration::from_secs(30))?;
    let where_ = channel_label(&client)?;
    let ids = post_text(&client, text)?;
    if !mark_name.is_empty() {
        mark(mark_name, "publicado", &ids.join(" "))?;
        let transcript = posted_dir()?.join(format!("{mark_name}.txt"));
        fs::write(transcript, format!("{}\n", text.trim()))
            .map_err(|err| Fail::Message(err.to_string()))?;
    }
    say(&format!("publicado en {where_}: {}", text.trim()));
    Ok(())
}

fn publish_meeting(client: &Client, manifest_path: &Path) -> Result<(), Fail> {
    let raw = fs::read_to_string(manifest_path)
        .map_err(|err| Fail::Message(format!("no pude leer {}: {err}", manifest_path.display())))?;
    let payload: Value =
        serde_json::from_str(&raw).map_err(|err| Fail::Message(err.to_string()))?;
    let speakers = payload
        .get("speakers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let manifest_name = manifest_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("reunion.json");
    say(&format!(
        "transcribiendo {manifest_name} hablantes={}",
        speakers.len()
    ));
    let parent = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let lines = transcribe_speakers(parent, &speakers)?;
    let text = transcription::render_transcript(&lines);
    let transcript_path = posted_dir()?.join(format!("{manifest_name}.txt"));
    let body = if text.is_empty() {
        String::new()
    } else {
        format!("{text}\n")
    };
    fs::write(&transcript_path, body).map_err(|err| Fail::Message(err.to_string()))?;
    if text.is_empty() {
        mark(manifest_name, "vacio", "")?;
        say(&format!("sin texto en {manifest_name}"));
        return Ok(());
    }
    let where_ = channel_label(client)?;
    let filename = Path::new(manifest_name)
        .with_extension("txt")
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("reunion.txt")
        .to_string();
    let ids = post_snapshot(client, &text, &filename)?;
    mark(manifest_name, "publicado", &ids.join(" "))?;
    say(&format!("publicado en {where_}: {text}"));
    Ok(())
}

fn transcribe_speakers(dir: &Path, speakers: &[Value]) -> Result<Vec<(u64, String, String)>, Fail> {
    if speakers.is_empty() {
        return Ok(Vec::new());
    }
    let (model_path, vad_path) = ensure_models()?;
    say(&format!(
        "modelo whisper small idioma=es device={}",
        device_name()
    ));
    let mut parameters = WhisperContextParameters::default();
    parameters.use_gpu = cfg!(feature = "cuda");
    let context = WhisperContext::new_with_params(&model_path, parameters)
        .map_err(|err| Fail::Message(format!("no pude cargar whisper: {err}")))?;
    let mut lines = Vec::new();
    for speaker in speakers {
        let wav_name = speaker
            .get("wav")
            .and_then(Value::as_str)
            .ok_or_else(|| Fail::Message("el manifiesto no trae wav".into()))?;
        let name = speaker
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or("hablante");
        let ranges = read_ranges(speaker.get("ranges"))?;
        let audio = load_wav(&dir.join(wav_name))?;
        if audio.is_empty() {
            continue;
        }
        let mut state = context
            .create_state()
            .map_err(|err| Fail::Message(err.to_string()))?;
        let params = whisper_params(&vad_path)?;
        state
            .full(params, &audio)
            .map_err(|err| Fail::Message(format!("whisper: {err}")))?;
        for segment in state.as_iter() {
            let text = segment.to_string();
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let stamp =
                transcription::meeting_ms(&ranges, segment.start_timestamp() as f64 / 100.0);
            lines.push((stamp, name.to_string(), text.to_string()));
        }
    }
    Ok(lines)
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
        .ok_or_else(|| Fail::Message("ruta del vad no es utf-8".into()))?;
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

fn read_ranges(value: Option<&Value>) -> Result<Vec<(u64, u32)>, Fail> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .ok_or_else(|| Fail::Message("ranges no es una lista".into()))?;
    let mut ranges = Vec::new();
    for item in list {
        let pair = item
            .as_array()
            .ok_or_else(|| Fail::Message("un rango no es un par".into()))?;
        if pair.len() != 2 {
            return Err(Fail::Message("un rango no es un par".into()));
        }
        let start = pair[0]
            .as_u64()
            .ok_or_else(|| Fail::Message("rango inválido".into()))?;
        let frames = pair[1]
            .as_u64()
            .ok_or_else(|| Fail::Message("rango inválido".into()))?;
        let frames = u32::try_from(frames).map_err(|_| Fail::Message("rango inválido".into()))?;
        ranges.push((start, frames));
    }
    Ok(ranges)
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
    Ok(transcription::decimate_to_16k(&samples, spec.sample_rate))
}

fn ensure_models() -> Result<(PathBuf, PathBuf), Fail> {
    let whisper = if let Ok(path) = env::var("WHISPER_MODEL") {
        PathBuf::from(path)
    } else {
        let path = cache_dir()?.join("ggml-small.bin");
        download(&path, WHISPER_URL, 400_000_000, "whisper small")?;
        path
    };
    let vad = if let Ok(path) = env::var("WHISPER_VAD_MODEL") {
        PathBuf::from(path)
    } else {
        let path = cache_dir()?.join("ggml-silero-v6.2.0.bin");
        download(&path, VAD_URL, 100_000, "vad")?;
        path
    };
    if !whisper.is_file() {
        return Err(Fail::Message(format!(
            "no está el modelo {}",
            whisper.display()
        )));
    }
    if !vad.is_file() {
        return Err(Fail::Message(format!("no está el vad {}", vad.display())));
    }
    Ok((whisper, vad))
}

fn download(dest: &Path, url: &str, min_bytes: u64, label: &str) -> Result<(), Fail> {
    if let Ok(meta) = fs::metadata(dest) {
        if meta.len() >= min_bytes {
            return Ok(());
        }
    }
    say(&format!("descargando {label}"));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|err| Fail::Message(err.to_string()))?;
    }
    let client = http_client(Duration::from_secs(30 * 60))?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|err| Fail::Message(format!("no pude descargar {label}: {err}")))?;
    if !response.status().is_success() {
        return Err(Fail::Message(format!(
            "descarga de {label} respondió {}",
            response.status()
        )));
    }
    let tmp = dest.with_extension("part");
    let mut file = File::create(&tmp).map_err(|err| Fail::Message(err.to_string()))?;
    copy(&mut response, &mut file).map_err(|err| Fail::Message(err.to_string()))?;
    file.sync_all()
        .map_err(|err| Fail::Message(err.to_string()))?;
    let len = file
        .metadata()
        .map_err(|err| Fail::Message(err.to_string()))?
        .len();
    drop(file);
    if len < min_bytes {
        let _ = fs::remove_file(&tmp);
        return Err(Fail::Message(format!(
            "descarga incompleta de {}",
            dest.display()
        )));
    }
    fs::rename(&tmp, dest).map_err(|err| Fail::Message(err.to_string()))?;
    Ok(())
}

fn http_client(timeout: Duration) -> Result<Client, Fail> {
    Client::builder()
        .timeout(timeout)
        .user_agent("transcription (0.1)")
        .build()
        .map_err(|err| Fail::Message(err.to_string()))
}

fn token() -> Result<String, Fail> {
    env::var("DISCORD_TOKEN").map_err(|_| Fail::Message("falta DISCORD_TOKEN".into()))
}

fn channel_id() -> Result<String, Fail> {
    env::var("DISCORD_TEXT_CHANNEL_ID")
        .map_err(|_| Fail::Message("falta DISCORD_TEXT_CHANNEL_ID".into()))
}

fn discord_request(
    client: &Client,
    method: reqwest::Method,
    url: &str,
    payload: Option<Value>,
) -> Result<Value, Fail> {
    let token = token()?;
    let mut request = client
        .request(method, url)
        .header("Authorization", format!("Bot {token}"))
        .header("User-Agent", "transcription (0.1)");
    if let Some(payload) = payload {
        request = request
            .header("Content-Type", "application/json")
            .body(payload.to_string());
    }
    let response = request
        .send()
        .map_err(|err| Fail::Message(err.to_string()))?;
    read_discord(response)
}

fn read_discord(response: Response) -> Result<Value, Fail> {
    let status = response.status();
    let raw = response.text().unwrap_or_default();
    if !status.is_success() {
        let detail = redact_text(&truncate_chars(&raw, 400));
        return Err(Fail::Discord {
            code: status.as_u16(),
            detail,
        });
    }
    if raw.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(&raw).map_err(|err| Fail::Message(err.to_string()))
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn message_id(body: &Value) -> String {
    match body.get("id") {
        Some(Value::String(id)) => id.clone(),
        Some(Value::Number(id)) => id.to_string(),
        _ => String::new(),
    }
}

fn channel_label(client: &Client) -> Result<String, Fail> {
    let channel = channel_id()?;
    let body = discord_request(
        client,
        reqwest::Method::GET,
        &format!("{API}/channels/{channel}"),
        None,
    )?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(channel.as_str());
    Ok(format!("#{name}"))
}

fn post_text(client: &Client, text: &str) -> Result<Vec<String>, Fail> {
    let channel = channel_id()?;
    let mut ids = Vec::new();
    for chunk in transcription::chunks(text, 2000) {
        let body = discord_request(
            client,
            reqwest::Method::POST,
            &format!("{API}/channels/{channel}/messages"),
            Some(serde_json::json!({ "content": chunk })),
        )?;
        ids.push(message_id(&body));
    }
    Ok(ids)
}

fn post_snapshot(client: &Client, text: &str, filename: &str) -> Result<Vec<String>, Fail> {
    if text.chars().count() <= 2000 {
        post_text(client, text)
    } else {
        post_attachment(client, text, filename)
    }
}

fn post_attachment(client: &Client, text: &str, filename: &str) -> Result<Vec<String>, Fail> {
    let token = token()?;
    let channel = channel_id()?;
    let payload = serde_json::json!({
        "content": "Transcripción de la reunión",
        "attachments": [{ "id": 0, "filename": filename }],
    });
    let json_part = reqwest::blocking::multipart::Part::text(payload.to_string())
        .mime_str("application/json")
        .map_err(|err| Fail::Message(err.to_string()))?;
    let file_part = reqwest::blocking::multipart::Part::text(text.to_string())
        .file_name(filename.to_string())
        .mime_str("text/plain; charset=utf-8")
        .map_err(|err| Fail::Message(err.to_string()))?;
    let form = reqwest::blocking::multipart::Form::new()
        .part("payload_json", json_part)
        .part("files[0]", file_part);
    let response = client
        .post(format!("{API}/channels/{channel}/messages"))
        .header("Authorization", format!("Bot {token}"))
        .header("User-Agent", "transcription (0.1)")
        .multipart(form)
        .send()
        .map_err(|err| Fail::Message(err.to_string()))?;
    let body = read_discord(response)?;
    Ok(vec![message_id(&body)])
}

fn mark(name: &str, status: &str, extra: &str) -> Result<(), Fail> {
    let path = marker_path(name)?;
    fs::write(path, transcription::marker_body(status, extra))
        .map_err(|err| Fail::Message(err.to_string()))
}
