//! Client REST minimal pour l'API Mattermost v4.
//!
//! Seuls les points d'entrée nécessaires au client sont couverts :
//! utilisateur courant, équipes, canaux, messages, fils, envoi.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, LOCATION};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub nickname: String,
    /// Date de la dernière mise à jour de l'avatar (sert à invalider le cache).
    #[serde(default)]
    pub last_picture_update: i64,
    /// Préférences de notification (renseignées pour l'utilisateur courant) :
    /// `desktop` = all / mention / none, `channel`, `first_name`, `mention_keys`…
    #[serde(default, deserialize_with = "string_map")]
    pub notify_props: HashMap<String, String>,
    /// Vide si l'administrateur masque les adresses.
    #[serde(default)]
    pub email: String,
    /// Poste (« Développeur », « Support »…).
    #[serde(default)]
    pub position: String,
    /// Rôles système, ex. "system_user system_admin".
    #[serde(default)]
    pub roles: String,
    /// {useAutomaticTimezone, automaticTimezone, manualTimezone}
    #[serde(default)]
    pub timezone: serde_json::Value,
    /// Compte de bot (GitHub, GitLab, Jira…).
    #[serde(default)]
    pub is_bot: bool,
    /// Propriétés libres ; `customStatus` : statut personnalisé (JSON dans une chaîne).
    #[serde(default)]
    pub props: serde_json::Value,
    /// Compte désactivé (0 sinon).
    #[serde(default)]
    pub delete_at: i64,
}

const NAME_DEFAULT: u8 = 0;
const NAME_USERNAME: u8 = 1;
const NAME_NICKNAME: u8 = 2;
static NAME_FORMAT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(NAME_DEFAULT);

