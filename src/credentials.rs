//! Mémorisation de la connexion.
//!
//! - L'adresse du serveur et le type de connexion sont enregistrés dans un
//!   petit fichier (`%APPDATA%\matterfew\config.json` sous Windows).
//! - Le jeton va dans le coffre du système : Gestionnaire d'identifiants
//!   Windows, Trousseau macOS ou Secret Service sous Linux. Il n'est
//!   jamais écrit en clair sur le disque.

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

const SERVICE: &str = "matterfew";

/// Nature du jeton mémorisé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    /// Jeton de session (connexion par navigateur ou mot de passe) :
    /// il expire, et la déconnexion le révoque côté serveur.
    Session,
    /// Jeton d'accès personnel : ne pas le révoquer à la déconnexion.
    #[default]
    Token,
}

/// A server the user is signed in to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub server_url: String,
    #[serde(default)]
    pub auth: AuthKind,
}

/// `server_url` is the server last on screen, the one opened at launch.
#[derive(Serialize, Deserialize)]
struct Config {
    server_url: String,
    #[serde(default)]
    auth: AuthKind,
    /// The other servers the user is signed in to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    others: Vec<Server>,
}

impl Config {
    /// `url` becomes the server on screen. The one it replaces joins the
    /// others if the user is still signed in to it.
    fn switch_to(&mut self, url: &str, kind: AuthKind, previous_signed_in: bool) {
        if self.server_url != url {
            let previous =
                Server { server_url: std::mem::replace(&mut self.server_url, url.to_string()), auth: self.auth };
            self.others.retain(|s| s.server_url != previous.server_url);
            if previous_signed_in && !previous.server_url.is_empty() {
                self.others.push(previous);
            }
        }
        self.auth = kind;
        self.others.retain(|s| s.server_url != url);
    }
}

pub struct Saved {
    pub server_url: String,
    pub token: String,
    pub kind: AuthKind,
}

fn dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("matterfew"))
}

fn read_config() -> Option<Config> {
    let dir = dir()?;
    if let Ok(text) = std::fs::read_to_string(dir.join("config.json")) {
        return serde_json::from_str(&text).ok();
    }
    // Ancien format (première version) : l'adresse seule.
    let url = std::fs::read_to_string(dir.join("server.txt")).ok()?;
    let url = url.trim();
    (!url.is_empty()).then(|| Config { server_url: url.to_string(), auth: AuthKind::Token, others: Vec::new() })
}

fn write_config(config: &Config) -> Result<()> {
    let dir = dir().with_context(|| t!("errors.config_dir").to_string())?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("config.json"), serde_json::to_string_pretty(config)?)?;
    let _ = std::fs::remove_file(dir.join("server.txt"));
    Ok(())
}

fn has_token(server_url: &str) -> bool {
    !server_url.is_empty() && entry(server_url).is_ok_and(|e| e.get_password().is_ok())
}

fn entry(server_url: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, server_url).with_context(|| t!("errors.credential_store").to_string())
}

/// Connexion enregistrée, s'il y en a une.
pub fn load() -> Option<Saved> {
    let config = read_config()?;
    let token = match entry(&config.server_url).ok()?.get_password() {
        Ok(token) => token,
        // Jeton rangé sous l'ancien nom (« mm-gpui ») : repris, puis effacé.
        Err(_) => {
            let old = keyring::Entry::new(crate::migrate::LEGACY, &config.server_url).ok()?;
            let token = old.get_password().ok()?;
            if entry(&config.server_url).and_then(|e| Ok(e.set_password(&token)?)).is_ok() {
                let _ = old.delete_credential();
            }
            token
        }
    };
    Some(Saved { server_url: config.server_url, token, kind: config.auth })
}

/// Remembers a sign-in, and makes its server the one opened at launch. The
/// server it replaces is kept, to come back to.
pub fn save(server_url: &str, token: &str, kind: AuthKind) -> Result<()> {
    let mut config = read_config().unwrap_or(Config { server_url: String::new(), auth: kind, others: Vec::new() });
    let previous_signed_in = has_token(&config.server_url);
    config.switch_to(server_url, kind, previous_signed_in);
    write_config(&config)?;
    entry(server_url)?.set_password(token).with_context(|| t!("errors.save_token").to_string())?;
    Ok(())
}

/// The servers the user is signed in to, the one last on screen first.
pub fn signed_in() -> Vec<Server> {
    let Some(config) = read_config() else { return Vec::new() };
    let current = Server { server_url: config.server_url, auth: config.auth };
    std::iter::once(current).chain(config.others).filter(|s| has_token(&s.server_url)).collect()
}

/// The sign-in remembered for one of them.
pub fn load_server(server_url: &str) -> Option<Saved> {
    let server = signed_in().into_iter().find(|s| s.server_url == server_url)?;
    let token = entry(server_url).ok()?.get_password().ok()?;
    Some(Saved { server_url: server.server_url, token, kind: server.auth })
}

/// Oublie le jeton (l'adresse du serveur est conservée pour la prochaine fois).
pub fn forget(server_url: &str) {
    if let Ok(e) = entry(server_url) {
        let _ = e.delete_credential();
    }
    if let Some(mut config) = read_config()
        && config.others.iter().any(|s| s.server_url == server_url)
    {
        config.others.retain(|s| s.server_url != server_url);
        let _ = write_config(&config);
    }
}

/// Dernière adresse de serveur utilisée.
pub fn last_server() -> Option<String> {
    read_config().map(|c| c.server_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(current: &str, others: &[&str]) -> Config {
        Config {
            server_url: current.into(),
            auth: AuthKind::Session,
            others: others.iter().map(|u| Server { server_url: u.to_string(), auth: AuthKind::Token }).collect(),
        }
    }

    fn urls(config: &Config) -> Vec<&str> {
        config.others.iter().map(|s| s.server_url.as_str()).collect()
    }

    #[test]
    fn a_new_server_keeps_the_previous_one_to_come_back_to() {
        let mut c = config("https://a", &[]);
        c.switch_to("http://b", AuthKind::Token, true);
        assert_eq!((c.server_url.as_str(), c.auth), ("http://b", AuthKind::Token));
        assert_eq!(c.others, vec![Server { server_url: "https://a".into(), auth: AuthKind::Session }]);
        // Back to the first: the two trade places, none is listed twice.
        c.switch_to("https://a", AuthKind::Session, true);
        assert_eq!(c.server_url, "https://a");
        assert_eq!(urls(&c), ["http://b"]);
    }

    #[test]
    fn a_server_signed_out_of_is_not_kept() {
        let mut c = config("https://a", &["http://c"]);
        c.switch_to("http://b", AuthKind::Token, false);
        assert_eq!(urls(&c), ["http://c"]);
        // Signing in again to the same server changes nothing else.
        c.switch_to("http://b", AuthKind::Session, true);
        assert_eq!((c.server_url.as_str(), c.auth), ("http://b", AuthKind::Session));
        assert_eq!(urls(&c), ["http://c"]);
    }

    #[test]
    fn a_config_from_before_several_servers_still_reads() {
        let c: Config = serde_json::from_str(r#"{"server_url": "https://a", "auth": "session"}"#).unwrap();
        assert!(c.others.is_empty());
        assert!(!serde_json::to_string(&c).unwrap().contains("others"));
    }
}
