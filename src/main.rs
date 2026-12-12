use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serenity::async_trait;
use serenity::cache::Cache;
use serenity::client::{Client, Context, EventHandler};
use serenity::http::Http;
use serenity::model::gateway::Ready;
use serenity::model::guild::{Guild, Member};
use serenity::model::id::{ChannelId, GuildId, UserId};
use serenity::model::voice::VoiceState;
use serenity::prelude::GatewayIntents;
use songbird::driver::{DecodeConfig, DecodeMode};
use songbird::{
    Config as SongbirdConfig, CoreEvent, Event, EventContext, EventHandler as VoiceEventHandler,
    SerenityInit, Songbird,
};
use tokio::sync::{watch, Notify};
use tracing::{error, info, warn};
use transcription::capture::{Finished, Recording};
use transcription::config::{self, ConfigError, Process};
use transcription::manifest::{Manifest, Speaker};

const NOTICE: &str = "Estoy grabando esta llamada para transcribirla. La transcripción se publica en el canal de texto cuando el canal de voz queda vacío.";
const RETRY_JOIN: Duration = Duration::from_secs(30);
const NAME_LOOKUP: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wish {
    Empty,
    Occupied,
    Shutdown,
}

struct Settings {
    token: String,
    guild_id: GuildId,
    voice_channel_id: ChannelId,
    recordings_dir: PathBuf,
}

impl Settings {
    fn from_env() -> Result<Self, ConfigError> {
        Ok(Self {
            token: config::required(&Process, "DISCORD_TOKEN")?,
            guild_id: GuildId::new(config::required_id(&Process, "DISCORD_GUILD_ID")?),
            voice_channel_id: ChannelId::new(config::required_id(
                &Process,
                "DISCORD_VOICE_CHANNEL_ID",
            )?),
            recordings_dir: config::recordings_dir(&Process)?,
        })
    }
}

struct App {
    guild_id: GuildId,
    voice_channel_id: ChannelId,
    recordings_dir: PathBuf,
    names: Mutex<HashMap<u64, String>>,
    recording: Mutex<Option<Recording>>,
    wish: watch::Sender<Wish>,
    dropped: Notify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Join,
    Leave,
    Wait,
}

fn next_wish(current: Wish, humans: usize) -> Option<Wish> {
    let next = if humans == 0 {
        Wish::Empty
    } else {
        Wish::Occupied
    };
    (current != Wish::Shutdown && current != next).then_some(next)
}

fn action(wish: Wish, in_call: bool) -> Action {
    match (wish, in_call) {
        (Wish::Occupied, false) => Action::Join,
        (Wish::Empty | Wish::Shutdown, true) => Action::Leave,
        _ => Action::Wait,
    }
}

impl App {
    fn want(&self, humans: usize) {
        self.wish
            .send_if_modified(|current| match next_wish(*current, humans) {
                Some(next) => {
                    *current = next;
                    true
                }
                None => false,
            });
    }
}

struct Handler {
    app: Arc<App>,
}

struct Receiver {
    app: Arc<App>,
}

