//! Préparation du Markdown Mattermost avant affichage.
//!
//! Le rendu lui-même est fait par `TextView::markdown` (GPUI Component).
//! Ici on ajoute seulement ce qui est propre à Mattermost :
//! - `:code:` → emoji Unicode ;
//! - `@utilisateur` → lien `mm-mention:`, `#étiquette` → lien `mm-hashtag:`,
//!   affichés en pastilles par [`TagPlugin`] (voir `ui::view`).
//!
//! Les transformations ne touchent que le texte courant : jamais le code
//! (en ligne ou en bloc), ni le texte des liens existants.

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::emoji;

/// Préfixe des liens de mention, intercepté au clic par l'interface.
pub const MENTION_SCHEME: &str = "mm-mention:";
/// Préfixe des liens de canaux (`~nom`), ouverts dans l'application.
pub const CHANNEL_SCHEME: &str = "mm-channel:";
/// Préfixe des liens d'étiquettes (`#sujet`), qui lancent une recherche.
pub const HASHTAG_SCHEME: &str = "mm-hashtag:";
/// Préfixe des mots-clés surlignés (texte en hexadécimal après le préfixe).
pub const KEYWORD_SCHEME: &str = "mm-key:";

/// Mots-clés surlignés dans les messages (en minuscules) : ceux qui
/// notifient, ceux qui surlignent seulement, le prénom si activé.
static KEYWORDS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// Change les mots-clés surlignés ; vrai s'ils ont changé.
pub fn set_keywords(mut keys: Vec<String>) -> bool {
    keys.iter_mut().for_each(|k| *k = k.trim().to_lowercase());
    keys.retain(|k| !k.is_empty());
    keys.sort();
    keys.dedup();
    let mut current = KEYWORDS.write().unwrap_or_else(|e| e.into_inner());
    if *current == keys {
        return false;
    }
    *current = keys;
    true
}

