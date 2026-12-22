//! Rich contents of a message:
//! - integration attachments (`post.props.attachments`, the "Slack" format
//!   used by GitLab, Jenkins, webhooks…);
//! - link previews supplied by the server (`post.metadata.embeds`).
//!
//! Reading the data only; it is drawn in `ui/view.rs`.

use serde::Deserialize;
use serde_json::Value;

use crate::api::Post;

/// Read leniently, value by value: what integrations send is loose, and the
/// server itself writes `null` for what a webhook left out (`"fields": null`
/// for an attachment without fields). One odd value must not cost the rest.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Attachment {
    #[serde(deserialize_with = "any_to_string")]
    pub fallback: String,
    #[serde(deserialize_with = "any_to_string")]
    pub color: String,
    #[serde(deserialize_with = "any_to_string")]
    pub pretext: String,
    #[serde(deserialize_with = "any_to_string")]
    pub author_name: String,
    #[serde(deserialize_with = "any_to_string")]
    pub author_link: String,
    #[serde(deserialize_with = "any_to_string")]
    pub title: String,
    #[serde(deserialize_with = "any_to_string")]
    pub title_link: String,
    #[serde(deserialize_with = "any_to_string")]
    pub text: String,
    #[serde(deserialize_with = "list_of_readable")]
    pub fields: Vec<Field>,
    #[serde(deserialize_with = "any_to_string")]
    pub image_url: String,
    #[serde(deserialize_with = "any_to_string")]
    pub thumb_url: String,
    #[serde(deserialize_with = "any_to_string")]
    pub footer: String,
    #[serde(deserialize_with = "list_of_readable")]
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Field {
    #[serde(deserialize_with = "any_to_string")]
    pub title: String,
    /// Text or a number, depending on the integration.
    #[serde(deserialize_with = "any_to_string")]
    pub value: String,
    #[serde(deserialize_with = "any_to_bool")]
    pub short: bool,
}

/// Button of an interactive message (`POST /posts/{id}/actions/{action_id}`).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Action {
    #[serde(deserialize_with = "any_to_string")]
    pub id: String,
    #[serde(deserialize_with = "any_to_string")]
    pub name: String,
    /// "button" (or empty); drop-down lists ("select") are not handled.
    #[serde(rename = "type", deserialize_with = "any_to_string")]
    pub kind: String,
    /// "default", "primary", "success", "good", "warning", "danger"…
    #[serde(deserialize_with = "any_to_string")]
    pub style: String,
}

fn any_to_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

/// `true`, or "true" as some integrations write it; anything else is false.
fn any_to_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::String(s) => s.eq_ignore_ascii_case("true"),
        _ => false,
    })
}

/// The items of a list that can be read; `null`, or anything but a list, is
/// an empty one.
fn list_of_readable<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(readable(&Value::deserialize(d)?))
}

fn readable<T: serde::de::DeserializeOwned>(list: &Value) -> Vec<T> {
    let Value::Array(items) = list else { return Vec::new() };
    items.iter().filter_map(|item| T::deserialize(item).ok()).collect()
}

/// The box of a picture written in a message, from the size the server
/// measured, reduced to fit the column. `None` when the server gave no size.
pub fn picture_box(post: &Post, url: &str) -> Option<(f32, f32)> {
    const MAX_W: f32 = 420.;
    const MAX_H: f32 = 300.;
    let size = post.metadata.images.get(url)?;
    let side = |key: &str| size.get(key).and_then(Value::as_f64).filter(|n| *n >= 1.).map(|n| n as f32);
    let (width, height) = (side("width")?, side("height")?);
    let scale = (MAX_W / width).min(MAX_H / height).min(1.);
    Some((width * scale, height * scale))
}

/// Integration attachments of a message (none if it has none).
pub fn attachments(post: &Post) -> Vec<Attachment> {
    post.props.get("attachments").map(readable).unwrap_or_default()
}

/// What happened to an issue or a pull request, as told by the GitHub plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeEventKind {
    IssueOpened,
    IssueClosed,
    IssueReopened,
    PrOpened,
    PrDraft,
    PrMerged,
    PrClosed,
    PrReopened,
}

impl CodeEventKind {
    pub const ALL: [Self; 8] = [
        Self::IssueOpened,
        Self::IssueClosed,
        Self::IssueReopened,
        Self::PrOpened,
        Self::PrDraft,
        Self::PrMerged,
        Self::PrClosed,
        Self::PrReopened,
    ];
}