fn main() -> ExitCode {
    config::load_env_files();
    transcription::init_logging();
    let settings = match Settings::from_env() {
        Ok(settings) => settings,
        Err(err) => {
            error!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            error!("no pude arrancar tokio: {err}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(run(settings))
}

async fn run(settings: Settings) -> ExitCode {
    if let Err(err) = fs::create_dir_all(&settings.recordings_dir) {
        error!("no pude crear {}: {err}", settings.recordings_dir.display());
        return ExitCode::FAILURE;
    }

    let (wish, wishes) = watch::channel(Wish::Empty);
    let app = Arc::new(App {
        guild_id: settings.guild_id,
        voice_channel_id: settings.voice_channel_id,
        recordings_dir: settings.recordings_dir,
        names: Mutex::new(HashMap::new()),
        recording: Mutex::new(None),
        wish,
        dropped: Notify::new(),
    });

    let voice = Songbird::serenity_from_config(
        SongbirdConfig::default().decode_mode(DecodeMode::Decode(DecodeConfig::default())),
    );
    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = match Client::builder(&settings.token, intents)
        .event_handler(Handler {
            app: Arc::clone(&app),
        })
        .register_songbird_with(Arc::clone(&voice))
        .await
    {
        Ok(client) => client,
        Err(err) => {
            error!("no pude armar el cliente de Discord: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut follower = tokio::spawn(follow(
        Arc::clone(&app),
        voice,
        Arc::clone(&client.http),
        Arc::clone(&client.cache),
        wishes,
    ));

    info!(
        canal = %app.voice_channel_id,
        servidor = %app.guild_id,
        grabaciones = %app.recordings_dir.display(),
        "escuchando el canal de voz"
    );

    let start = client.start();
    tokio::pin!(start);
    let gateway_ended = tokio::select! {
        result = &mut start => Some(match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                error!("el cliente terminó: {err}");
                ExitCode::FAILURE
            }
        }),
        () = shutdown_signal() => None,
    };

    app.wish.send_replace(Wish::Shutdown);
    match gateway_ended {
        Some(code) => {
            if let Err(err) = follower.await {
                error!("la tarea de grabación terminó mal: {err}");
            }
            code
        }
        None => {
            info!("me pidieron salir, guardo lo que esté grabando");
            tokio::select! {
                result = &mut follower => {
                    if let Err(err) = result {
                        error!("la tarea de grabación terminó mal: {err}");
                    }
                }
                _ = &mut start => {}
            }
            ExitCode::SUCCESS
        }
    }
}

async fn shutdown_signal() {
    let mut terminate =
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(signal) => signal,
            Err(err) => {
                warn!("no puedo escuchar SIGTERM: {err}");
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!(usuario = %ready.user.name, "conectado");
        self.reconcile(&ctx);
    }

    async fn guild_create(&self, ctx: Context, guild: Guild, _is_new: Option<bool>) {
        if guild.id != self.app.guild_id {
            return;
        }
        let bot_id = ctx.cache.current_user().id;
        self.app.want(count_humans(
            bot_id,
            self.app.voice_channel_id,
            guild.voice_states.values(),
        ));
    }

    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        if new.guild_id != Some(self.app.guild_id) {
            return;
        }
        if let Some(member) = &new.member {
            lock(&self.app.names).insert(new.user_id.get(), member_label(member));
        }
        self.reconcile(&ctx);
    }
}

impl Handler {
    fn reconcile(&self, ctx: &Context) {
        let bot_id = ctx.cache.current_user().id;
        let humans = {
            let Some(guild) = ctx.cache.guild(self.app.guild_id) else {
                return;
            };
            count_humans(
                bot_id,
                self.app.voice_channel_id,
                guild.voice_states.values(),
            )
        };
        self.app.want(humans);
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

async fn follow(
    app: Arc<App>,
    voice: Arc<Songbird>,
    http: Arc<Http>,
    cache: Arc<Cache>,
    mut wishes: watch::Receiver<Wish>,
) {
    let mut in_call = false;
    loop {
        let wish = *wishes.borrow_and_update();
        match action(wish, in_call) {
            Action::Join => in_call = start_recording(&app, &voice, &http).await,
            Action::Leave => {
                stop_recording(&app, &voice, &http, &cache).await;
                in_call = false;
            }
            Action::Wait => {}
        }
        if wish == Wish::Shutdown {
            return;
        }
        let retrying = wish == Wish::Occupied && !in_call;
        let next_wish = async {
            if retrying {
                tokio::time::timeout(RETRY_JOIN, wishes.changed())
                    .await
                    .unwrap_or(Ok(()))
            } else {
                wishes.changed().await
            }
        };
        tokio::select! {
            changed = next_wish => {
                if changed.is_err() {
                    return;
                }
            }
            () = app.dropped.notified(), if in_call => {
                warn!("me sacaron de la llamada, guardo y vuelvo a entrar si sigue habiendo gente");
                stop_recording(&app, &voice, &http, &cache).await;
                in_call = false;
            }
        }
    }
}

async fn start_recording(app: &Arc<App>, voice: &Songbird, http: &Http) -> bool {
    *lock(&app.recording) = Some(Recording::new(app.recordings_dir.clone(), unix_secs()));

    {
        let call_lock = voice.get_or_insert(app.guild_id);
        let mut call = call_lock.lock().await;
        call.remove_all_global_events();
        for event in [
            CoreEvent::SpeakingStateUpdate,
            CoreEvent::VoiceTick,
            CoreEvent::DriverDisconnect,
        ] {
            call.add_global_event(
                Event::Core(event),
                Receiver {
                    app: Arc::clone(app),
                },
            );
        }
    }

    match voice.join(app.guild_id, app.voice_channel_id).await {
        Ok(call_lock) => {
            let mut call = call_lock.lock().await;
            if let Err(err) = call.deafen(false).await {
                warn!("no pude habilitar la recepción de voz: {err}");
            }
            if let Err(err) = call.mute(true).await {
                warn!("no pude silenciar el envío: {err}");
            }
            info!("entré a General y estoy grabando");
            if let Err(err) = app.voice_channel_id.say(http, NOTICE).await {
                warn!("no pude avisar en el chat del canal que estoy grabando: {err}");
            }
            true
        }
        Err(err) => {
            *lock(&app.recording) = None;
            let _ = voice.remove(app.guild_id).await;
            error!("no pude entrar al canal de voz: {err}");
            false
        }
    }
}

async fn stop_recording(app: &App, voice: &Songbird, http: &Http, cache: &Cache) {
    let recording = lock(&app.recording).take();
    if let Err(err) = voice.remove(app.guild_id).await {
        warn!("al salir del canal: {err}");
    }
    let Some(recording) = recording else {
        return;
    };
    let finished = match tokio::task::spawn_blocking(move || recording.finish()).await {
        Ok(finished) => finished,
        Err(err) => {
            error!("la tarea que cierra los wav terminó mal: {err}");
            return;
        }
    };
    for lost in &finished.lost {
        error!("no pude cerrar una pista, queda afuera del manifiesto: {lost}");
    }
    if finished.tracks.is_empty() {
        info!(
            ticks_sin_voz = finished.silent_ticks,
            "el canal quedó vacío y no llegó audio"
        );
        return;
    }
    save_manifest(app, http, cache, finished).await;
}

async fn save_manifest(app: &App, http: &Http, cache: &Cache, finished: Finished) {
    let mut speakers = Vec::new();
    for track in finished.tracks {
        let name = match track.user_id {
            Some(user_id) => speaker_name(app, http, cache, user_id).await,
            None => format!("hablante {}", track.ssrc),
        };
        info!(hablante = %name, segundos = format!("{:.1}", track.seconds), "pista");
        speakers.push(Speaker {
            name,
            wav: track.wav,
            ranges: track.ranges,
        });
    }
    let count = speakers.len();
    match (Manifest { speakers }).write_atomic(&app.recordings_dir, finished.started) {
        Ok(path) => info!(
            hablantes = count,
            ticks_sin_voz = finished.silent_ticks,
            manifiesto = %path.display(),
            "reunión guardada"
        ),
        Err(err) => error!("no pude guardar el manifiesto: {err}"),
    }
}

#[async_trait]
impl VoiceEventHandler for Receiver {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::DriverDisconnect(data) = ctx {
            if let Some(reason) = data.reason {
                warn!("se cortó la conexión de voz: {reason:?}");
                self.app.dropped.notify_one();
            }
            return None;
        }
        let mut recording = lock(&self.app.recording);
        let recording = recording.as_mut()?;
        match ctx {
            EventContext::SpeakingStateUpdate(speaking) => {
                if let Some(user_id) = speaking.user_id {
                    if recording.identify(speaking.ssrc, user_id.0) {
                        info!(ssrc = speaking.ssrc, usuario = user_id.0, "hablante");
                    }
                }
            }
            EventContext::VoiceTick(tick) => {
                let first = !recording.heard();
                let voices = tick.speaking.iter().filter_map(|(ssrc, data)| {
                    data.decoded_voice.as_deref().map(|pcm| (*ssrc, pcm))
                });
                match recording.tick(voices) {
                    Ok(true) if first => info!("está llegando audio de la reunión"),
                    Ok(_) => {}
                    Err(err) => {
                        recording.write_errors += 1;
                        if recording.write_errors == 1 {
                            error!("no pude escribir el audio: {err}");
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }
}

async fn speaker_name(app: &App, http: &Http, cache: &Cache, user_id: u64) -> String {
    let id = UserId::new(user_id);
    if let Ok(Ok(member)) =
        tokio::time::timeout(NAME_LOOKUP, http.get_member(app.guild_id, id)).await
    {
        return member_label(&member);
    }
    if let Some(name) = lock(&app.names).get(&user_id) {
        return name.clone();
    }
    if let Some(user) = cache.user(id) {
        return user
            .global_name
            .clone()
            .unwrap_or_else(|| user.name.clone());
    }
    format!("usuario {user_id}")
}

fn member_label(member: &Member) -> String {
    if let Some(nick) = member.nick.as_deref().filter(|nick| !nick.is_empty()) {
        return nick.to_string();
    }
    if let Some(global) = member
        .user
        .global_name
        .as_deref()
        .filter(|name| !name.is_empty())
    {
        return global.to_string();
    }
    member.user.name.clone()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

    #[test]
    fn the_latest_head_count_wins_until_shutdown() {
        assert_eq!(next_wish(Wish::Empty, 2), Some(Wish::Occupied));
        assert_eq!(next_wish(Wish::Occupied, 1), None);
        assert_eq!(next_wish(Wish::Occupied, 0), Some(Wish::Empty));
        assert_eq!(next_wish(Wish::Shutdown, 3), None);
        assert_eq!(next_wish(Wish::Shutdown, 0), None);
    }

    #[test]
    fn joins_when_occupied_and_leaves_when_empty_or_shutting_down() {
        assert_eq!(action(Wish::Occupied, false), Action::Join);
        assert_eq!(action(Wish::Occupied, true), Action::Wait);
        assert_eq!(action(Wish::Empty, true), Action::Leave);
        assert_eq!(action(Wish::Empty, false), Action::Wait);
        assert_eq!(action(Wish::Shutdown, true), Action::Leave);
        assert_eq!(action(Wish::Shutdown, false), Action::Wait);
    }
}
