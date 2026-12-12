use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serenity::async_trait;
use serenity::client::{Client, Context, EventHandler};
use serenity::model::gateway::Ready;
use serenity::model::guild::{Guild, Member};
use serenity::model::id::{ChannelId, GuildId, UserId};
use serenity::model::voice::VoiceState;
use serenity::prelude::GatewayIntents;
use songbird::driver::{DecodeConfig, DecodeMode};
use songbird::{
    Config as SongbirdConfig, CoreEvent, Event, EventContext, EventHandler as VoiceEventHandler,
    SerenityInit,
};

const SAMPLE_RATE: u32 = 48_000;
const FRAME_SAMPLES: usize = (SAMPLE_RATE as usize) / 50;

struct SpeakerAudio {
    user_id: Option<u64>,
    samples: Vec<i16>,
    ranges: Vec<(u64, u32)>,
}

struct Capture {
    speakers: HashMap<u32, SpeakerAudio>,
    tick: u64,
    empty_ticks: u64,
}

struct App {
    guild_id: GuildId,
    voice_channel_id: ChannelId,
    recordings_dir: PathBuf,
    gate: tokio::sync::Mutex<()>,
    recording: AtomicBool,
    capture: Mutex<Capture>,
    names: Mutex<HashMap<u64, String>>,
    heard_audio: AtomicBool,
}

struct Handler {
    app: Arc<App>,
}

struct Receiver {
    app: Arc<App>,
}

#[tokio::main]
async fn main() {
    load_env_file_from_default_locations();

    let token = env::var("DISCORD_TOKEN").expect("falta DISCORD_TOKEN");
    let guild_id = GuildId::new(parse_id("DISCORD_GUILD_ID"));
    let voice_channel_id = ChannelId::new(parse_id("DISCORD_VOICE_CHANNEL_ID"));
    let recordings_dir = env::var("RECORDINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("recordings"));
    fs::create_dir_all(&recordings_dir).expect("no pude crear el directorio de grabaciones");

    let app = Arc::new(App {
        guild_id,
        voice_channel_id,
        recordings_dir,
        gate: tokio::sync::Mutex::new(()),
        recording: AtomicBool::new(false),
        capture: Mutex::new(Capture::default()),
        names: Mutex::new(HashMap::new()),
        heard_audio: AtomicBool::new(false),
    });

    let songbird_config =
        SongbirdConfig::default().decode_mode(DecodeMode::Decode(DecodeConfig::default()));
    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;

    let mut client = Client::builder(&token, intents)
        .event_handler(Handler {
            app: Arc::clone(&app),
        })
        .register_songbird_from_config(songbird_config)
        .await
        .expect("no pude armar el cliente de Discord");

    println!(
        "escuchando el canal de voz {voice_channel_id} en el servidor {guild_id}. las grabaciones van a {}",
        app.recordings_dir.display()
    );

    if let Err(err) = client.start().await {
        eprintln!("el cliente terminó: {err:?}");
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        println!("conectado como {}", ready.user.name);
        self.reconcile(&ctx).await;
    }

    async fn guild_create(&self, ctx: Context, guild: Guild, _is_new: Option<bool>) {
        if guild.id != self.app.guild_id {
            return;
        }
        let bot_id = ctx.cache.current_user().id;
        let humans = count_humans(bot_id, self.app.voice_channel_id, guild.voice_states.values());
        self.follow(&ctx, humans).await;
    }

    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        if new.guild_id != Some(self.app.guild_id) {
            return;
        }
        if let Some(member) = &new.member {
            let name = member_label(member);
            self.app
                .names
                .lock()
                .expect("nombres")
                .insert(new.user_id.get(), name);
        }
        self.reconcile(&ctx).await;
    }
}

impl Handler {
    async fn reconcile(&self, ctx: &Context) {
        let Some(humans) = humans_in_general(ctx, self.app.guild_id, self.app.voice_channel_id)
        else {
            return;
        };
        self.follow(ctx, humans).await;
    }

    async fn follow(&self, ctx: &Context, humans: usize) {
        let ctx = ctx.clone();
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            if humans == 0 {
                stop_recording(&ctx, &app).await;
            } else {
                start_recording(&ctx, &app).await;
            }
        });
    }
}

fn count_humans<'a>(
    bot_id: UserId,
    channel_id: ChannelId,
    states: impl Iterator<Item = &'a VoiceState>,
) -> usize {
    states
        .filter(|state| state.channel_id == Some(channel_id) && state.user_id != bot_id)
        .count()
}

fn humans_in_general(ctx: &Context, guild_id: GuildId, channel_id: ChannelId) -> Option<usize> {
    let bot_id = ctx.cache.current_user().id;
    let guild = ctx.cache.guild(guild_id)?;
    let count = guild
        .voice_states
        .values()
        .filter(|state| state.channel_id == Some(channel_id) && state.user_id != bot_id)
        .count();
    Some(count)
}