/// Format des noms affichés : "username", "nickname_full_name" ou
/// "full_name" (préférence `display_settings/name_format`).
pub fn set_name_format(format: &str) {
    let value = match format {
        "username" => NAME_USERNAME,
        "nickname_full_name" => NAME_NICKNAME,
        _ => NAME_DEFAULT,
    };
    NAME_FORMAT.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Statut personnalisé : emoji, texte et échéance.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct CustomStatus {
    #[serde(default)]
    pub emoji: String,
    #[serde(default)]
    pub text: String,
    /// "dont_clear", "thirty_minutes", "one_hour", "four_hours", "today",
    /// "this_week" ou "date_and_time".
    #[serde(default)]
    pub duration: String,
    /// Échéance (RFC 3339), vide pour « ne pas effacer ».
    #[serde(default)]
    pub expires_at: String,
}

impl CustomStatus {
    /// Échéance dépassée (le serveur ne l'efface pas toujours aussitôt).
    pub fn expired(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        if self.duration.is_empty() || self.duration == "dont_clear" {
            return false;
        }
        chrono::DateTime::parse_from_rfc3339(&self.expires_at).is_ok_and(|at| at < now)
    }
}

/// Désérialise un objet JSON en ne gardant que les valeurs textuelles
/// (certaines versions du serveur mettent des booléens dans `notify_props`).
fn string_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HashMap<String, String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(value
        .as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| match v {
                    serde_json::Value::String(s) => Some((k.clone(), s.clone())),
                    serde_json::Value::Bool(b) => Some((k.clone(), b.to_string())),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default())
}

impl User {
    pub fn is_system_admin(&self) -> bool {
        self.roles.split_whitespace().any(|r| r == "system_admin")
    }

    /// Fuseau horaire IANA de la personne (« Europe/Paris »), s'il est connu.
    pub fn time_zone(&self) -> Option<String> {
        let tz = &self.timezone;
        let get = |k: &str| tz.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let name = if get("useAutomaticTimezone") == "true" { get("automaticTimezone") } else { get("manualTimezone") };
        (!name.is_empty()).then_some(name)
    }

    /// Statut personnalisé en cours (rien s'il est vide ou échu).
    pub fn custom_status(&self) -> Option<CustomStatus> {
        let raw = self.props.get("customStatus")?;
        let status: CustomStatus = match raw {
            serde_json::Value::String(s) if !s.is_empty() => serde_json::from_str(s).ok()?,
            serde_json::Value::Object(_) => serde_json::from_value(raw.clone()).ok()?,
            _ => return None,
        };
        let empty = status.emoji.is_empty() && status.text.is_empty();
        (!empty && !status.expired(chrono::Utc::now())).then_some(status)
    }

    /// What a person is called, whatever name the lists show: first and last
    /// name, else the nickname. Empty when the server gives neither.
    pub fn real_name(&self) -> String {
        let full = format!("{} {}", self.first_name, self.last_name);
        match full.trim() {
            "" => self.nickname.clone(),
            full => full.to_string(),
        }
    }

    /// Nom affiché selon le format choisi (voir [`set_name_format`]) ; par
    /// défaut « Prénom Nom », sinon le pseudo, sinon le nom d'utilisateur.
    pub fn display_name(&self) -> String {
        let full = format!("{} {}", self.first_name, self.last_name);
        let full = full.trim();
        match NAME_FORMAT.load(std::sync::atomic::Ordering::Relaxed) {
            NAME_USERNAME => return self.username.clone(),
            NAME_NICKNAME if !self.nickname.is_empty() => return self.nickname.clone(),
            _ => {}
        }
        if !full.is_empty() {
            full.to_string()
        } else if !self.nickname.is_empty() {
            self.nickname.clone()
        } else {
            self.username.clone()
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Team {
    pub id: String,
    pub display_name: String,
    /// Description de l'équipe (modifiable par ses administrateurs).
    #[serde(default)]
    pub description: String,
    /// "O" : ouverte à tous, "I" : sur invitation.
    #[serde(default, rename = "type")]
    pub team_type: String,
    #[serde(default)]
    pub create_at: i64,
    /// Nom court (dans les liens : `/{name}/pl/{id}`).
    #[serde(default)]
    pub name: String,
    /// Date de mise à jour du logo de l'équipe (0 : pas de logo).
    #[serde(default)]
    pub last_team_icon_update: i64,
    /// Équipe que tout membre du serveur peut rejoindre.
    #[serde(default)]
    pub allow_open_invite: bool,
    /// Équipe supprimée (0 sinon).
    #[serde(default)]
    pub delete_at: i64,
}

/// Non-lus d'une équipe (pour les pastilles de la barre des équipes).
#[derive(Debug, Clone, Deserialize)]
pub struct TeamUnread {
    pub team_id: String,
    #[serde(default)]
    pub msg_count_root: i64,
    #[serde(default)]
    pub mention_count_root: i64,
    #[serde(default)]
    pub msg_count: i64,
    #[serde(default)]
    pub mention_count: i64,
}

/// Fichier joint à un message.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct FileInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub extension: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub has_preview_image: bool,
    /// Renseignés par la recherche de fichiers.
    #[serde(default)]
    pub post_id: String,
    #[serde(default)]
    pub channel_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub create_at: i64,
}

impl FileInfo {
    pub fn is_video(&self) -> bool {
        self.mime_type.starts_with("video/")
            || matches!(self.extension.to_lowercase().as_str(), "mp4" | "webm" | "mov" | "mkv" | "avi")
    }

    /// An animated GIF small enough to be shown whole in the message list
    /// (the server's preview of a GIF is a still JPEG of its first frame).
    pub fn plays_animated(&self) -> bool {
        const MAX_ANIMATED: i64 = 8 * 1024 * 1024;
        (self.mime_type == "image/gif" || self.extension.eq_ignore_ascii_case("gif")) && self.size <= MAX_ANIMATED
    }

    pub fn is_image(&self) -> bool {
        self.mime_type.starts_with("image/")
            || matches!(self.extension.to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    }

    /// « 12,4 Ko », « 3,1 Mo »…
    pub fn human_size(&self) -> String {
        human_size(self.size)
    }
}

pub fn human_size(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    let (value, unit) = if b < 1024.0 {
        return format!("{bytes} o");
    } else if b < 1024.0 * 1024.0 {
        (b / 1024.0, "Ko")
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        (b / 1024.0 / 1024.0, "Mo")
    } else {
        (b / 1024.0 / 1024.0 / 1024.0, "Go")
    };
    format!("{value:.1} {unit}").replace('.', ",")
}

#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub id: String,
    /// Équipe du canal (vide pour un message direct ou de groupe).
    #[serde(default)]
    pub team_id: String,
    /// "O" public, "P" privé, "D" message direct, "G" groupe.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    /// Objectif du canal (affiché sous son nom).
    #[serde(default)]
    pub purpose: String,
    /// En-tête du canal (Markdown, souvent des liens utiles).
    #[serde(default)]
    pub header: String,
    /// Nombre total de messages (réponses comprises), pour le calcul du
    /// non-lu sans fils réduits.
    #[serde(default)]
    pub total_msg_count: i64,
    /// Messages racine (hors réponses de fil), pour le calcul du non-lu.
    #[serde(default)]
    pub total_msg_count_root: i64,
    #[serde(default)]
    pub last_post_at: i64,
    #[serde(default)]
    pub last_root_post_at: i64,
    #[serde(default)]
    pub create_at: i64,
    #[serde(default)]
    pub delete_at: i64,
}

impl Channel {
    /// Clé de tri « récents », comme le client web (fils réduits activés) :
    /// dernier message racine, à défaut dernier message, à défaut création.
    pub fn recency(&self) -> i64 {
        let last = if self.last_root_post_at > 0 { self.last_root_post_at } else { self.last_post_at };
        last.max(self.create_at)
    }
    pub fn is_direct(&self) -> bool {
        self.kind == "D"
    }
    pub fn is_group(&self) -> bool {
        self.kind == "G"
    }
    /// Pour un message direct, l'identifiant de l'autre participant
    /// (le nom du canal est de la forme `idA__idB`).
    pub fn direct_partner(&self, me: &str) -> Option<String> {
        if !self.is_direct() {
            return None;
        }
        self.name
            .split("__")
            .find(|id| *id != me)
            .or(Some(me)) // message à soi-même
            .map(str::to_string)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChannelMember {
    pub channel_id: String,
    /// Dernière lecture du canal (ms) : sert à placer la ligne « Nouveaux messages ».
    #[serde(default)]
    pub last_viewed_at: i64,
    #[serde(default)]
    pub msg_count: i64,
    #[serde(default)]
    pub msg_count_root: i64,
    #[serde(default)]
    pub mention_count: i64,
    #[serde(default)]
    pub mention_count_root: i64,
    #[serde(default)]
    pub notify_props: NotifyProps,
}

impl ChannelMember {
    /// Canal en sourdine : il ne passe en « non lu » que sur mention.
    pub fn is_muted(&self) -> bool {
        self.notify_props.mark_unread == "mention"
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NotifyProps {
    #[serde(default)]
    pub mark_unread: String,
    /// Niveau de notification de bureau pour ce canal :
    /// "default" (celui de l'utilisateur), "all", "mention" ou "none".
    #[serde(default)]
    pub desktop: String,
    /// Ignorer @channel, @here et @all : "default", "on" ou "off".
    #[serde(default)]
    pub ignore_channel_mentions: String,
    /// Suivre automatiquement les nouveaux fils du canal : "on" ou "off".
    #[serde(default)]
    pub channel_auto_follow_threads: String,
}

/// Catégorie de la barre latérale (Favoris, Canaux, Messages directs,
/// catégories personnelles), telle que l'utilisateur l'a configurée.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SidebarCategory {
    pub id: String,
    /// "favorites", "channels", "direct_messages", "custom" ou "managed".
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub display_name: String,
    /// "" (défaut), "alpha", "recent" ou "manual".
    #[serde(default)]
    pub sorting: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub channel_ids: Vec<String>,
    /// Champs non utilisés ici (user_id, team_id, sort_order…), conservés
    /// tels quels pour les renvoyer intacts lors d'une mise à jour.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct OrderedCategories {
    #[serde(default)]
    categories: Vec<SidebarCategory>,
    #[serde(default)]
    order: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Preference {
    #[serde(default)]
    pub user_id: String,
    pub category: String,
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserStatus {
    pub user_id: String,
    /// "online", "away", "dnd" ou "offline".
    pub status: String,
    /// Fin de « Ne pas déranger » (secondes Unix), 0 sans échéance.
    #[serde(default)]
    pub dnd_end_time: i64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Reaction {
    pub user_id: String,
    pub emoji_name: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PostMetadata {
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub files: Vec<FileInfo>,
    /// Aperçus de liens préparés par le serveur (voir `rich.rs`).
    #[serde(default)]
    pub embeds: serde_json::Value,
    /// Dimensions des images citées : url → {width, height, format}.
    #[serde(default)]
    pub images: HashMap<String, serde_json::Value>,
    /// Emojis personnalisés utilisés dans le message ou ses réactions.
    #[serde(default)]
    pub emojis: Vec<CustomEmoji>,
}

/// Emoji propre au serveur (image téléversée par un utilisateur).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct CustomEmoji {
    pub id: String,
    pub name: String,
}

/// Signet d'un canal : lien ou fichier affiché sous l'en-tête.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Bookmark {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    /// "link" ou "file".
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub link_url: String,
    #[serde(default)]
    pub emoji: String,
    #[serde(default)]
    pub sort_order: i64,
    /// Fichier joint (signet de type « file »).
    #[serde(default)]
    pub file: Option<FileInfo>,
}

/// Fil suivi par l'utilisateur (vue « Fils de discussion »).
#[derive(Debug, Clone, Deserialize)]
pub struct UserThread {
    pub id: String,
    #[serde(default)]
    pub reply_count: i64,
    #[serde(default)]
    pub last_reply_at: i64,
    #[serde(default)]
    pub unread_replies: i64,
    #[serde(default)]
    pub unread_mentions: i64,
    /// Participants (avec `extended=true`).
    #[serde(default)]
    pub participants: Vec<User>,
    /// Message racine du fil.
    pub post: Post,
}

/// Suggestion d'une commande « / » (format du serveur, en majuscules).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CommandSuggestion {
    #[serde(rename = "Complete")]
    pub complete: String,
    #[serde(rename = "Suggestion")]
    pub suggestion: String,
    #[serde(rename = "Hint")]
    pub hint: String,
    #[serde(rename = "Description")]
    pub description: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Post {
    pub id: String,
    pub create_at: i64,
    #[serde(default)]
    pub edit_at: i64,
    #[serde(default)]
    pub delete_at: i64,
    pub user_id: String,
    pub channel_id: String,
    #[serde(default)]
    pub root_id: String,
    #[serde(default)]
    pub message: String,
    /// Vide pour un message normal, "system_*" pour les messages système.
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub reply_count: i64,
    #[serde(default)]
    pub is_pinned: bool,
    /// Fil suivi par l'utilisateur (fils réduits), si le serveur le dit.
    #[serde(default)]
    pub is_following: Option<bool>,
    #[serde(default)]
    pub update_at: i64,
    #[serde(default)]
    pub metadata: PostMetadata,
    /// Propriétés libres (`from_webhook`, `attachments`…).
    #[serde(default)]
    pub props: serde_json::Value,
    /// Identifiant provisoire donné à l'envoi, renvoyé par le serveur : relie
    /// le message affiché tout de suite au vrai.
    #[serde(default)]
    pub pending_post_id: String,
}

impl Post {
    /// Message d'un bot ou d'une intégration.
    /// Message d'un bot, d'un plugin (GitHub, GitLab, Jira…) ou d'une intégration.
    /// Le plugin GitHub poste par l'API des plugins : `from_plugin`, et des
    /// types de message à lui (`custom_git_pr`…), pas forcément `from_bot`.
    pub fn is_bot_post(&self) -> bool {
        self.prop_flag("from_bot")
            || self.prop_flag("from_plugin")
            || self.is_webhook_post()
            || self.kind.starts_with("custom_")
    }

    pub fn is_webhook_post(&self) -> bool {
        self.prop_flag("from_webhook")
    }

    /// Propriété vraie, écrite "true" ou true selon qui a créé le message.
    pub(crate) fn prop_flag(&self, key: &str) -> bool {
        match self.props.get(key) {
            Some(serde_json::Value::Bool(b)) => *b,
            Some(serde_json::Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    pub fn is_system(&self) -> bool {
        self.kind.starts_with("system_")
    }
    pub fn is_reply(&self) -> bool {
        !self.root_id.is_empty()
    }
}

/// Forme renvoyée par les points d'entrée de liste de messages.
#[derive(Debug, Deserialize)]
struct PostList {
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    posts: HashMap<String, Post>,
}

impl PostList {
    /// Messages dans l'ordre donné par le serveur, sinon du plus récent au plus ancien.
    fn into_newest_first(mut self) -> Vec<Post> {
        let mut out: Vec<Post> = self.order.iter().filter_map(|id| self.posts.remove(id)).collect();
        if out.is_empty() {
            out = self.posts.into_values().collect();
            out.sort_by_key(|x| std::cmp::Reverse(x.create_at));
        }
        out
    }

    /// Messages du plus ancien au plus récent.
    fn into_chronological(mut self) -> Vec<Post> {
        let mut out: Vec<Post> = self.order.iter().filter_map(|id| self.posts.remove(id)).collect();
        out.sort_by_key(|p| p.create_at);
        out
    }
}

/// Jeton refusé par le serveur (HTTP 401) : la session a expiré.
#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("errors.token_rejected"))
    }
}

impl std::error::Error for Unauthorized {}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    /// Same headers as `http`, but a redirect is handed back instead of
    /// being followed: `image_at` decides at each hop who gets the token.
    direct: reqwest::Client,
    /// No token, for what lives outside the server (pictures of link
    /// previews and of messages): the token must never leave the server. It
    /// follows no redirect either, and never reaches this machine by name.
    plain: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    pub fn new(server_url: &str, token: &str) -> Result<Self> {
        let mut headers = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .with_context(|| t!("errors.invalid_token").to_string())?;
        auth.set_sensitive(true);
        headers.insert(AUTHORIZATION, auth);
        headers.insert("X-Requested-With", HeaderValue::from_static("XMLHttpRequest"));

        let http = reqwest::Client::builder()
            .default_headers(headers.clone())
            .user_agent(concat!("matterfew/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()?;

        let direct = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent(concat!("matterfew/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()?;

        let plain = reqwest::Client::builder()
            .user_agent(concat!("matterfew/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(NoLocalAddress))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()?;

        Ok(Self { http, direct, plain, base: server_url.trim_end_matches('/').to_string(), token: token.to_string() })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// URL WebSocket dérivée de l'URL du serveur (http → ws, https → wss).
    pub fn websocket_url(&self) -> String {
        let ws = if let Some(rest) = self.base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            format!("wss://{}", self.base)
        };
        format!("{ws}/api/v4/websocket")
    }

    /// URL WebSocket « fiable » : en redonnant l'identifiant de connexion et
    /// le prochain numéro attendu, le serveur rejoue les événements manqués.
    pub fn websocket_resume_url(&self, connection_id: &str, next_seq: u64) -> String {
        if connection_id.is_empty() {
            self.websocket_url()
        } else {
            format!("{}?connection_id={connection_id}&sequence_number={next_seq}", self.websocket_url())
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v4{}", self.base, path)
    }

    async fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let resp = self.http.get(self.url(path)).send().await.map_err(|e| network_error(&self.base, e))?;
        Self::decode(resp, path).await
    }

    async fn put<B: Serialize + ?Sized, T: for<'de> Deserialize<'de>>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self.http.put(self.url(path)).json(body).send().await.map_err(|e| network_error(&self.base, e))?;
        Self::decode(resp, path).await
    }

    async fn post<B: Serialize + ?Sized, T: for<'de> Deserialize<'de>>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self.http.post(self.url(path)).json(body).send().await.map_err(|e| network_error(&self.base, e))?;
        Self::decode(resp, path).await
    }

    async fn decode<T: for<'de> Deserialize<'de>>(resp: reqwest::Response, path: &str) -> Result<T> {
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            anyhow::bail!(Unauthorized);
        }
        if !status.is_success() {
            // Mattermost renvoie {"message": "..."} en cas d'erreur.
            let body = resp.text().await.unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
                .unwrap_or(body);
            anyhow::bail!("{}", t!("errors.http_message", what = path, status = status, message = msg));
        }
        resp.json::<T>().await.with_context(|| t!("errors.unreadable_response", what = path).to_string())
    }

    pub async fn me(&self) -> Result<User> {
        self.get("/users/me").await
    }

    pub async fn my_teams(&self) -> Result<Vec<Team>> {
        self.get("/users/me/teams").await
    }

    pub async fn my_channels(&self, team_id: &str) -> Result<Vec<Channel>> {
        self.get(&format!("/users/me/teams/{team_id}/channels")).await
    }

    pub async fn my_channel_members(&self, team_id: &str) -> Result<Vec<ChannelMember>> {
        self.get(&format!("/users/me/teams/{team_id}/channels/members")).await
    }

    pub async fn channel(&self, channel_id: &str) -> Result<Channel> {
        self.get(&format!("/channels/{channel_id}")).await
    }

    /// Profils par identifiants, par lots de 100 (limite du serveur).
    pub async fn users_by_ids(&self, ids: &[String]) -> Result<Vec<User>> {
        let mut users = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let mut part: Vec<User> = self.post("/users/ids", chunk).await?;
            users.append(&mut part);
        }
        Ok(users)
    }

    /// Configuration publique du serveur (fils réduits, brouillons…).
    pub async fn client_config(&self) -> Result<HashMap<String, String>> {
        self.get("/config/client?format=old").await
    }

    /// Derniers messages d'un canal. Avec les fils réduits, seulement les
    /// messages racine (les réponses sont dans les fils).
    pub async fn channel_posts(&self, channel_id: &str, per_page: u32, crt: bool) -> Result<Vec<Post>> {
        let list: PostList = self
            .get(&format!("/channels/{channel_id}/posts?page=0&per_page={per_page}&collapsedThreads={crt}"))
            .await?;
        Ok(list.into_chronological())
    }

    /// Une page de l'historique d'un canal, réponses comprises (page 0 : les
    /// plus récents), dans l'ordre chronologique.
    pub async fn channel_posts_page(&self, channel_id: &str, page: u32, per_page: u32) -> Result<Vec<Post>> {
        let list: PostList = self
            .get(&format!("/channels/{channel_id}/posts?page={page}&per_page={per_page}&collapsedThreads=false"))
            .await?;
        Ok(list.into_chronological())
    }

    /// Messages créés, modifiés ou supprimés depuis `since` (ms) : sert à
    /// rattraper ce qui a été manqué pendant une coupure.
    pub async fn channel_posts_since(&self, channel_id: &str, since: i64, crt: bool) -> Result<Vec<Post>> {
        let list: PostList =
            self.get(&format!("/channels/{channel_id}/posts?since={since}&collapsedThreads={crt}")).await?;
        // `order` peut omettre les messages supprimés : on prend tout.
        let mut posts: Vec<Post> = list.posts.into_values().collect();
        posts.sort_by_key(|p| p.create_at);
        Ok(posts)
    }

    /// Message racine + toutes ses réponses.
    pub async fn thread(&self, root_id: &str) -> Result<Vec<Post>> {
        let list: PostList = self.get(&format!("/posts/{root_id}/thread")).await?;
        Ok(list.into_chronological())
    }

    pub async fn create_post(
        &self,
        channel_id: &str,
        root_id: &str,
        message: &str,
        file_ids: &[String],
        pending_post_id: &str,
    ) -> Result<Post> {
        #[derive(Serialize)]
        struct NewPost<'a> {
            channel_id: &'a str,
            root_id: &'a str,
            message: &'a str,
            file_ids: &'a [String],
            pending_post_id: &'a str,
        }
        self.post("/posts", &NewPost { channel_id, root_id, message, file_ids, pending_post_id }).await
    }

    pub async fn team_unreads(&self) -> Result<Vec<TeamUnread>> {
        self.get("/users/me/teams/unread").await
    }

    pub async fn team_image(&self, team_id: &str, last_update: i64) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/teams/{team_id}/image?_={last_update}")).await
    }

    /// Aperçu d'une image jointe (JPEG réduit, généré par le serveur).
    pub async fn file_preview(&self, file_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/files/{file_id}/preview")).await
    }

    /// Miniature (petite image carrée générée par le serveur).
    pub async fn file_thumbnail(&self, file_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/files/{file_id}/thumbnail")).await
    }

    /// Recherche de fichiers dans une équipe (syntaxe `in:`, `from:`…), les plus récents d'abord.
    pub async fn search_files(&self, team_id: &str, terms: &str) -> Result<Vec<FileInfo>> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            order: Vec<String>,
            #[serde(default)]
            file_infos: HashMap<String, FileInfo>,
        }
        let offset = chrono::Local::now().offset().local_minus_utc();
        let body = serde_json::json!({
            "terms": terms,
            "is_or_search": false,
            "time_zone_offset": offset,
            "include_deleted_channels": false,
            "page": 0,
            "per_page": 100
        });
        let mut list: List = self.post(&format!("/teams/{team_id}/files/search"), &body).await?;
        let mut out: Vec<FileInfo> = list.order.iter().filter_map(|id| list.file_infos.remove(id)).collect();
        if out.is_empty() {
            out = list.file_infos.into_values().collect();
        }
        out.sort_by_key(|x| std::cmp::Reverse(x.create_at));
        Ok(out)
    }

    /// Fichier joint complet.
    pub async fn file_content(&self, file_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/files/{file_id}")).await
    }

    /// Envoie un fichier dans un canal ; renvoie sa description (dont l'id
    /// à joindre au message).
    /// Envoie un fichier ; `sent` compte les octets transmis (progression).
    pub async fn upload_file(
        &self,
        channel_id: &str,
        path: &std::path::Path,
        sent: Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<FileInfo> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| t!("files.default_name").to_string());
        let bytes =
            tokio::fs::read(path).await.with_context(|| t!("errors.read_file", path = path.display()).to_string())?;
        // Morceaux de 64 Kio, comptés au fur et à mesure qu'ils partent.
        let total = bytes.len() as u64;
        let chunks: Vec<Vec<u8>> = bytes.chunks(64 * 1024).map(<[u8]>::to_vec).collect();
        let stream = futures::stream::iter(chunks.into_iter().map(move |chunk| {
            sent.fetch_add(chunk.len() as u64, std::sync::atomic::Ordering::Relaxed);
            Ok::<_, std::io::Error>(chunk)
        }));
        let part =
            reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), total).file_name(name);
        let form = reqwest::multipart::Form::new().text("channel_id", channel_id.to_string()).part("files", part);
        let resp = self
            .http
            .post(self.url("/files"))
            // Les gros fichiers peuvent prendre du temps.
            .timeout(std::time::Duration::from_secs(600))
            .multipart(form)
            .send()
            .await
            .map_err(|e| network_error(&self.base, e))?;
        #[derive(Deserialize)]
        struct Uploaded {
            file_infos: Vec<FileInfo>,
        }
        let uploaded: Uploaded = Self::decode(resp, "/files").await?;
        uploaded.file_infos.into_iter().next().with_context(|| t!("errors.no_file_returned").to_string())
    }

    /// A picture at a full address, 15 MB at most. Whoever wrote the message
    /// chose that address, so every hop is decided here: the token goes to
    /// the Mattermost server alone (its image proxy, its files), and anything
    /// else is asked without it and must not be this machine or its link.
    pub async fn image_at(&self, url: &str) -> Result<Vec<u8>> {
        const MAX: usize = 15 * 1024 * 1024;
        const REDIRECTS: usize = 10;
        let server = match reqwest::Url::parse(&self.base) {
            Ok(base) => format!("{}/", base.as_str().trim_end_matches('/')),
            Err(_) => format!("{}/", self.base),
        };
        let mut at = reqwest::Url::parse(url).with_context(|| format!("unreadable address: {url}"))?;
        let mut redirects = 0;
        let resp = loop {
            anyhow::ensure!(matches!(at.scheme(), "http" | "https"), "not a web address: {at}");
            let on_server = at.as_str().starts_with(&server);
            anyhow::ensure!(on_server || !names_local_address(&at), "local address refused: {at}");
            let http = if on_server { &self.direct } else { &self.plain };
            let resp = http.get(at.clone()).send().await.map_err(|e| network_error(&self.base, e))?;
            let to = resp.headers().get(LOCATION).and_then(|to| to.to_str().ok());
            let Some(to) = to.filter(|_| resp.status().is_redirection()) else {
                break resp;
            };
            redirects += 1;
            anyhow::ensure!(redirects <= REDIRECTS, "too many redirects from {url}");
            at = at.join(to).with_context(|| format!("unreadable redirect: {to}"))?;
        };
        if !resp.status().is_success() {
            anyhow::bail!("{}", t!("errors.http", what = url, status = resp.status()));
        }
        if resp.content_length().is_some_and(|n| n as usize > MAX) {
            anyhow::bail!("{}", t!("errors.image_too_large", url = url));
        }
        // Read in chunks, to stop as soon as the limit is passed even when
        // the server announced no size.
        let mut resp = resp;
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            bytes.extend_from_slice(&chunk);
            anyhow::ensure!(bytes.len() <= MAX, "{}", t!("errors.image_too_large", url = url));
        }
        Ok(bytes)
    }

    pub async fn emoji_image(&self, emoji_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/emoji/{emoji_id}/image")).await
    }

    async fn get_query<T: for<'de> Deserialize<'de>>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let resp = self.http.get(self.url(path)).query(query).send().await.map_err(|e| network_error(&self.base, e))?;
        Self::decode(resp, path).await
    }

    /// Personnes dont le nom commence par `name` (membres du canal d'abord).
    pub async fn autocomplete_users(&self, team_id: &str, channel_id: &str, name: &str) -> Result<Vec<User>> {
        #[derive(Deserialize)]
        struct Found {
            #[serde(default)]
            users: Vec<User>,
            #[serde(default)]
            out_of_channel: Vec<User>,
        }
        let found: Found = self
            .get_query(
                "/users/autocomplete",
                &[("in_team", team_id), ("in_channel", channel_id), ("name", name), ("limit", "20")],
            )
            .await?;
        Ok(found.users.into_iter().chain(found.out_of_channel).collect())
    }

    pub async fn autocomplete_channels(&self, team_id: &str, name: &str) -> Result<Vec<Channel>> {
        self.get_query(&format!("/teams/{team_id}/channels/autocomplete"), &[("name", name)]).await
    }

    pub async fn autocomplete_emoji(&self, name: &str) -> Result<Vec<CustomEmoji>> {
        self.get_query("/emoji/autocomplete", &[("name", name)]).await
    }

    pub async fn command_suggestions(
        &self,
        team_id: &str,
        channel_id: &str,
        root_id: &str,
        input: &str,
    ) -> Result<Vec<CommandSuggestion>> {
        self.get_query(
            &format!("/teams/{team_id}/commands/autocomplete_suggestions"),
            &[("user_input", input), ("team_id", team_id), ("channel_id", channel_id), ("root_id", root_id)],
        )
        .await
    }

    /// Exécute une commande « / » (comme si on l'envoyait dans le client web).
    pub async fn execute_command(&self, channel_id: &str, team_id: &str, root_id: &str, command: &str) -> Result<()> {
        let body = serde_json::json!({
            "command": command, "channel_id": channel_id, "team_id": team_id, "root_id": root_id
        });
        self.send_json(reqwest::Method::POST, "/commands/execute", Some(&body)).await
    }

    /// Messages épinglés d'un canal, du plus récent au plus ancien.
    pub async fn pinned_posts(&self, channel_id: &str) -> Result<Vec<Post>> {
        let list: PostList = self.get(&format!("/channels/{channel_id}/pinned")).await?;
        Ok(list.into_newest_first())
    }

    /// Messages enregistrés par l'utilisateur, du plus récent au plus ancien.
    pub async fn saved_posts(&self, user_id: &str) -> Result<Vec<Post>> {
        let list: PostList = self.get(&format!("/users/{user_id}/posts/flagged?page=0&per_page=60")).await?;
        Ok(list.into_newest_first())
    }

    /// Recherche dans les messages d'une équipe (syntaxe Mattermost : `from:`,
    /// `in:`, guillemets…), du plus récent au plus ancien.
    pub async fn search_posts(&self, team_id: &str, terms: &str) -> Result<Vec<Post>> {
        let offset = chrono::Local::now().offset().local_minus_utc();
        let body = serde_json::json!({
            "terms": terms,
            "is_or_search": false,
            "time_zone_offset": offset,
            "include_deleted_channels": false,
            "page": 0,
            "per_page": 60
        });
        let list: PostList = self.post(&format!("/teams/{team_id}/posts/search"), &body).await?;
        Ok(list.into_newest_first())
    }

    /// Membres d'un canal (200 au plus), administrateurs du canal, et nombre total.
    pub async fn channel_users(&self, channel_id: &str) -> Result<(Vec<User>, Vec<String>, i64)> {
        #[derive(Deserialize)]
        struct Stats {
            #[serde(default)]
            member_count: i64,
        }
        #[derive(Deserialize)]
        struct Membership {
            user_id: String,
            #[serde(default)]
            roles: String,
            #[serde(default)]
            scheme_admin: bool,
        }
        let users_path = format!("/users?in_channel={channel_id}&page=0&per_page=200");
        let members_path = format!("/channels/{channel_id}/members?page=0&per_page=200");
        let stats_path = format!("/channels/{channel_id}/stats");
        let (users, members, stats): (Vec<User>, Vec<Membership>, Stats) =
            tokio::try_join!(self.get(&users_path), self.get(&members_path), self.get(&stats_path))?;
        let admins = members
            .into_iter()
            .filter(|m| m.scheme_admin || m.roles.split_whitespace().any(|r| r == "channel_admin"))
            .map(|m| m.user_id)
            .collect();
        let total = stats.member_count.max(users.len() as i64);
        Ok((users, admins, total))
    }

    /// Nombre de membres de l'équipe (total, actifs).
    pub async fn team_stats(&self, team_id: &str) -> Result<(i64, i64)> {
        #[derive(Deserialize)]
        struct Stats {
            #[serde(default)]
            total_member_count: i64,
            #[serde(default)]
            active_member_count: i64,
        }
        let s: Stats = self.get(&format!("/teams/{team_id}/stats")).await?;
        Ok((s.total_member_count, s.active_member_count))
    }

    /// L'utilisateur administre-t-il cette équipe ?
    pub async fn is_team_admin(&self, team_id: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Member {
            #[serde(default)]
            roles: String,
            #[serde(default)]
            scheme_admin: bool,
        }
        let m: Member = self.get(&format!("/teams/{team_id}/members/me")).await?;
        Ok(m.scheme_admin || m.roles.split_whitespace().any(|r| r == "team_admin"))
    }

    /// Modifie la description (« purpose ») et l'en-tête d'un canal.
    pub async fn patch_channel(&self, channel_id: &str, purpose: &str, header: &str) -> Result<Channel> {
        self.put(&format!("/channels/{channel_id}/patch"), &serde_json::json!({ "purpose": purpose, "header": header }))
            .await
    }

    /// Modifie des champs d'un canal (nom affiché, nom dans les liens…).
    pub async fn patch_channel_fields(&self, channel_id: &str, fields: &serde_json::Value) -> Result<Channel> {
        self.put(&format!("/channels/{channel_id}/patch"), fields).await
    }

    /// Signets d'un canal (serveur ≥ 9.5).
    pub async fn bookmarks(&self, channel_id: &str) -> Result<Vec<Bookmark>> {
        let mut list: Vec<Bookmark> = self.get(&format!("/channels/{channel_id}/bookmarks")).await?;
        list.sort_by_key(|b| b.sort_order);
        Ok(list)
    }

    pub async fn add_bookmark(&self, channel_id: &str, title: &str, url: &str) -> Result<Bookmark> {
        let body = serde_json::json!({ "display_name": title, "link_url": url, "type": "link" });
        self.post(&format!("/channels/{channel_id}/bookmarks"), &body).await
    }

    pub async fn delete_bookmark(&self, channel_id: &str, bookmark_id: &str) -> Result<()> {
        let path = format!("/channels/{channel_id}/bookmarks/{bookmark_id}");
        self.send_json::<()>(reqwest::Method::DELETE, &path, None).await
    }

    /// Canal public converti en privé (irréversible sans administrateur système).
    pub async fn make_channel_private(&self, channel_id: &str) -> Result<Channel> {
        self.put(&format!("/channels/{channel_id}/privacy"), &serde_json::json!({ "privacy": "P" })).await
    }

    pub async fn archive_channel(&self, channel_id: &str) -> Result<()> {
        self.send_json::<()>(reqwest::Method::DELETE, &format!("/channels/{channel_id}"), None).await
    }

    pub async fn unarchive_channel(&self, channel_id: &str) -> Result<Channel> {
        self.post(&format!("/channels/{channel_id}/restore"), &serde_json::json!({})).await
    }

    /// Administrateur du canal ou simple membre.
    pub async fn set_channel_admin(&self, channel_id: &str, user_id: &str, admin: bool) -> Result<()> {
        let body = serde_json::json!({ "scheme_admin": admin, "scheme_user": true });
        let path = format!("/channels/{channel_id}/members/{user_id}/schemeRoles");
        self.send_json(reqwest::Method::PUT, &path, Some(&body)).await
    }

    pub async fn delete_category(&self, team_id: &str, category_id: &str) -> Result<()> {
        let path = format!("/users/me/teams/{team_id}/channels/categories/{category_id}");
        self.send_json::<()>(reqwest::Method::DELETE, &path, None).await
    }

    /// Équipes que l'on peut voir (pour un utilisateur : les équipes ouvertes).
    pub async fn listed_teams(&self) -> Result<Vec<Team>> {
        self.get_query("/teams", &[("per_page", "200")]).await
    }

    pub async fn team(&self, team_id: &str) -> Result<Team> {
        self.get(&format!("/teams/{team_id}")).await
    }

    pub async fn join_team(&self, team_id: &str, user_id: &str) -> Result<()> {
        let body = serde_json::json!({ "team_id": team_id, "user_id": user_id });
        let _: serde_json::Value = self.post(&format!("/teams/{team_id}/members"), &body).await?;
        Ok(())
    }

    pub async fn leave_team(&self, team_id: &str, user_id: &str) -> Result<()> {
        self.send_json::<()>(reqwest::Method::DELETE, &format!("/teams/{team_id}/members/{user_id}"), None).await
    }

    /// Nom, description et ouverture d'une équipe.
    pub async fn patch_team(&self, team_id: &str, fields: &serde_json::Value) -> Result<Team> {
        self.put(&format!("/teams/{team_id}/patch"), fields).await
    }

    pub async fn patch_team_description(&self, team_id: &str, description: &str) -> Result<Team> {
        self.put(&format!("/teams/{team_id}/patch"), &serde_json::json!({ "description": description })).await
    }

    /// Personnes de l'équipe qui ne sont pas encore dans le canal.
    pub async fn users_not_in_channel(&self, team_id: &str, channel_id: &str, name: &str) -> Result<Vec<User>> {
        #[derive(Deserialize)]
        struct Found {
            #[serde(default)]
            out_of_channel: Vec<User>,
        }
        let found: Found = self
            .get_query(
                "/users/autocomplete",
                &[("in_team", team_id), ("in_channel", channel_id), ("name", name), ("limit", "25")],
            )
            .await?;
        Ok(found.out_of_channel)
    }

    pub async fn add_channel_member(&self, channel_id: &str, user_id: &str) -> Result<()> {
        let _: serde_json::Value =
            self.post(&format!("/channels/{channel_id}/members"), &serde_json::json!({ "user_id": user_id })).await?;
        Ok(())
    }

    /// Configuration complète du serveur (administrateurs seulement).
    pub async fn admin_config(&self) -> Result<serde_json::Value> {
        self.get("/config").await
    }

    /// Crée un canal (public « O » ou privé « P »).
    pub async fn create_channel(
        &self,
        team_id: &str,
        name: &str,
        display_name: &str,
        purpose: &str,
        private: bool,
    ) -> Result<Channel> {
        let body = serde_json::json!({
            "team_id": team_id,
            "name": name,
            "display_name": display_name,
            "purpose": purpose,
            "type": if private { "P" } else { "O" },
        });
        self.post("/channels", &body).await
    }

    /// Crée une catégorie personnelle de la barre latérale.
    pub async fn create_category(&self, user_id: &str, team_id: &str, name: &str) -> Result<()> {
        let body = serde_json::json!({
            "user_id": user_id, "team_id": team_id, "display_name": name, "type": "custom", "channel_ids": []
        });
        let _: serde_json::Value =
            self.post(&format!("/users/{user_id}/teams/{team_id}/channels/categories"), &body).await?;
        Ok(())
    }

    /// Invite des personnes dans l'équipe par courriel.
    pub async fn invite_by_email(&self, team_id: &str, emails: &[String]) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/teams/{team_id}/invite/email"), &emails).await?;
        Ok(())
    }

    pub async fn post_by_id(&self, post_id: &str) -> Result<Post> {
        self.get(&format!("/posts/{post_id}")).await
    }

    pub async fn team_by_name(&self, name: &str) -> Result<Team> {
        self.get(&format!("/teams/name/{name}")).await
    }

    pub async fn channel_by_name(&self, team_id: &str, name: &str) -> Result<Channel> {
        self.get(&format!("/teams/{team_id}/channels/name/{name}")).await
    }

    /// Équipe d'un canal (vide pour un message direct).
    pub async fn channel_team(&self, channel_id: &str) -> Result<String> {
        let v: serde_json::Value = self.get(&format!("/channels/{channel_id}")).await?;
        Ok(v.get("team_id").and_then(|t| t.as_str()).unwrap_or_default().to_string())
    }

    /// Suivre ou ne plus suivre un fil.
    pub async fn set_thread_following(&self, user_id: &str, team_id: &str, root_id: &str, follow: bool) -> Result<()> {
        let path = format!("/users/{user_id}/teams/{team_id}/threads/{root_id}/following");
        let method = if follow { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send_json::<()>(method, &path, None).await
    }

    /// Rappel sur un message (« Me le rappeler »), `at` en secondes Unix.
    pub async fn set_reminder(&self, user_id: &str, post_id: &str, at: i64) -> Result<()> {
        let body = serde_json::json!({ "target_time": at });
        self.send_json(reqwest::Method::POST, &format!("/users/{user_id}/posts/{post_id}/reminder"), Some(&body)).await
    }

    pub async fn user_by_username(&self, username: &str) -> Result<User> {
        self.get(&format!("/users/username/{username}")).await
    }

    /// Préférences de notification d'un canal (seuls les champs donnés changent).
    pub async fn set_channel_notify_props(
        &self,
        channel_id: &str,
        user_id: &str,
        props: &HashMap<&str, String>,
    ) -> Result<()> {
        let mut body = serde_json::json!({ "channel_id": channel_id, "user_id": user_id });
        for (k, v) in props {
            body[*k] = serde_json::Value::String(v.clone());
        }
        let path = format!("/channels/{channel_id}/members/{user_id}/notify_props");
        self.send_json(reqwest::Method::PUT, &path, Some(&body)).await
    }

    /// Canaux publics de l'équipe (`archived` : les canaux archivés), par pages.
    pub async fn team_channels(&self, team_id: &str, archived: bool) -> Result<Vec<Channel>> {
        let mut all = Vec::new();
        for page in 0..10 {
            let path = if archived {
                format!("/teams/{team_id}/channels/deleted?page={page}&per_page=200")
            } else {
                format!("/teams/{team_id}/channels?page={page}&per_page=200")
            };
            let list: Vec<Channel> = self.get(&path).await?;
            let last = list.len() < 200;
            all.extend(list);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// Recherche de personnes dans tout le serveur (comptes actifs).
    pub async fn search_users(&self, term: &str) -> Result<Vec<User>> {
        let body = serde_json::json!({ "term": term, "allow_inactive": false, "limit": 40 });
        self.post("/users/search", &body).await
    }

    /// Message de groupe (3 à 8 personnes, soi compris), créé s'il n'existe pas.
    pub async fn group_channel(&self, user_ids: &[String]) -> Result<Channel> {
        self.post("/channels/group", user_ids).await
    }

    pub async fn set_custom_status(&self, status: &CustomStatus) -> Result<()> {
        self.send_json(reqwest::Method::PUT, "/users/me/status/custom", Some(status)).await
    }

    pub async fn clear_custom_status(&self) -> Result<()> {
        self.send_json::<()>(reqwest::Method::DELETE, "/users/me/status/custom", None).await
    }

    /// Tous les fils suivis d'une équipe marqués comme lus.
    pub async fn mark_all_threads_read(&self, user_id: &str, team_id: &str) -> Result<()> {
        let path = format!("/users/{user_id}/teams/{team_id}/threads/read");
        self.send_json::<()>(reqwest::Method::PUT, &path, None).await
    }

    /// Fils suivis dans une équipe, les plus récemment actifs d'abord.
    pub async fn user_threads(&self, user_id: &str, team_id: &str) -> Result<Vec<UserThread>> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            threads: Vec<UserThread>,
        }
        let list: List =
            self.get(&format!("/users/{user_id}/teams/{team_id}/threads?extended=true&per_page=100")).await?;
        Ok(list.threads)
    }

    pub async fn mark_thread_read(&self, user_id: &str, team_id: &str, thread_id: &str, at: i64) -> Result<()> {
        let path = format!("/users/{user_id}/teams/{team_id}/threads/{thread_id}/read/{at}");
        self.send_json::<()>(reqwest::Method::PUT, &path, None).await
    }

    /// Canal de message direct avec quelqu'un (créé s'il n'existe pas).
    pub async fn direct_channel(&self, me: &str, other: &str) -> Result<Channel> {
        self.post("/channels/direct", &[me, other]).await
    }

    /// « Marquer comme non lu » à partir de ce message.
    pub async fn set_unread(&self, user_id: &str, post_id: &str) -> Result<()> {
        let body = serde_json::json!({ "collapsed_threads_supported": true });
        self.send_json(reqwest::Method::POST, &format!("/users/{user_id}/posts/{post_id}/set_unread"), Some(&body))
            .await
    }

    pub async fn save_preferences(&self, user_id: &str, prefs: &[Preference]) -> Result<()> {
        self.send_json(reqwest::Method::PUT, &format!("/users/{user_id}/preferences"), Some(prefs)).await
    }

    pub async fn delete_preferences(&self, user_id: &str, prefs: &[Preference]) -> Result<()> {
        self.send_json(reqwest::Method::POST, &format!("/users/{user_id}/preferences/delete"), Some(prefs)).await
    }

    pub async fn set_pinned(&self, post_id: &str, pinned: bool) -> Result<()> {
        let action = if pinned { "pin" } else { "unpin" };
        self.send_json::<()>(reqwest::Method::POST, &format!("/posts/{post_id}/{action}"), None).await
    }

    /// Met à jour plusieurs catégories d'un coup (ex. déplacer un canal en favori).
    pub async fn update_categories(&self, team_id: &str, categories: &[SidebarCategory]) -> Result<()> {
        let path = format!("/users/me/teams/{team_id}/channels/categories");
        self.send_json(reqwest::Method::PUT, &path, Some(categories)).await
    }

    /// Sourdine d'un canal : `mark_unread` = "mention" (sourdine) ou "all".
    pub async fn set_channel_mark_unread(&self, channel_id: &str, user_id: &str, mark_unread: &str) -> Result<()> {
        let body = serde_json::json!({ "channel_id": channel_id, "user_id": user_id, "mark_unread": mark_unread });
        let path = format!("/channels/{channel_id}/members/{user_id}/notify_props");
        self.send_json(reqwest::Method::PUT, &path, Some(&body)).await
    }

    pub async fn leave_channel(&self, channel_id: &str, user_id: &str) -> Result<()> {
        self.send_json::<()>(reqwest::Method::DELETE, &format!("/channels/{channel_id}/members/{user_id}"), None).await
    }

    pub async fn mark_channels_read(&self, channel_ids: &[String]) -> Result<()> {
        self.send_json(reqwest::Method::POST, "/channels/members/me/mark_read", Some(channel_ids)).await
    }

    /// Statut d'une personne, avec la fin de « Ne pas déranger ».
    pub async fn status(&self, user_id: &str) -> Result<UserStatus> {
        self.get(&format!("/users/{user_id}/status")).await
    }

    /// Préférences de notification du compte (la carte complète).
    pub async fn set_notify_props(&self, user_id: &str, props: &HashMap<String, String>) -> Result<User> {
        let body = serde_json::json!({ "notify_props": props });
        self.put(&format!("/users/{user_id}/patch"), &body).await
    }

    /// Statut : "online", "away", "dnd" ou "offline" ; « Ne pas déranger »
    /// peut avoir une fin (`dnd_end_time`, secondes Unix, 0 sinon).
    pub async fn set_status(&self, user_id: &str, status: &str, dnd_end_time: i64) -> Result<()> {
        let mut body = serde_json::json!({ "user_id": user_id, "status": status });
        if dnd_end_time > 0 {
            body["dnd_end_time"] = dnd_end_time.into();
        }
        self.send_json(reqwest::Method::PUT, &format!("/users/{user_id}/status"), Some(&body)).await
    }

    /// Clic sur un bouton d'un message interactif.
    pub async fn post_action(&self, post_id: &str, action_id: &str) -> Result<()> {
        self.send_json(
            reqwest::Method::POST,
            &format!("/posts/{post_id}/actions/{action_id}"),
            Some(&serde_json::json!({})),
        )
        .await
    }

    async fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(self.url(path))
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| network_error(&self.base, e))?;
        if !resp.status().is_success() {
            anyhow::bail!("{}", t!("errors.http", what = path, status = resp.status()));
        }
        Ok(resp.bytes().await?.to_vec())
    }

    /// Marque le canal comme lu.
    pub async fn view_channel(&self, channel_id: &str) -> Result<()> {
        let _: serde_json::Value = self
            .post(
                "/channels/members/me/view",
                &serde_json::json!({ "channel_id": channel_id, "collapsed_threads_supported": true }),
            )
            .await?;
        Ok(())
    }

    /// Messages racine antérieurs à `before` (pour remonter l'historique).
    pub async fn channel_posts_before(
        &self,
        channel_id: &str,
        before: &str,
        per_page: u32,
        crt: bool,
    ) -> Result<Vec<Post>> {
        let list: PostList = self
            .get(&format!("/channels/{channel_id}/posts?before={before}&per_page={per_page}&collapsedThreads={crt}"))
            .await?;
        Ok(list.into_chronological())
    }

    /// Catégories de la barre latérale, dans l'ordre choisi par l'utilisateur.
    pub async fn categories(&self, team_id: &str) -> Result<Vec<SidebarCategory>> {
        let mut ordered: OrderedCategories =
            self.get(&format!("/users/me/teams/{team_id}/channels/categories")).await?;
        let order = std::mem::take(&mut ordered.order);
        let mut categories = ordered.categories;
        if !order.is_empty() {
            categories.sort_by_key(|c| order.iter().position(|id| *id == c.id).unwrap_or(usize::MAX));
        }
        Ok(categories)
    }

    pub async fn update_category(&self, team_id: &str, category: &SidebarCategory) -> Result<()> {
        let path = format!("/users/me/teams/{team_id}/channels/categories/{}", category.id);
        self.send_json(reqwest::Method::PUT, &path, Some(category)).await
    }

    pub async fn preferences(&self) -> Result<Vec<Preference>> {
        self.get("/users/me/preferences").await
    }

    /// Statuts de présence, par lots de 200 (limite du serveur).
    pub async fn statuses(&self, ids: &[String]) -> Result<Vec<UserStatus>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(200) {
            let mut part: Vec<UserStatus> = self.post("/users/status/ids", chunk).await?;
            out.append(&mut part);
        }
        Ok(out)
    }

    /// Image de profil (octets bruts, PNG en général).
    pub async fn profile_image(&self, user_id: &str, last_update: i64) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/users/{user_id}/image?_={last_update}")).await
    }

    pub async fn patch_post(&self, post_id: &str, message: &str) -> Result<()> {
        let path = format!("/posts/{post_id}/patch");
        self.send_json(reqwest::Method::PUT, &path, Some(&serde_json::json!({ "message": message }))).await
    }

    pub async fn delete_post(&self, post_id: &str) -> Result<()> {
        self.send_json::<()>(reqwest::Method::DELETE, &format!("/posts/{post_id}"), None).await
    }

    pub async fn add_reaction(&self, user_id: &str, post_id: &str, emoji_name: &str) -> Result<()> {
        let body = serde_json::json!({ "user_id": user_id, "post_id": post_id, "emoji_name": emoji_name });
        self.send_json(reqwest::Method::POST, "/reactions", Some(&body)).await
    }

    pub async fn remove_reaction(&self, user_id: &str, post_id: &str, emoji_name: &str) -> Result<()> {
        let path = format!("/users/{user_id}/posts/{post_id}/reactions/{emoji_name}");
        self.send_json::<()>(reqwest::Method::DELETE, &path, None).await
    }

    /// Requête dont seule la réussite compte (le corps de réponse est ignoré).
    async fn send_json<B: Serialize + ?Sized>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<()> {
        let mut req = self.http.request(method, self.url(path));
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(|e| network_error(&self.base, e))?;
        let _: serde_json::Value = Self::decode(resp, path).await.or_else(|e| {
            // Certaines réponses de succès ont un corps vide.
            let decode = e.chain().any(|c| c.downcast_ref::<reqwest::Error>().is_some_and(reqwest::Error::is_decode));
            if decode { Ok(serde_json::Value::Null) } else { Err(e) }
        })?;
        Ok(())
    }
}