/// Mots-clés surlignés en cours.
pub fn keywords() -> Vec<String> {
    KEYWORDS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Découpe un texte en morceaux (texte, mot-clé ?) : mots entiers, sans
/// tenir compte de la casse, comme le client web.
pub fn split_keywords<'a>(text: &'a str, keys: &[String]) -> Vec<(&'a str, bool)> {
    let lower = text.to_lowercase();
    // Un changement de casse peut changer la longueur : on renonce alors.
    if keys.is_empty() || lower.len() != text.len() {
        return vec![(text, false)];
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let (mut cursor, mut i) = (0, 0);
    while i < text.len() {
        let found = keys.iter().filter(|k| lower[i..].starts_with(k.as_str())).max_by_key(|k| k.len()).filter(|k| {
            let before = text[..i].chars().next_back().is_none_or(|c| !word(c));
            let after = text[i + k.len()..].chars().next().is_none_or(|c| !word(c));
            before && after && text.is_char_boundary(i + k.len())
        });
        match found {
            Some(k) => {
                if cursor < i {
                    out.push((&text[cursor..i], false));
                }
                out.push((&text[i..i + k.len()], true));
                i += k.len();
                cursor = i;
            }
            None => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    if cursor < text.len() {
        out.push((&text[cursor..], false));
    }
    out
}

/// Le texte contient-il l'un des mots-clés ?
pub fn contains_keyword(text: &str, keys: &[String]) -> bool {
    split_keywords(text, keys).iter().any(|(_, k)| *k)
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Texte d'un lien de mot-clé.
pub fn keyword_text(value: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> =
        (0..value.len()).step_by(2).map(|i| value.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    String::from_utf8(bytes?).ok()
}

fn options() -> Options {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts
}

/// Plages du source contenant du texte « transformable ».
/// Les événements texte consécutifs sont fusionnés : pulldown-cmark coupe
/// parfois le texte sur `_` ou `[`, ce qui casserait `:white_check_mark:`.
fn text_ranges(source: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut in_link = 0usize;
    let mut in_code_block = false;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. }) | Event::Start(Tag::Image { .. }) => in_link += 1,
            Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => in_link = in_link.saturating_sub(1),
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Text(_) if in_link == 0 && !in_code_block => {
                // Le texte d'un événement correspond exactement au source,
                // sauf échappements (`\*`) : on vérifie avant de l'utiliser.
                match ranges.last_mut() {
                    Some(last) if last.end == range.start => last.end = range.end,
                    _ => ranges.push(range),
                }
            }
            _ => {}
        }
    }
    ranges
}

/// Préfixe des images d'emojis personnalisés (résolues par l'interface).
pub const CUSTOM_EMOJI_SCHEME: &str = "mm-emoji:";

/// Markdown prêt pour l'affichage.
pub fn prepare(source: &str) -> String {
    prepare_with(source, &[])
}

/// Comme [`prepare`], et `:nom:` d'un emoji personnalisé connu devient une
/// petite image en ligne (20 px), résolue par l'interface.
pub fn prepare_with(source: &str, custom_emojis: &[String]) -> String {
    prepare_for(source, custom_emojis, None)
}

/// Comme [`prepare_with`], pour un message du canal `channel_id` (les liens
/// automatiques limités à certains canaux en dépendent).
pub fn prepare_for(source: &str, custom_emojis: &[String], channel_id: Option<&str>) -> String {
    prepare_sized(source, custom_emojis, channel_id, &|_| None)
}

/// Like [`prepare_for`], and a picture written in the message
/// (`![alt](address)`) whose size `size_of` knows gets a box of that size:
/// the lines below it do not jump when it arrives.
pub fn prepare_sized(
    source: &str,
    custom_emojis: &[String],
    channel_id: Option<&str>,
    size_of: &dyn Fn(&str) -> Option<(f32, f32)>,
) -> String {
    // Message fait seulement d'emojis : affichés en grand, comme Mattermost.
    let jumbo = {
        let mut shown = emoji::replace_shortcodes(source);
        for name in custom_emojis {
            shown = shown.replace(&format!(":{name}:"), "😀");
        }
        emoji::only_emojis(&shown)
    };
    let size = if jumbo { 34 } else { 20 };
    let mut prepared = prepare_text(source, size, channel_id, size_of);
    for name in custom_emojis {
        let code = format!(":{name}:");
        if prepared.contains(&code) {
            let tag =
                format!(r#"<img src="{CUSTOM_EMOJI_SCHEME}{name}" alt="{code}" width="{size}" height="{size}" />"#);
            prepared = prepared.replace(&code, &tag);
        }
    }
    prepared
}

fn prepare_text(
    source: &str,
    emoji_size: u32,
    channel_id: Option<&str>,
    size_of: &dyn Fn(&str) -> Option<(f32, f32)>,
) -> String {
    let mut out = String::with_capacity(source.len() + 16);
    let mut cursor = 0;
    // HTML écrit dans un message : affiché comme du texte, jamais interprété
    // (pas d'image distante ni de balise venue d'un message).
    let mut ranges: Vec<(Range<usize>, Piece)> = text_ranges(source).into_iter().map(|r| (r, Piece::Text)).collect();
    ranges.extend(html_ranges(source).into_iter().map(|r| (r, Piece::Html)));
    // Comme Mattermost : un simple retour à la ligne est un vrai saut de ligne
    // (CommonMark le changerait en espace). Utile aussi pour les réponses des
    // commandes « / », souvent écrites ligne par ligne.
    ranges.extend(soft_breaks(source).into_iter().map(|r| (r, Piece::Break)));
    // A picture of known size becomes a tag of ours, which carries that size.
    ranges.extend(pictures(source).into_iter().filter_map(|picture| {
        let (width, height) = size_of(&picture.url)?;
        let tag = format!(
            r#"<img src="{}" alt="{}" width="{}" height="{}" />"#,
            escape_attribute(&picture.url),
            escape_attribute(&picture.alt),
            width.round().max(1.),
            height.round().max(1.),
        );
        Some((picture.range, Piece::Picture(tag)))
    }));
    ranges.sort_by_key(|(r, _)| r.start);
    for (range, piece) in ranges {
        if range.start < cursor {
            continue;
        }
        out.push_str(&source[cursor..range.start]);
        match piece {
            Piece::Picture(tag) => {
                out.push_str(&tag);
                cursor = range.end;
                continue;
            }
            Piece::Html => {
                out.push_str(&escape_html(&source[range.clone()]));
                cursor = range.end;
                continue;
            }
            Piece::Break => {
                out.push_str("\\\n");
                cursor = range.end;
                continue;
            }
            Piece::Text => {}
        }
        out.push_str(&transform_text(&source[range.clone()], emoji_size, channel_id));
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    out
}

enum Piece {
    Text,
    Html,
    Break,
    /// A picture, as the tag that replaces it.
    Picture(String),
}

/// A picture written in a message: `![alt](address)`.
struct Picture {
    range: Range<usize>,
    url: String,
    alt: String,
}

/// The pictures of a message that have a web address. Code is left alone:
/// the parser sees no picture in it.
fn pictures(source: &str) -> Vec<Picture> {
    let mut out = Vec::new();
    let mut open: Option<Picture> = None;
    // A picture inside the description of another one belongs to the outer one.
    let mut nested = 0usize;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => match open {
                Some(_) => nested += 1,
                None => open = Some(Picture { range, url: dest_url.to_string(), alt: String::new() }),
            },
            Event::End(TagEnd::Image) if nested > 0 => nested -= 1,
            Event::End(TagEnd::Image) => {
                let lower = open.as_ref().map(|p| p.url.to_ascii_lowercase()).unwrap_or_default();
                if lower.starts_with("https://") || lower.starts_with("http://") {
                    out.extend(open.take());
                }
                open = None;
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(picture) = open.as_mut() {
                    picture.alt.push_str(&text);
                }
            }
            _ => {}
        }
    }
    out
}

/// Web addresses of the pictures a message shows with `![alt](address)`.
pub fn image_urls(source: &str) -> Vec<String> {
    pictures(source).into_iter().map(|picture| picture.url).collect()
}

/// Text made safe inside the quotes of an attribute.
fn escape_attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Retours à la ligne simples dans un paragraphe (hors code).
fn soft_breaks(source: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut in_code_block = false;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::SoftBreak if !in_code_block => {
                // Le retour lui-même (les espaces de fin de ligne restent).
                if let Some(nl) = source[range.clone()].find('\n') {
                    out.push(range.start + nl..range.start + nl + 1);
                }
            }
            _ => {}
        }
    }
    out
}