async fn start_recording(ctx: &Context, app: &Arc<App>) {
    let _guard = app.gate.lock().await;
    if app.recording.load(Ordering::SeqCst) {
        return;
    }

    let manager = songbird::get(ctx)
        .await
        .expect("songbird no está registrado")
        .clone();

    {
        let call_lock = manager.get_or_insert(app.guild_id);
        let mut call = call_lock.lock().await;
        call.add_global_event(
            Event::Core(CoreEvent::SpeakingStateUpdate),
            Receiver {
                app: Arc::clone(app),
            },
        );
        call.add_global_event(
            Event::Core(CoreEvent::VoiceTick),
            Receiver {
                app: Arc::clone(app),
            },
        );
    }

    {
        let mut capture = app.capture.lock().expect("buffer de audio");
        *capture = Capture::default();
    }
    app.heard_audio.store(false, Ordering::SeqCst);
    app.recording.store(true, Ordering::SeqCst);

    match manager.join(app.guild_id, app.voice_channel_id).await {
        Ok(call_lock) => {
            let mut call = call_lock.lock().await;
            if let Err(err) = call.deafen(false).await {
                eprintln!("no pude habilitar la recepción de voz: {err:?}");
            }
            if let Err(err) = call.mute(true).await {
                eprintln!("no pude silenciar el envío: {err:?}");
            }
            println!("entré a General y estoy grabando");
        }
        Err(err) => {
            app.recording.store(false, Ordering::SeqCst);
            let _ = manager.remove(app.guild_id).await;
            eprintln!("no pude entrar al canal de voz: {err:?}");
        }
    }
}

async fn stop_recording(ctx: &Context, app: &App) {
    let _guard = app.gate.lock().await;
    if !app.recording.load(Ordering::SeqCst) {
        return;
    }
    app.recording.store(false, Ordering::SeqCst);

    let manager = songbird::get(ctx)
        .await
        .expect("songbird no está registrado")
        .clone();
    if let Err(err) = manager.remove(app.guild_id).await {
        eprintln!("al salir del canal: {err:?}");
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let capture = {
        let mut capture = app.capture.lock().expect("buffer de audio");
        std::mem::take(&mut *capture)
    };

    if !app.heard_audio.load(Ordering::SeqCst) {
        println!(
            "el canal quedó vacío y no llegó audio. ticks sin pcm: {}",
            capture.empty_ticks
        );
        return;
    }

    save_meeting(ctx, app, capture).await;
}

#[async_trait]
impl VoiceEventHandler for Receiver {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        match ctx {
            EventContext::SpeakingStateUpdate(speaking) => {
                let Some(user_id) = speaking.user_id else {
                    return None;
                };
                let mut capture = self.app.capture.lock().expect("buffer de audio");
                let speaker = capture.speakers.entry(speaking.ssrc).or_default();
                if speaker.user_id != Some(user_id.0) {
                    println!("ssrc={} usuario={}", speaking.ssrc, user_id.0);
                }
                speaker.user_id = Some(user_id.0);
                None
            }
            EventContext::VoiceTick(tick) => {
                let mut capture = self.app.capture.lock().expect("buffer de audio");
                if !self.app.recording.load(Ordering::SeqCst) {
                    return None;
                }
                let now = capture.tick;
                capture.tick += 1;
                let mut stored = false;
                for (ssrc, data) in &tick.speaking {
                    let Some(pcm) = data.decoded_voice.as_ref() else {
                        continue;
                    };
                    if pcm.is_empty() {
                        continue;
                    }
                    let frame = frame_from_pcm(pcm);
                    if frame.iter().all(|sample| *sample == 0) {
                        continue;
                    }
                    stored = true;
                    let speaker = capture.speakers.entry(*ssrc).or_default();
                    push_frame(speaker, now, &frame);
                }
                if stored {
                    if !self.app.heard_audio.swap(true, Ordering::SeqCst) {
                        println!("está llegando audio de la reunión");
                    }
                } else {
                    capture.empty_ticks += 1;
                }
                None
            }
            _ => None,
        }
    }
}

impl Default for SpeakerAudio {
    fn default() -> Self {
        Self {
            user_id: None,
            samples: Vec::new(),
            ranges: Vec::new(),
        }
    }
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            speakers: HashMap::new(),
            tick: 0,
            empty_ticks: 0,
        }
    }
}

fn push_frame(speaker: &mut SpeakerAudio, tick: u64, frame: &[i16; FRAME_SAMPLES]) {
    let extend = speaker
        .ranges
        .last()
        .is_some_and(|range| range.0 + u64::from(range.1) == tick);
    if extend {
        speaker.ranges.last_mut().expect("rango").1 += 1;
    } else {
        speaker.ranges.push((tick, 1));
    }
    speaker.samples.extend_from_slice(frame);
}