/// Échec d'une connexion par identifiant et mot de passe.
#[derive(Debug)]
pub enum LoginError {
    /// Le compte a la double authentification : un code est nécessaire.
    MfaRequired,
    Other(String),
}

/// Connexion par e-mail et mot de passe (+ code de double authentification).
/// Renvoie le jeton de session.
pub async fn login_with_password(
    server: &str,
    login_id: &str,
    password: &str,
    mfa: &str,
) -> Result<String, LoginError> {
    let base = server.trim_end_matches('/');
    let http = reqwest::Client::builder()
        .user_agent(concat!("matterfew/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| LoginError::Other(e.to_string()))?;
    let mut body = serde_json::json!({ "login_id": login_id, "password": password });
    if !mfa.is_empty() {
        body["token"] = mfa.into();
    }
    let resp = http
        .post(format!("{base}/api/v4/users/login"))
        .header("X-Requested-With", "XMLHttpRequest")
        .json(&body)
        .send()
        .await
        .map_err(|e| LoginError::Other(network_error(base, e).to_string()))?;

    if resp.status().is_success() {
        return resp
            .headers()
            .get("Token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| LoginError::Other(t!("errors.no_session_token").to_string()));
    }
    let err: serde_json::Value = resp.json().await.unwrap_or_default();
    let id = err.get("id").and_then(|v| v.as_str()).unwrap_or_default();
    let refused = t!("errors.login_refused");
    let message = err.get("message").and_then(|v| v.as_str()).unwrap_or(&refused);
    if id.contains("mfa") && mfa.is_empty() {
        Err(LoginError::MfaRequired)
    } else {
        Err(LoginError::Other(message.to_string()))
    }
}

/// Ferme la session côté serveur (jeton de session uniquement : appelé avec
/// un jeton d'accès personnel, cela ne servirait à rien).
pub async fn logout(server: &str, token: &str) {
    if let Ok(client) = Client::new(server, token) {
        let _ = client.send_json::<()>(reqwest::Method::POST, "/users/logout", None).await;
    }
}

/// Loopback, link-local or "this network": an address that reaches this
/// machine or its direct neighbours, never a place to host a picture.
fn is_local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local() || ip.octets()[0] == 0,
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(inner) => is_local_address(IpAddr::V4(inner)),
            None => ip.is_loopback() || ip.is_unspecified() || ip.segments()[0] & 0xffc0 == 0xfe80,
        },
    }
}