/// A GitHub plugin notification about an issue or a pull request, taken apart
/// so that the interface can show its title alone and the rest as metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeEvent {
    pub kind: CodeEventKind,
    /// "#123 Title", without Markdown.
    pub title: String,
    pub url: String,
    /// Repository name, without its owner.
    pub repo: String,
    pub author: String,
}

/// Reads a notification of the form
/// `[\[owner/repo\]](url) New issue [#12 Title](url) opened by [user](url).`
/// Anything else (comments, reviews, pushes, other integrations) is `None`
/// and keeps its plain rendering.
pub fn code_event(message: &str) -> Option<CodeEvent> {
    let line = message.lines().map(str::trim).find(|l| !l.is_empty())?;
    let (repo, rest) = line.strip_prefix("[\\[")?.split_once("\\]](")?;
    let (_, rest) = rest.split_once(')')?;
    let (before, rest) = rest.split_once("[#")?;
    let (item, rest) = rest.split_once("](")?;
    let (url, after) = rest.split_once(')')?;
    let (number, title) = item.split_once(' ')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (before, verb) = (before.to_lowercase(), after.to_lowercase());
    let has = |word: &str| verb.contains(word);
    let kind = if before.contains("pull request") {
        if has("merged") {
            CodeEventKind::PrMerged
        } else if has("reopened") {
            CodeEventKind::PrReopened
        } else if has("closed") {
            CodeEventKind::PrClosed
        } else if has("opened") && before.contains("draft") {
            CodeEventKind::PrDraft
        } else if has("opened") {
            CodeEventKind::PrOpened
        } else {
            return None;
        }
    } else if before.contains("issue") {
        if has("reopened") {
            CodeEventKind::IssueReopened
        } else if has("closed") {
            CodeEventKind::IssueClosed
        } else if has("opened") {
            CodeEventKind::IssueOpened
        } else {
            return None;
        }
    } else {
        return None;
    };
    // "... by [name](url)." or "... by @name."
    let by = after.rsplit_once(" by ")?.1.trim().trim_end_matches('.');
    let author = by.strip_prefix('[').and_then(|link| link.split_once("](")).map_or(by, |(name, _)| name);
    Some(CodeEvent {
        kind,
        title: format!("#{number} {}", title.replace('`', "")),
        url: url.to_string(),
        repo: repo.rsplit('/').next().unwrap_or(repo).to_string(),
        author: author.trim_start_matches('@').to_string(),
    })
}

/// The name a webhook asks to be shown under, in place of the account that
/// owns it. Only a webhook may: any member can write the same property on a
/// message of their own, and would pass for someone else.
pub fn override_username(post: &Post) -> Option<String> {
    let name = post.props.get("override_username").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    post.is_webhook_post().then(|| name.to_string())
}

/// What stands for the author of a message posted through an incoming webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookIcon {
    /// The icon the integration asked for (`override_icon_url`).
    Url(String),
    /// The generic webhook icon.
    Generic,
}

/// The icon of a webhook message, or `None` for a message that keeps its
/// author's picture. A webhook posts as whoever created it, so that picture
/// would put the same face on everything the integration says.
pub fn webhook_icon(post: &Post) -> Option<WebhookIcon> {
    if !post.is_webhook_post() || post.prop_flag("use_user_icon") {
        return None;
    }
    let url = post.props.get("override_icon_url").and_then(Value::as_str).filter(|url| !url.is_empty());
    Some(url.map_or(WebhookIcon::Generic, |url| WebhookIcon::Url(url.to_string())))
}

/// Couleur de la barre latérale d'une pièce jointe.
pub fn attachment_color(color: &str) -> Option<&str> {
    match color {
        "good" => Some("#3db887"),
        "warning" => Some("#ffbc1f"),
        "danger" => Some("#d24b4e"),
        "" => None,
        c => Some(c),
    }
}

/// Aperçu de lien préparé par le serveur.
#[derive(Debug, Clone, PartialEq)]
pub enum Embed {
    /// Page web (OpenGraph) : site, titre, description, image.
    Link { url: String, site: String, title: String, description: String, image: Option<String> },
    /// Image seule (lien direct vers une image).
    Image { url: String, width: i64, height: i64 },
    /// Lien vers un autre message Mattermost.
    Permalink { channel: String, message: String, user_id: String },
}