fn frame_from_pcm(pcm: &[i16]) -> [i16; FRAME_SAMPLES] {
    let mut frame = [0i16; FRAME_SAMPLES];
    let mono: Vec<i16> = if pcm.len() == FRAME_SAMPLES * 2 {
        pcm.iter().step_by(2).copied().collect()
    } else {
        one_channel(pcm)
    };
    let count = mono.len().min(FRAME_SAMPLES);
    frame[..count].copy_from_slice(&mono[..count]);
    frame
}

fn one_channel(pcm: &[i16]) -> Vec<i16> {
    if pcm.len() % 2 == 0 && channels_match(pcm) {
        pcm.iter().step_by(2).copied().collect()
    } else {
        pcm.to_vec()
    }
}

fn channels_match(pcm: &[i16]) -> bool {
    pcm.chunks_exact(2).all(|pair| pair[0] == pair[1])
}

async fn save_meeting(ctx: &Context, app: &App, capture: Capture) {
    let stamp = unix_secs();
    let mut entries = Vec::new();
    for (ssrc, speaker) in capture.speakers {
        if speaker.samples.is_empty() {
            continue;
        }
        let filename = format!("reunion-{stamp}-{ssrc}.wav");
        let path = app.recordings_dir.join(&filename);
        if let Err(err) = write_wav(&path, &speaker.samples) {
            eprintln!("no pude guardar {filename}: {err}");
            continue;
        }
        let name = match speaker.user_id {
            Some(user_id) => speaker_name(ctx, app, user_id).await,
            None => format!("hablante {ssrc}"),
        };
        let seconds = speaker.samples.len() as f32 / SAMPLE_RATE as f32;
        println!("pista {name} audio={seconds:.1}s");
        entries.push((name, filename, speaker.ranges));
    }
    if entries.is_empty() {
        println!("el canal quedó vacío y el audio era silencio");
        return;
    }
    let json_path = app.recordings_dir.join(format!("reunion-{stamp}.json"));
    let tmp_path = app.recordings_dir.join(format!(".reunion-{stamp}.json.tmp"));
    let json = render_manifest(&entries);
    if let Err(err) = fs::write(&tmp_path, json).and_then(|_| fs::rename(&tmp_path, &json_path)) {
        eprintln!("no pude guardar el manifiesto: {err}");
        return;
    }
    println!(
        "reunión hablantes={} ticks sin pcm: {} {}",
        entries.len(),
        capture.empty_ticks,
        json_path.display()
    );
}

async fn speaker_name(ctx: &Context, app: &App, user_id: u64) -> String {
    let id = UserId::new(user_id);
    if let Ok(member) = ctx.http.get_member(app.guild_id, id).await {
        return member_label(&member);
    }
    if let Some(name) = app.names.lock().expect("nombres").get(&user_id) {
        return name.clone();
    }
    if let Some(user) = ctx.cache.user(id) {
        return user.global_name.clone().unwrap_or_else(|| user.name.clone());
    }
    format!("usuario {user_id}")
}

fn member_label(member: &Member) -> String {
    if let Some(nick) = member.nick.as_deref().filter(|nick| !nick.is_empty()) {
        return nick.to_string();
    }
    if let Some(global) = member.user.global_name.as_deref().filter(|name| !name.is_empty()) {
        return global.to_string();
    }
    member.user.name.clone()
}

fn render_manifest(entries: &[(String, String, Vec<(u64, u32)>)]) -> String {
    let mut json = String::from("{\"speakers\":[");
    for (index, (name, filename, ranges)) in entries.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        json.push_str("{\"name\":\"");
        json.push_str(&json_escape(name));
        json.push_str("\",\"wav\":\"");
        json.push_str(&json_escape(filename));
        json.push_str("\",\"ranges\":[");
        for (range_index, (start, frames)) in ranges.iter().enumerate() {
            if range_index > 0 {
                json.push(',');
            }
            json.push_str(&format!("[{start},{frames}]"));
        }
        json.push_str("]}");
    }
    json.push_str("]}");
    json
}

fn json_escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn write_wav(path: &Path, samples: &[i16]) -> Result<(), hound::Error> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec)?;
    for sample in samples {
        writer.write_sample(*sample)?;
    }
    writer.finalize()?;
    Ok(())
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn parse_id(name: &str) -> u64 {
    env::var(name)
        .unwrap_or_else(|_| panic!("falta {name}"))
        .parse()
        .unwrap_or_else(|_| panic!("{name} no es un id numérico"))
}

fn load_env_file_from_default_locations() {
    if let Ok(explicit) = env::var("ENV_FILE") {
        load_env_file(Path::new(&explicit));
    }
    if let Ok(home) = env::var("HOME") {
        load_env_file(&PathBuf::from(home).join(".config/transcription/discord.env"));
    }
    load_env_file(Path::new("discord.env"));
}

fn load_env_file(path: &Path) {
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