/// `localhost` and what sits under it, whatever it resolves to.
fn is_local_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

/// Whether an address names this machine outright: by number or as
/// `localhost`. A name that merely resolves here is caught by
/// [`NoLocalAddress`].
fn names_local_address(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else { return true };
    match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) => is_local_address(ip),
        Err(_) => is_local_name(host),
    }
}

/// What a name resolved to, minus the local addresses. `localhost` itself is
/// left alone: as the address of a picture it is refused before any request,
/// so whoever asks for it here is a proxy set up on this machine.
fn without_local(host: &str, found: Vec<SocketAddr>) -> Vec<SocketAddr> {
    if is_local_name(host) {
        return found;
    }
    found.into_iter().filter(|address| !is_local_address(address.ip())).collect()
}

/// The system resolver, minus the local addresses: a public name pointed at
/// 127.0.0.1 is the usual way around a check made on the name alone.
struct NoLocalAddress;

impl reqwest::dns::Resolve for NoLocalAddress {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        type Failure = Box<dyn std::error::Error + Send + Sync>;
        let host = name.as_str().to_string();
        Box::pin(async move {
            let asked = host.clone();
            let found = tokio::task::spawn_blocking(move || (asked.as_str(), 0).to_socket_addrs().map(Vec::from_iter))
                .await??;
            let kept = without_local(&host, found);
            if kept.is_empty() {
                return Err(Failure::from(format!("{host} resolves to a local address")));
            }
            Ok::<reqwest::dns::Addrs, Failure>(Box::new(kept.into_iter()))
        })
    }
}