pub fn embeds(post: &Post) -> Vec<Embed> {
    let Some(list) = post.metadata.embeds.as_array() else { return Vec::new() };
    let str_at = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    list.iter()
        .filter_map(|e| {
            let url = str_at(e, "url");
            let data = e.get("data").cloned().unwrap_or(Value::Null);
            match e.get("type").and_then(Value::as_str)? {
                "opengraph" => {
                    let title = str_at(&data, "title");
                    let description = str_at(&data, "description");
                    if title.is_empty() && description.is_empty() {
                        return None;
                    }
                    let image = data
                        .get("images")
                        .and_then(Value::as_array)
                        .and_then(|imgs| imgs.first())
                        .map(|img| {
                            let secure = str_at(img, "secure_url");
                            if secure.is_empty() { str_at(img, "url") } else { secure }
                        })
                        .filter(|u| !u.is_empty());
                    Some(Embed::Link { site: str_at(&data, "site_name"), title, description, image, url })
                }
                "image" => {
                    let size = post.metadata.images.get(&url);
                    let dim = |k: &str| size.and_then(|s| s.get(k)).and_then(Value::as_i64).unwrap_or(0);
                    Some(Embed::Image { width: dim("width"), height: dim("height"), url })
                }
                "permalink" => {
                    let quoted = data.get("post")?;
                    Some(Embed::Permalink {
                        channel: str_at(&data, "channel_display_name"),
                        message: str_at(quoted, "message"),
                        user_id: str_at(quoted, "user_id"),
                    })
                }
                _ => None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn post_with(props: Value, metadata: Value) -> Post {
        serde_json::from_value(json!({
            "id": "p", "create_at": 1, "user_id": "u", "channel_id": "c",
            "props": props, "metadata": metadata
        }))
        .unwrap()
    }

    /// An attachment as the server sends it back when the webhook gave no
    /// fields: the list is `null`, not missing. So are other values an
    /// integration leaves out.
    #[test]
    fn an_attachment_with_null_values_is_still_read() {
        let post = post_with(
            json!({ "attachments": [{
                "id": 0, "fallback": "", "color": "#2f9e44", "pretext": "", "author_name": null,
                "author_link": "", "author_icon": "", "title": "Ticket #1234", "title_link": "https://x/1234",
                "text": "A new ticket", "fields": null, "image_url": "", "thumb_url": "", "footer": "",
                "footer_icon": "", "ts": null
            }] }),
            json!({}),
        );
        let found = attachments(&post);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].title.as_str(), found[0].text.as_str()), ("Ticket #1234", "A new ticket"));
        assert!(found[0].fields.is_empty());
    }

    /// One attachment that cannot be read does not take the others with it,
    /// and a field written loosely (a number, "true") is still a field.
    #[test]
    fn a_malformed_attachment_does_not_hide_the_others() {
        let post = post_with(
            json!({ "attachments": [
                "not an attachment",
                { "title": 42, "fields": [null, { "title": "Priority", "value": 3, "short": "true" }, "x"],
                  "actions": null },
            ] }),
            json!({}),
        );
        let found = attachments(&post);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "42");
        assert_eq!(found[0].fields, vec![Field { title: "Priority".into(), value: "3".into(), short: true }]);
        assert!(found[0].actions.is_empty());
    }

    #[test]
    fn reads_gitlab_style_attachments() {
        let post = post_with(
            json!({"from_webhook": "true", "override_username": "GitLab", "attachments": [{
                "color": "good", "title": "MR !42 fusionnée", "title_link": "https://gitlab/x/42",
                "text": "**fix** : export CSV", "fields": [{"title": "Pipeline", "value": 1234, "short": true}],
                "actions": [{"id": "ok", "name": "Valider", "type": "button", "style": "primary"}]
            }]}),
            json!({}),
        );
        let a = &attachments(&post)[0];
        assert_eq!(a.title, "MR !42 fusionnée");
        assert_eq!(a.fields[0].value, "1234");
        assert_eq!(a.actions[0].name, "Valider");
        assert_eq!(attachment_color(&a.color), Some("#3db887"));
        assert_eq!(override_username(&post).as_deref(), Some("GitLab"));
        // The same name on a message that is not a webhook's is a disguise.
        let disguised = post_with(json!({"override_username": "GitLab"}), json!({}));
        assert!(override_username(&disguised).is_none());
    }

    #[test]
    fn reads_embeds() {
        let post = post_with(
            json!({}),
            json!({
                "embeds": [
                    {"type": "opengraph", "url": "https://glpi-project.org",
                     "data": {"site_name": "GLPI", "title": "GLPI Project", "description": "ITSM",
                              "images": [{"secure_url": "https://glpi-project.org/logo.png"}]}},
                    {"type": "image", "url": "https://x/y.png"}
                ],
                "images": {"https://x/y.png": {"width": 800, "height": 600}}
            }),
        );
        let e = embeds(&post);
        assert!(matches!(&e[0], Embed::Link { title, image: Some(_), .. } if title == "GLPI Project"));
        assert_eq!(e[1], Embed::Image { url: "https://x/y.png".into(), width: 800, height: 600 });
    }

    #[test]
    fn code_events_are_taken_apart() {
        let merged = "[\\[glpi-project/glpi\\]](https://github.com/glpi-project/glpi) Pull request \
                      [#26406 Use the GLPI `HttpClient`](https://github.com/glpi-project/glpi/pull/26406) \
                      was merged by [AdrienClairembault](https://github.com/AdrienClairembault).";
        assert_eq!(
            code_event(merged),
            Some(CodeEvent {
                kind: CodeEventKind::PrMerged,
                title: "#26406 Use the GLPI HttpClient".into(),
                url: "https://github.com/glpi-project/glpi/pull/26406".into(),
                repo: "glpi".into(),
                author: "AdrienClairembault".into(),
            })
        );
        let kind = |before: &str, after: &str| {
            let message = format!("[\\[o/r\\]](https://x) {before} [#1 T](https://x/1) {after}");
            code_event(&message).map(|e| (e.kind, e.author))
        };
        assert_eq!(kind("New issue", "opened by @skita."), Some((CodeEventKind::IssueOpened, "skita".into())));
        assert_eq!(kind("Issue", "reopened by [h](https://x/h)."), Some((CodeEventKind::IssueReopened, "h".into())));
        assert_eq!(kind("Issue", "closed by @g."), Some((CodeEventKind::IssueClosed, "g".into())));
        assert_eq!(kind("New draft pull request", "was opened by @r."), Some((CodeEventKind::PrDraft, "r".into())));
        assert_eq!(kind("New pull request", "was opened by @r."), Some((CodeEventKind::PrOpened, "r".into())));
        assert_eq!(kind("Pull request", "was closed by @r."), Some((CodeEventKind::PrClosed, "r".into())));
        // Other shapes keep their plain rendering.
        assert_eq!(code_event("Updated plugins\nSecureScan 2.0.0"), None);
        assert_eq!(code_event("[\\[o/r\\]](https://x) New comment by [u](https://x/u) on [#1 T](https://x/1):"), None);
    }

    #[test]
    fn webhook_messages_do_not_wear_their_creator_s_picture() {
        let icon = |props: Value| webhook_icon(&post_with(props, json!({})));
        assert_eq!(icon(json!({"from_webhook": "true"})), Some(WebhookIcon::Generic));
        assert_eq!(
            icon(json!({"from_webhook": "true", "override_icon_url": "https://x/i.png"})),
            Some(WebhookIcon::Url("https://x/i.png".into()))
        );
        // The integration asked for the user's own picture, or it is no webhook.
        assert_eq!(icon(json!({"from_webhook": "true", "use_user_icon": "true"})), None);
        assert_eq!(icon(json!({"from_bot": "true"})), None);
    }

    #[test]
    fn a_picture_takes_the_size_the_server_measured_reduced_to_fit() {
        let post = post_with(
            json!({}),
            json!({ "images": {
                "https://x/small.gif": { "width": 356, "height": 200, "format": "gif" },
                "https://x/large.png": { "width": 1680, "height": 1050 },
                "https://x/broken.png": { "width": 0, "height": 0 }
            } }),
        );
        assert_eq!(picture_box(&post, "https://x/small.gif"), Some((356., 200.)));
        assert_eq!(picture_box(&post, "https://x/large.png"), Some((420., 262.5)));
        assert_eq!(picture_box(&post, "https://x/broken.png"), None);
        assert_eq!(picture_box(&post, "https://x/unknown.png"), None);
    }

    #[test]
    fn no_props_means_nothing() {
        let post = post_with(Value::Null, json!({}));
        assert!(attachments(&post).is_empty());
        assert!(embeds(&post).is_empty());
        assert!(override_username(&post).is_none());
    }
}