/// `<` et `>` en entités : le texte reste visible tel quel.
fn escape_html(text: &str) -> String {
    text.replace('<', "&lt;").replace('>', "&gt;")
}

/// HTML brut dans le message (hors code), que le rendu interpréterait.
fn html_ranges(source: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut in_code_block = false;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Html(_) | Event::InlineHtml(_) if !in_code_block => out.push(range),
            Event::Start(Tag::HtmlBlock) if !in_code_block => out.push(range),
            _ => {}
        }
    }
    out
}

fn transform_text(text: &str, emoji_size: u32, channel_id: Option<&str>) -> String {
    let text = emoji::replace_shortcodes(text);
    let mut out = String::with_capacity(text.len());
    let keywords = keywords();
    for (chunk, kind) in split_tokens(&text) {
        match kind {
            Token::Mention => out.push_str(&format!("[{chunk}]({MENTION_SCHEME}{})", &chunk[1..])),
            Token::Hashtag => out.push_str(&format!("[{chunk}]({HASHTAG_SCHEME}{})", &chunk[1..])),
            Token::Channel => out.push_str(&format!("[{chunk}]({CHANNEL_SCHEME}{})", &chunk[1..])),
            // Emojis Unicode → images Twemoji (même rendu partout, plus moderne
            // que la police emoji du système).
            Token::Text => {
                for (piece, is_link) in crate::autolink::apply(chunk, channel_id) {
                    if is_link {
                        out.push_str(&piece);
                        continue;
                    }
                    for (part, keyword) in split_keywords(&piece, &keywords) {
                        if keyword {
                            out.push_str(&format!("[{}]({KEYWORD_SCHEME}{})", escape_html(part), hex(part)));
                        } else {
                            push_with_emojis(&mut out, part, emoji_size);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Texte avec ses emojis Unicode en images Twemoji.
fn push_with_emojis(out: &mut String, text: &str, emoji_size: u32) {
    for (part, is_emoji) in emoji::split_emojis(text) {
        if is_emoji {
            out.push_str(&format!(
                // The size goes with the address: the image is drawn for it.
                r#"<img src="{}{}@{emoji_size}" alt="{part}" width="{emoji_size}" height="{emoji_size}" />"#,
                emoji::TWEMOJI_SCHEME,
                emoji::to_hex(part)
            ));
        } else {
            out.push_str(&escape_html(part));
        }
    }
}

/// Étiquettes (`#sujet`, sans le `#`) présentes dans un message.
pub fn hashtags(source: &str) -> Vec<String> {
    text_ranges(source)
        .into_iter()
        .flat_map(|r| {
            split_tokens(&source[r])
                .into_iter()
                .filter(|(_, t)| *t == Token::Hashtag)
                .map(|(chunk, _)| chunk[1..].to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Text,
    Mention,
    Hashtag,
    /// `~nom-du-canal`
    Channel,
}

/// Découpe « salut @alice, voir #release-12 » en texte, mentions et étiquettes.
/// Une étiquette commence par une lettre et compte au moins 3 caractères,
/// comme dans Mattermost (« # Titre » et « #12 » n'en sont pas).
fn split_tokens(text: &str) -> Vec<(&str, Token)> {
    let mut out = Vec::new();
    for (chunk, is_mention) in split_mentions(text) {
        if is_mention {
            out.push((chunk, Token::Mention));
            continue;
        }
        let mut last = 0;
        let mut prev: Option<char> = None;
        let mut iter = chunk.char_indices().peekable();
        while let Some((i, c)) = iter.next() {
            let starts_word = prev.is_none_or(|p| !(p.is_alphanumeric() || matches!(p, '#' | '&' | '/' | '_' | '-')));
            if c == '~' && starts_word {
                let after = &chunk[i + 1..];
                let len =
                    after.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(after.len());
                let name = after[..len].trim_end_matches(['-', '_']);
                if name.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
                    let end = i + 1 + name.len();
                    if last < i {
                        out.push((&chunk[last..i], Token::Text));
                    }
                    out.push((&chunk[i..end], Token::Channel));
                    last = end;
                    while iter.peek().is_some_and(|(j, _)| *j < end) {
                        iter.next();
                    }
                    prev = chunk[..end].chars().last();
                    continue;
                }
            }
            if c == '#' && starts_word {
                let after = &chunk[i + 1..];
                let len =
                    after.find(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(after.len());
                let name = after[..len].trim_end_matches(['.', '-', '_']);
                if name.chars().next().is_some_and(char::is_alphabetic) && name.chars().count() >= 3 {
                    let end = i + 1 + name.len();
                    if last < i {
                        out.push((&chunk[last..i], Token::Text));
                    }
                    out.push((&chunk[i..end], Token::Hashtag));
                    last = end;
                    while iter.peek().is_some_and(|(j, _)| *j < end) {
                        iter.next();
                    }
                    prev = chunk[..end].chars().last();
                    continue;
                }
            }
            prev = Some(c);
        }
        if last < chunk.len() {
            out.push((&chunk[last..], Token::Text));
        }
    }
    out
}

/// Découpe « salut @alice ! » en [("salut ", false), ("@alice", true), (" !", false)].
fn split_mentions(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut last = 0;
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let starts_word = prev.is_none_or(|p| !(p.is_alphanumeric() || matches!(p, '.' | '_' | '-' | '@')));
        if c == '@' && starts_word {
            let after = &text[i + 1..];
            let len = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
                .unwrap_or(after.len());
            // Un point (ou tiret) final appartient à la phrase, pas au nom.
            let name = after[..len].trim_end_matches(['.', '-', '_']);
            if !name.is_empty() {
                let end = i + 1 + name.len();
                if last < i {
                    out.push((&text[last..i], false));
                }
                out.push((&text[i..end], true));
                last = end;
                // Avance jusqu'à la fin de la mention.
                while iter.peek().is_some_and(|(j, _)| *j < end) {
                    iter.next();
                }
                prev = text[..end].chars().last();
                continue;
            }
        }
        prev = Some(c);
    }
    if last < text.len() {
        out.push((&text[last..], false));
    }
    out
}

/// Texte brut d'un message, pour les notifications.
pub fn plain_text(source: &str) -> String {
    let mut out = String::new();
    for event in Parser::new_ext(source, options()) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            Event::End(TagEnd::Paragraph) | Event::End(TagEnd::Item) | Event::End(TagEnd::Heading(_)) => out.push(' '),
            _ => {}
        }
    }
    emoji::replace_shortcodes(out.trim())
}

/// What a line of a `diff` code block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine {
    Added,
    Removed,
    /// `@@ -1,4 +1,6 @@`
    Hunk,
    /// File names, and the lines git and svn put around them.
    Header,
}

/// Whether the language of a code fence is a diff.
pub fn is_diff(lang: &str) -> bool {
    matches!(lang.trim().to_ascii_lowercase().as_str(), "diff" | "patch" | "udiff")
}

/// The lines of a unified diff that carry a meaning, as byte ranges without
/// the line ending. Context lines are left out.
pub fn diff_lines(code: &str) -> Vec<(Range<usize>, DiffLine)> {
    const HEADERS: [&str; 14] = [
        "diff ",
        "index ",
        "Index: ",
        "====",
        "new file mode",
        "deleted file mode",
        "old mode",
        "new mode",
        "similarity index",
        "rename from",
        "rename to",
        "copy from",
        "copy to",
        "Binary files ",
    ];
    let lines: Vec<&str> = code.split('\n').collect();
    let mut out = Vec::new();
    let mut offset = 0;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        // `--- a/file` names a file only when `+++ b/file` follows: a removed
        // line can start with dashes of its own (`-- comment` in SQL).
        let names_file = (line.starts_with("--- ") && lines.get(i + 1).is_some_and(|next| next.starts_with("+++ ")))
            || (line.starts_with("+++ ") && i > 0 && lines[i - 1].starts_with("--- "));
        let kind = if line.starts_with("@@") {
            Some(DiffLine::Hunk)
        } else if names_file || HEADERS.iter().any(|header| line.starts_with(header)) {
            Some(DiffLine::Header)
        } else if line.starts_with('+') {
            Some(DiffLine::Added)
        } else if line.starts_with('-') {
            Some(DiffLine::Removed)
        } else {
            None
        };
        if let Some(kind) = kind {
            out.push((offset..offset + line.len(), kind));
        }
        offset += raw.len() + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_lines_are_told_apart() {
        let code = "diff --git a/f.sql b/f.sql\n--- a/f.sql\n+++ b/f.sql\n@@ -1,3 +1,3 @@\n keep\n--- gone\n+été\r\n";
        let found: Vec<(&str, DiffLine)> =
            diff_lines(code).into_iter().map(|(range, kind)| (&code[range], kind)).collect();
        assert_eq!(
            found,
            vec![
                ("diff --git a/f.sql b/f.sql", DiffLine::Header),
                ("--- a/f.sql", DiffLine::Header),
                ("+++ b/f.sql", DiffLine::Header),
                ("@@ -1,3 +1,3 @@", DiffLine::Hunk),
                // A removed SQL comment, not a file name.
                ("--- gone", DiffLine::Removed),
                ("+été", DiffLine::Added),
            ]
        );
        assert!(is_diff("Diff") && is_diff("patch") && !is_diff("rust"));
    }

    #[test]
    fn emojis_outside_code_only() {
        assert_eq!(
            prepare("bravo :tada: !"),
            r#"bravo <img src="mm-twemoji:1f389@20" alt="🎉" width="20" height="20" /> !"#
        );
        assert_eq!(prepare("`:tada:`"), "`:tada:`");
        assert_eq!(prepare("```\n:tada:\n```"), "```\n:tada:\n```");
        assert!(prepare("ok :white_check_mark:").contains("mm-twemoji:2705"));
        // Seulement des emojis : en grand.
        assert!(prepare(":tada::tada:").contains(r#"width="34""#));
    }

    #[test]
    fn mentions_become_links() {
        assert_eq!(prepare("merci @jean.dupont."), "merci [@jean.dupont](mm-mention:jean.dupont).");
        assert_eq!(prepare("**@alice** !"), "**[@alice](mm-mention:alice)** !");
    }

    #[test]
    fn canaux_en_liens() {
        let out = prepare("voir ~dev-backend. et ~/dossier, ~5 min");
        assert!(out.contains("[~dev-backend](mm-channel:dev-backend)."), "{out}");
        assert!(!out.contains("mm-channel:5"), "{out}");
        assert!(out.contains("~/dossier"), "{out}");
        // Le barré « ~~ » n'est pas un canal.
        assert!(!prepare("~~barré~~").contains("mm-channel"));
    }

    #[test]
    fn hashtags_become_links() {
        let out = prepare("Livré, voir #release-12. Et # Titre, #12, C#.");
        assert!(out.contains("[#release-12](mm-hashtag:release-12)."), "{out}");
        assert!(!out.contains("mm-hashtag:12"));
        assert!(!out.contains("(mm-hashtag:Titre)"));
        assert!(!out.contains("mm-hashtag:."));
        assert!(prepare("`#code`").contains("`#code`"));
    }

    #[test]
    fn retours_a_la_ligne_conserves() {
        assert_eq!(prepare("ligne 1\nligne 2"), "ligne 1\\\nligne 2");
        // Paragraphes et code inchangés.
        assert_eq!(prepare("a\n\nb"), "a\n\nb");
        assert_eq!(prepare("```\nx\ny\n```"), "```\nx\ny\n```");
        // Listes : chaque élément reste un élément.
        assert_eq!(prepare("- a\n- b"), "- a\n- b");
    }

    #[test]
    fn html_brut_neutralise() {
        let out = prepare(r#"avant <img src="https://pisteur.example/p.gif"> et <b>gras</b>"#);
        assert!(!out.contains("<img"), "{out}");
        assert!(out.contains("&lt;img"), "{out}");
        assert!(!out.contains("<b>"), "{out}");
        // Le code reste tel quel.
        assert!(prepare("`<b>`").contains("`<b>`"));
        // Nos propres images (emojis) restent des balises.
        assert!(prepare(":tada: ok").contains("<img src=\"mm-twemoji:"));
    }

    #[test]
    fn emails_and_existing_links_untouched() {
        assert_eq!(prepare("écrire à a@b.fr"), "écrire à a@b.fr");
        assert_eq!(prepare("[@x](https://x.org)"), "[@x](https://x.org)");
    }

    #[test]
    fn a_picture_of_known_size_gets_a_box_of_that_size() {
        let gif = "https://media.example/200.gif?cid=1&rid=200.gif";
        let source = format!("regarde ![Eating \"GIF\"]({gif}) !");
        assert_eq!(image_urls(&source), vec![gif.to_string()]);
        let sized = prepare_sized(&source, &[], None, &|url| (url == gif).then_some((356., 200.)));
        assert_eq!(
            sized,
            "regarde <img src=\"https://media.example/200.gif?cid=1&amp;rid=200.gif\" \
             alt=\"Eating &quot;GIF&quot;\" width=\"356\" height=\"200\" /> !"
        );
        // Of unknown size, it stays as written; so does one shown as code.
        assert_eq!(prepare(&source), source);
        assert!(image_urls("`![x](https://media.example/a.gif)`").is_empty());
        // Only web addresses are fetched.
        assert!(image_urls("![x](file:///etc/passwd) ![y](data:image/png;base64,AAAA)").is_empty());
    }

    #[test]
    fn custom_emojis_become_inline_images() {
        let out = prepare_with("bravo :glpi: !", &["glpi".to_string()]);
        assert_eq!(out, r#"bravo <img src="mm-emoji:glpi" alt=":glpi:" width="20" height="20" /> !"#);
        // Inconnu : laissé tel quel.
        assert_eq!(prepare_with(":autre:", &["glpi".to_string()]), ":autre:");
    }

    #[test]
    fn plain_text_for_notifications() {
        assert_eq!(plain_text("**Salut** `toi` :wave:"), "Salut toi 👋");
    }
}

#[cfg(test)]
mod keyword_tests {
    use super::*;

    #[test]
    fn mots_cles_entiers_sans_casse() {
        let keys = vec!["prod".to_string(), "mise en prod".to_string()];
        let parts = split_keywords("Mise en prod ce soir, produit ok ; PROD!", &keys);
        let found: Vec<&str> = parts.iter().filter(|(_, k)| *k).map(|(t, _)| *t).collect();
        assert_eq!(found, vec!["Mise en prod", "PROD"]);
        assert_eq!(parts.iter().map(|(t, _)| *t).collect::<String>(), "Mise en prod ce soir, produit ok ; PROD!");
        assert!(!contains_keyword("reproduire", &keys));
        assert_eq!(keyword_text(&hex("été")).as_deref(), Some("été"));
    }
}