/// Erreur réseau lisible : « Serveur injoignable (…) » plutôt que la chaîne
/// complète des erreurs internes de reqwest.
fn network_error(base: &str, err: reqwest::Error) -> anyhow::Error {
    if err.is_timeout() {
        return anyhow::anyhow!("{}", t!("errors.timeout", server = base));
    }
    // La cause la plus profonde est en général la plus parlante
    // (« Hôte inconnu », « Connexion refusée », certificat invalide…).
    let mut cause: &dyn std::error::Error = &err;
    while let Some(next) = cause.source() {
        cause = next;
    }
    anyhow::anyhow!("{}", t!("errors.unreachable", server = base, cause = cause))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::Mutex;

    use super::*;

    /// A small web server on this machine. `reply` gets the head of each
    /// request and the port; the heads received are kept for the test.
    fn serve(reply: impl Fn(&str, u16) -> String + Send + 'static) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heads = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                heads.lock().unwrap().push(head.clone());
                let _ = stream.write_all(reply(&head, port).as_bytes());
            }
        });
        (port, seen)
    }

    fn found(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn moved(to: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    #[test]
    fn local_addresses_are_told_from_the_others() {
        for local in
            ["127.0.0.1", "127.8.9.10", "0.0.0.0", "169.254.169.254", "::1", "::", "fe80::1", "::ffff:127.0.0.1"]
        {
            assert!(is_local_address(local.parse().unwrap()), "{local}");
        }
        for other in ["10.0.0.1", "192.168.1.10", "93.184.216.34", "2001:db8::1", "::ffff:10.0.0.1"] {
            assert!(!is_local_address(other.parse().unwrap()), "{other}");
        }

        let names = |url: &str| names_local_address(&reqwest::Url::parse(url).unwrap());
        for local in [
            "http://127.0.0.1:8080/a.png",
            "http://localhost/a.png",
            "http://LocalHost./a.png",
            "http://printer.localhost/a.png",
            "http://[::1]:8080/a.png",
            "http://[::ffff:127.0.0.1]/a.png",
            "http://2130706433/a.png",
            "http://0x7f.1/a.png",
        ] {
            assert!(names(local), "{local}");
        }
        for other in [
            "https://media3.giphy.com/media/a/200.gif",
            "http://192.168.1.10/a.png",
            "https://localhost.example.com/a.png",
        ] {
            assert!(!names(other), "{other}");
        }
    }

    #[test]
    fn a_name_that_resolves_to_this_machine_loses_that_address() {
        let local: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let public: SocketAddr = "93.184.216.34:0".parse().unwrap();
        assert_eq!(without_local("pictures.example.com", vec![local, public]), vec![public]);
        assert!(without_local("pictures.example.com", vec![local]).is_empty());
        // A proxy set up on this machine is still found.
        assert_eq!(without_local("localhost", vec![local]), vec![local]);
    }

    #[tokio::test]
    async fn a_picture_on_this_machine_is_not_asked_for() {
        let (port, seen) = serve(|_, _| found("secret"));
        let client = Client::new("https://chat.example.invalid", "token").unwrap();
        for host in ["127.0.0.1", "localhost", "127.1", "2130706433"] {
            let fetched = client.image_at(&format!("http://{host}:{port}/a.png")).await;
            assert!(fetched.is_err(), "{host}");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing reached the local service");
    }

    #[tokio::test]
    async fn the_server_cannot_send_a_picture_to_this_machine() {
        // What the server's image proxy does when it is turned off: it
        // answers with a redirect to the address it was given.
        let (port, seen) = serve(|head, port| {
            if head.starts_with("GET /api/v4/image") {
                moved(&format!("http://localhost:{port}/admin"))
            } else {
                found("secret")
            }
        });
        let client = Client::new(&format!("http://127.0.0.1:{port}"), "token").unwrap();
        let fetched = client.image_at(&format!("http://127.0.0.1:{port}/api/v4/image?url=anything")).await;
        assert!(fetched.is_err());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "only the server itself was asked: {seen:?}");
    }

    #[tokio::test]
    async fn a_picture_on_the_server_follows_its_redirects_with_the_token() {
        let (port, seen) = serve(|head, _| if head.starts_with("GET /old") { moved("/new") } else { found("picture") });
        let client = Client::new(&format!("http://127.0.0.1:{port}"), "token").unwrap();
        let bytes = client.image_at(&format!("http://127.0.0.1:{port}/old")).await.unwrap();
        assert_eq!(bytes, b"picture");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].starts_with("GET /new"));
        assert!(seen.iter().all(|head| head.to_lowercase().contains("authorization: bearer token")));
    }

    #[tokio::test]
    #[ignore = "needs the network"]
    async fn a_public_picture_is_fetched_across_a_redirect() {
        let client = Client::new("https://chat.example.invalid", "token").unwrap();
        let bytes = client.image_at("http://github.com/favicon.ico").await.unwrap();
        assert!(!bytes.is_empty());
    }
}
