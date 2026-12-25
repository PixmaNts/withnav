//! What the owner sends that is not text: photos and images reach the persona as the page's
//! images do, an album as one message, and everything else is answered with what Bosco does not
//! read here. Nothing he sends in one of his places stays without an answer.
//!
//! The download address holds the bot token: no error of a download is kept or shown.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::task::JoinSet;
use withnav_client_api::command::ContentBlock;
use withnav_harness::session::attachments::{
    AttachmentError, MAX_ATTACHMENTS_PER_SESSION, MAX_IMAGE_BYTES, MAX_IMAGES_PER_MESSAGE,
};
use withnav_harness::session::{Service, SessionId};

use super::{Blocked, ChannelError, Claim, Inner, Place, TURN, Target, clip};
use crate::host::HostError;
use crate::persona_host::{OwnerText, PersonaHost};

/// How long an album is waited for after its last item: Telegram sends each as its own update.
const ALBUM_QUIET: Duration = Duration::from_secs(2);
/// How many finished albums are remembered, to tell a late item from a new album.
const ALBUMS_KEPT: usize = 32;

/// The page keeps a file in the persona's folder, which only a persona granted `read` opens.
const IF_IT_READS: &str = "si ce persona a le droit de lire";
const PAGE_TAKES: &str = "La page de Bosco prend les fichiers, si ce persona a le droit de lire.";

/// Why one thing he sent is not given to the persona.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Why {
    /// A kind of message Bosco does not read here, in the plural.
    NotRead(&'static str),
    /// A file that is not an image.
    File(String),
    /// Too large; named when it was sent as a file.
    Heavy(Option<String>),
    /// Telegram did not give it.
    Gone,
    Damaged,
    TooMany,
    Quota,
    DiskFull,
}

impl Why {
    fn sentence(&self) -> String {
        match self {
            Self::NotRead(what) => format!("Bosco ne lit pas encore {what} ici. {PAGE_TAKES}"),
            Self::File(name) => format!(
                "Bosco ne lit pas encore le fichier « {name} » ici. Joignez-le sur la page de \
                 Bosco, {IF_IT_READS}."
            ),
            Self::Heavy(None) => format!(
                "L’image est trop lourde (3,75 Mo au plus). Réduisez-la, ou joignez-la comme \
                 fichier sur la page de Bosco, {IF_IT_READS}."
            ),
            Self::Heavy(Some(name)) => format!(
                "Le fichier « {name} » est trop lourd pour une image (3,75 Mo au plus). \
                 Réduisez-le, envoyez-le comme photo, ou joignez-le sur la page de Bosco, \
                 {IF_IT_READS}."
            ),
            Self::Gone => "Je n’ai pas pu recevoir l’image de Telegram. Renvoyez-la.".to_owned(),
            Self::Damaged => "Je n’ai pas pu lire l’image : elle est abîmée ou trop grande en \
                              pixels. Renvoyez-la."
                .to_owned(),
            Self::TooMany => format!("{MAX_IMAGES_PER_MESSAGE} images au plus par message."),
            Self::Quota => format!(
                "Cette conversation a atteint sa limite de {MAX_ATTACHMENTS_PER_SESSION} images. \
                 Écrivez /new, puis renvoyez l’image."
            ),
            Self::DiskFull => "Le disque est presque plein : rien n’est enregistré.".to_owned(),
        }
    }

    /// The reason after the item's name, in the list of an album.
    fn short(&self) -> String {
        match self {
            Self::NotRead(_) | Self::File(_) => "pas encore lu ici".to_owned(),
            Self::Heavy(_) => "plus de 3,75 Mo".to_owned(),
            Self::Gone => "pas reçu de Telegram".to_owned(),
            Self::Damaged => "illisible".to_owned(),
            Self::TooMany => format!("{MAX_IMAGES_PER_MESSAGE} images au plus"),
            Self::Quota => format!("limite de {MAX_ATTACHMENTS_PER_SESSION} images, écrivez /new"),
            Self::DiskFull => "disque presque plein".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
enum Content {
    Image {
        file_id: String,
        /// The name it has when sent as a file.
        name: Option<String>,
    },
    Unread(Why),
}

/// One message of the owner that is not text.
#[derive(Debug, Clone)]
pub(super) struct Item {
    content: Content,
    caption: Option<String>,
    /// The album it belongs to.
    album: Option<String>,
}

/// What `message` carries besides text; `None` for what nobody sent as content (a topic created,
/// a title changed), which is not answered.
pub(super) fn item(message: &Value, relayed: bool) -> Option<Item> {
    let has = |field: &str| message.get(field).is_some();
    // An animation also carries a `document`, and a venue a `location`: the order matters.
    let kinds = [
        ("voice", "les messages vocaux"),
        ("audio", "les fichiers audio"),
        ("video", "les vidéos"),
        ("video_note", "les vidéos"),
        ("animation", "les animations"),
        ("sticker", "les autocollants"),
        ("location", "les positions"),
        ("venue", "les positions"),
        ("contact", "les contacts"),
        ("poll", "les sondages"),
        ("dice", "les dés"),
        ("story", "les stories"),
        ("game", "les jeux"),
        ("paid_media", "les médias payants"),
        ("checklist", "les listes à cocher"),
    ];
    let other = kinds.iter().find(|(field, _)| has(field));
    if other.is_none() && !has("photo") && !has("document") {
        return None;
    }
    let content = if relayed {
        Content::Unread(Why::NotRead("ce qui est transféré"))
    } else if let Some((_, what)) = other {
        Content::Unread(Why::NotRead(what))
    } else if let Some(sizes) = message["photo"].as_array() {
        // The largest size the store takes.
        sizes
            .iter()
            .filter(|size| size["file_size"].as_u64().unwrap_or(0) <= MAX_IMAGE_BYTES as u64)
            .max_by_key(|size| {
                size["width"].as_u64().unwrap_or(0) * size["height"].as_u64().unwrap_or(0)
            })
            .and_then(|size| size["file_id"].as_str())
            .map_or(Content::Unread(Why::Heavy(None)), |file_id| {
                Content::Image {
                    file_id: file_id.to_owned(),
                    name: None,
                }
            })
    } else {
        document(&message["document"])
    };
    Some(Item {
        content,
        caption: message["caption"]
            .as_str()
            .map(str::trim)
            .filter(|caption| !caption.is_empty())
            .map(str::to_owned),
        album: message["media_group_id"].as_str().map(str::to_owned),
    })
}

/// A file he sent: its bytes say whether it is an image; what it says of itself only chooses the
/// words when it is too large to be read.
fn document(document: &Value) -> Content {
    let name = clip(document["file_name"].as_str().unwrap_or("sans nom"), 60);
    let Some(file_id) = document["file_id"].as_str() else {
        return Content::Unread(Why::File(name));
    };
    if document["file_size"].as_u64().unwrap_or(0) <= MAX_IMAGE_BYTES as u64 {
        return Content::Image {
            file_id: file_id.to_owned(),
            name: Some(name),
        };
    }
    let lower = name.to_ascii_lowercase();
    let image = document["mime_type"]
        .as_str()
        .is_some_and(|mime| mime.starts_with("image/"))
        || [".png", ".jpg", ".jpeg", ".webp", ".gif"]
            .iter()
            .any(|end| lower.ends_with(end));
    Content::Unread(if image {
        Why::Heavy(Some(name))
    } else {
        Why::File(name)
    })
}

/// An album being gathered.
#[derive(Debug, Default)]
struct Open {
    items: Vec<Item>,
    /// What he wrote while it was gathered.
    sentences: Vec<String>,
    /// The updates it is made of.
    updates: Vec<i64>,
}

/// The albums being gathered, and the last ones taken.
#[derive(Debug, Default)]
pub(super) struct Albums {
    open: HashMap<String, (Open, Instant)>,
    /// Finished albums, and whether a late item of one has already been told.
    done: VecDeque<(String, bool)>,
}

impl Albums {
    fn finish(&mut self, key: String, told: bool) {
        self.done.push_back((key, told));
        if self.done.len() > ALBUMS_KEPT {
            self.done.pop_front();
        }
    }

    /// Adds `sentence` to the album being gathered in `place`, if one is; the wait is not
    /// prolonged.
    pub(super) fn join(&mut self, place: &str, sentence: &str, update: i64) -> bool {
        let of_place = format!("{place}/");
        let open = self
            .open
            .iter_mut()
            .find(|(key, _)| key.starts_with(&of_place));
        let Some((_, (open, _))) = open else {
            return false;
        };
        open.sentences.push(sentence.to_owned());
        open.updates.push(update);
        true
    }

    pub(super) fn gathering(&self, place: &str) -> bool {
        let of_place = format!("{place}/");
        self.open.keys().any(|key| key.starts_with(&of_place))
    }
}

/// An image received whole and read as one.
struct Image {
    name: String,
    bytes: Vec<u8>,
    /// What names it in the list of what was not read.
    noun: String,
    caption: Option<String>,
}

/// What one message leaves to do once its files are read.
struct Ready {
    service: Service,
    session: SessionId,
    content: Vec<ContentBlock>,
    /// The attachments stored for it.
    stored: Vec<String>,
    /// Whether the conversation was created for it.
    fresh: bool,
}

/// Whether `bytes` start as one of the four raster images the store takes.
fn is_raster(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF8")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

impl Inner {
    /// Takes one non-text message: gathers an album, claims the place and starts its job, or says
    /// at once that the place is not free.
    pub(super) fn dispatch_media(
        self: &Arc<Self>,
        place: Place,
        item: Item,
        update: i64,
        jobs: &mut JoinSet<()>,
    ) {
        let album = item
            .album
            .as_ref()
            .map(|group| format!("{}/{group}", place.key));
        let mut albums = self.albums.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = &album {
            if let Some((open, last)) = albums.open.get_mut(key) {
                open.items.push(item);
                open.updates.push(update);
                *last = Instant::now();
                return;
            }
            if let Some((_, told)) = albums.done.iter_mut().find(|(done, _)| done == key) {
                if std::mem::replace(told, true) {
                    self.received(&[update]);
                } else {
                    self.say(
                        jobs,
                        place.target,
                        "Une partie de l’album est arrivée trop tard. Renvoyez-la.".to_owned(),
                        update,
                    );
                }
                return;
            }
        }
        // What is only refused needs no turn, so no free place.
        if album.is_none()
            && let Content::Unread(why) = &item.content
        {
            self.say(jobs, place.target, why.sentence(), update);
            return;
        }
        let claimed = self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(place.key.clone());
        if !claimed {
            if let Some(key) = album {
                albums.finish(key, true);
            }
            self.say(
                jobs,
                place.target,
                "Pas reçu : le message précédent est encore en cours. Renvoyez quand sa réponse \
                 sera arrivée."
                    .to_owned(),
                update,
            );
            return;
        }
        let claim = Claim {
            inner: Arc::clone(self),
            key: place.key.clone(),
        };
        let mut open = Open {
            items: vec![item],
            updates: vec![update],
            ..Open::default()
        };
        if let Some(key) = album.clone() {
            albums
                .open
                .insert(key, (std::mem::take(&mut open), Instant::now()));
        }
        drop(albums);
        let this = Arc::clone(self);
        jobs.spawn(async move {
            let _claim = claim;
            let open = match album {
                Some(key) => this.gather(&key).await,
                None => open,
            };
            if let Err(error) = this.handle_media(&place, open).await {
                tracing::warn!(%error, "a Telegram message was not answered");
            }
        });
    }

    /// Waits until the album `key` has been quiet for [`ALBUM_QUIET`], then takes it.
    async fn gather(&self, key: &str) -> Open {
        loop {
            let wait = {
                let mut albums = self.albums.lock().unwrap_or_else(|e| e.into_inner());
                let Some((_, last)) = albums.open.get(key) else {
                    return Open::default();
                };
                match ALBUM_QUIET.checked_sub(last.elapsed()) {
                    Some(wait) if !wait.is_zero() => wait,
                    _ => {
                        let open = albums.open.remove(key).map(|(open, _)| open);
                        albums.finish(key.to_owned(), false);
                        return open.unwrap_or_default();
                    }
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Sends a refusal of `update`, whose receipt is kept until he has it.
    fn say(self: &Arc<Self>, jobs: &mut JoinSet<()>, target: Target, text: String, update: i64) {
        let this = Arc::clone(self);
        jobs.spawn(async move {
            if this.tell(&target, &text).await {
                this.received(&[update]);
            }
        });
    }

    /// Sends a notice; one that fails is logged and stops nothing else.
    async fn tell(&self, target: &Target, text: &str) -> bool {
        match self.send(target, text).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "a Telegram notice was not delivered");
                false
            }
        }
    }

    /// Clears the receipts of `updates`: each was submitted to the persona or refused to him.
    pub(super) fn received(&self, updates: &[i64]) {
        let held = self
            .snapshot_state()
            .is_ok_and(|state| updates.iter().any(|id| state.receiving.contains_key(id)));
        if held
            && let Err(error) = self.update_state(|state| {
                state.receiving.retain(|id, _| !updates.contains(id));
            })
        {
            tracing::warn!(%error, "a Telegram receipt was not cleared");
        }
    }

    /// Whether the configuration still has the place `chat_id`, `topic`.
    fn declared(&self, chat_id: i64, topic: Option<i64>) -> bool {
        let private = self.config.private_chat == Some(chat_id) && topic.is_none();
        let forum = self.config.forum.as_ref().map(|forum| forum.chat_id) == Some(chat_id)
            && topic.is_none_or(|topic| self.topics.contains_key(&topic));
        private || forum
    }

    /// Tells what a stop interrupted while it was being received, once per place.
    pub(super) async fn tell_lost(&self) -> Result<(), ChannelError> {
        let receiving = self.snapshot_state()?.receiving;
        let mut lost: BTreeMap<(i64, Option<i64>), Vec<i64>> = BTreeMap::new();
        {
            let ours = self.ours.lock().unwrap_or_else(|e| e.into_inner());
            for (id, place) in receiving {
                if !ours.contains(&id) {
                    lost.entry(place).or_default().push(id);
                }
            }
        }
        for ((chat_id, topic), updates) in lost {
            if self.declared(chat_id, topic) {
                self.send(
                    &Target { chat_id, topic },
                    "Bosco a redémarré pendant qu’il recevait votre envoi : il est perdu. \
                     Renvoyez-le.",
                )
                .await?;
            }
            self.received(&updates);
        }
        Ok(())
    }

    async fn handle_media(&self, place: &Place, open: Open) -> Result<(), ChannelError> {
        let Open {
            items,
            sentences,
            updates,
        } = open;
        // Of an earlier message of this place.
        self.refusals_told(place);
        let Some(ready) = self.receive(place, items, &sentences).await? else {
            // Each refusal was told; a sentence that had no image to go with is said too.
            let told = sentences.is_empty()
                || self
                    .tell(
                        &place.target,
                        "Le message écrit avec l’album n’est pas parti non plus : renvoyez-le.",
                    )
                    .await;
            if told && self.refusals_told(place) {
                self.received(&updates);
            }
            return Ok(());
        };
        let host = PersonaHost::from_core(self.host.upgrade().ok_or(ChannelError::Stopped)?);
        let reply = host
            .say_in(&ready.service, ready.session, ready.content, TURN, || {
                self.received(&updates);
            })
            .await;
        let not_started = matches!(reply, Err(HostError::NotStarted(_)));
        if not_started {
            self.discard(&ready.service, ready.session, &ready.stored, ready.fresh)
                .await;
        }
        self.answer(place, reply).await?;
        if not_started {
            self.received(&updates);
        }
        Ok(())
    }

    /// Removes what was stored for a message that never left, and the conversation created for
    /// it when nothing else was said there meanwhile.
    async fn discard(&self, service: &Service, session: SessionId, stored: &[String], fresh: bool) {
        if let Some(store) = service.attachments() {
            for id in stored {
                if let Err(error) = store.remove(&session.to_string(), id) {
                    tracing::warn!(%error, "an unsent Telegram image was not removed");
                }
            }
        }
        if fresh
            && matches!(service.history().meta(session).await, Ok(Some(meta)) if meta.title.is_none())
        {
            let _ = service.delete(session).await;
        }
    }

    /// Reads the files of one message and keeps its images in the place's conversation; `None`
    /// when there is nothing to say to the persona, the owner having been told why.
    async fn receive(
        &self,
        place: &Place,
        items: Vec<Item>,
        sentences: &[String],
    ) -> Result<Option<Ready>, ChannelError> {
        let album = items.len() > 1;
        let mut refused: Vec<(String, Why)> = Vec::new();
        let mut wanted = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let number = index + 1;
            match item.content {
                Content::Unread(why) => {
                    let noun = match &why {
                        Why::File(name) | Why::Heavy(Some(name)) => {
                            format!("le fichier « {name} »")
                        }
                        _ => format!("l’élément {number}"),
                    };
                    refused.push((noun, why));
                }
                Content::Image { file_id, name } => {
                    let noun = match &name {
                        Some(name) => format!("le fichier « {name} »"),
                        None => format!("l’image {number}"),
                    };
                    if wanted.len() == MAX_IMAGES_PER_MESSAGE {
                        refused.push((noun, Why::TooMany));
                    } else {
                        wanted.push((noun, file_id, name, item.caption));
                    }
                }
            }
        }
        if wanted.is_empty() {
            self.not_read(place, album, &refused).await;
            return Ok(None);
        }
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        let host = PersonaHost::from_core(core);
        let persona = &place.persona;
        if let Err(blocked) = self.free(&host, place).await? {
            self.blocked(place, blocked).await;
            return Ok(None);
        }
        let mut images = Vec::new();
        for (noun, file_id, name, caption) in wanted {
            match self.download(&file_id).await {
                // By the first bytes only: the store decodes it, once.
                Ok(bytes) if is_raster(&bytes) => images.push(Image {
                    name: name.unwrap_or_else(|| "telegram".to_owned()),
                    bytes,
                    noun,
                    caption,
                }),
                Ok(_) => refused.push((noun, name.map_or(Why::Damaged, Why::File))),
                Err(Why::Heavy(_)) => refused.push((noun, Why::Heavy(name))),
                Err(why) => refused.push((noun, why)),
            }
        }
        if images.is_empty() {
            self.not_read(place, album, &refused).await;
            return Ok(None);
        }
        // Asked again: a pause or a card may have come while the files arrived.
        let (service, thread) = match self.free(&host, place).await? {
            Ok(free) => free,
            Err(blocked) => {
                self.blocked(place, blocked).await;
                return Ok(None);
            }
        };
        let Some(store) = service.attachments() else {
            return Err(ChannelError::Request("no attachment store".into()));
        };
        let session = match host.open_conversation(persona, thread).await {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "a Telegram message was not delivered");
                self.refuse(place, "Pas reçu : Bosco n’a pas pu ouvrir la conversation.")
                    .await;
                return Ok(None);
            }
        };
        let fresh = thread != Some(session);
        if let Some((model, sees)) = self.blind_model(&host, place, &service, session).await {
            if fresh {
                self.discard(&service, session, &[], true).await;
            }
            let cannot = match sees {
                Some(_) => "ne lit pas les images",
                None => "n’est pas déclaré comme lisant les images",
            };
            let said = format!(
                "Le modèle « {model} » {cannot} : rien n’est enregistré. S’il les lit, cochez \
                 « Images » pour lui dans Administration › Modèles, sinon choisissez un modèle \
                 qui les lit."
            );
            self.refuse(place, &said).await;
            return Ok(None);
        }
        let data = host.core().dirs.data_dir.clone();
        let keep_free = self.keep_free;
        let kept = tokio::task::spawn_blocking(move || {
            let mut stored = Vec::new();
            let mut captions = Vec::new();
            let mut lost = Vec::new();
            for image in images {
                let needed = keep_free.saturating_add(image.bytes.len() as u64);
                if !assistant_engine::available_bytes(&data).is_ok_and(|free| free >= needed) {
                    lost.push((image.noun, Why::DiskFull));
                    continue;
                }
                match store.insert(&session.to_string(), Some(&image.name), &image.bytes) {
                    Ok(kept) => {
                        stored.push(kept);
                        captions.extend(image.caption);
                    }
                    Err(AttachmentError::Quota(_)) => lost.push((image.noun, Why::Quota)),
                    Err(error) => {
                        tracing::warn!(%error, "a Telegram image was not stored");
                        lost.push((image.noun, Why::Damaged));
                    }
                }
            }
            (stored, captions, lost)
        })
        .await;
        let (stored, mut words, lost) =
            kept.map_err(|_| ChannelError::Request("storing an image stopped".into()))?;
        refused.extend(lost);
        if !refused.is_empty() {
            self.not_read(place, album, &refused).await;
        }
        if stored.is_empty() {
            if fresh {
                self.discard(&service, session, &[], true).await;
            }
            return Ok(None);
        }
        // Only the captions of what is delivered, then what he wrote after the album.
        words.extend_from_slice(sentences);
        let ids = stored
            .iter()
            .map(|image| image.attachment_id.clone())
            .collect();
        let mut content: Vec<ContentBlock> = stored.into_iter().map(ContentBlock::Image).collect();
        if !words.is_empty() {
            let text = OwnerText::authenticated(words.join("\n"));
            content.insert(
                0,
                ContentBlock::Text {
                    text: text.as_str().to_owned(),
                },
            );
        }
        Ok(Some(Ready {
            service,
            session,
            content,
            stored: ids,
            fresh,
        }))
    }

    async fn blocked(&self, place: &Place, blocked: Blocked) {
        let why = match blocked {
            Blocked::NotRunning => "ce persona ne tourne pas.",
            Blocked::Paused => {
                "ce persona est en pause. Reprenez-le dans « Personas », puis renvoyez."
            }
            Blocked::Waiting => {
                "la conversation attend votre réponse à une carte. Répondez sur la page de Bosco, \
                 puis renvoyez."
            }
            Blocked::Running => {
                "la conversation travaille encore sur un tour précédent. Renvoyez quand sa \
                 réponse sera arrivée."
            }
        };
        self.refuse(place, &format!("Pas reçu : {why}")).await;
    }

    /// One message saying what was not read, and why.
    async fn not_read(&self, place: &Place, album: bool, refused: &[(String, Why)]) {
        let Some((_, first)) = refused.first() else {
            return;
        };
        let same = refused.iter().all(|(_, why)| why == first);
        let said = if !album || (same && matches!(first, Why::NotRead(_))) {
            first.sentence()
        } else {
            let list: Vec<String> = refused
                .iter()
                .map(|(noun, why)| format!("{noun} ({})", why.short()))
                .collect();
            format!("Non lu : {}. {PAGE_TAKES}", list.join(", "))
        };
        self.refuse(place, &said).await;
    }

    /// Sends a refusal of the message under way; its receipt is kept if it does not reach him.
    async fn refuse(&self, place: &Place, text: &str) {
        if !self.tell(&place.target, text).await {
            self.untold
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(place.key.clone());
        }
    }

    /// Whether no refusal of this message failed to reach him; forgets it.
    fn refusals_told(&self, place: &Place) -> bool {
        !self
            .untold
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&place.key)
    }

    /// The model of conversation `session` when it does not take images.
    async fn blind_model(
        &self,
        host: &PersonaHost,
        place: &Place,
        service: &Service,
        session: SessionId,
    ) -> Option<(String, Option<bool>)> {
        let model = service.session_summary(session).await.ok()?.model;
        let sees = service
            .resolve_model_metadata(&host.workspace(&place.persona), &model)
            .await
            .ok()
            .and_then(|resolved| resolved.images);
        (sees != Some(true)).then_some((model, sees))
    }

    /// The bytes of one file, at most [`MAX_IMAGE_BYTES`] of them.
    async fn download(&self, file_id: &str) -> Result<Vec<u8>, Why> {
        let body = json!({"file_id": file_id});
        let mut attempt = 1;
        let file = loop {
            match self.call("getFile", &body).await {
                Err(ChannelError::RateLimited(wait))
                    if attempt < super::SEND_ATTEMPTS && wait <= super::MAX_RETRY_WAIT =>
                {
                    attempt += 1;
                    tokio::time::sleep(wait).await;
                }
                other => break other.map_err(|_| Why::Gone)?,
            }
        };
        let path = file["file_path"].as_str().ok_or(Why::Gone)?;
        let url = format!("{}/file/bot{}/{path}", self.api, self.token);
        // The client follows no redirect: the token goes to the Bot API alone.
        let mut response = self
            .client
            .get(url)
            .timeout(self.download_timeout)
            .send()
            .await
            .map_err(|_| Why::Gone)?;
        if !response.status().is_success() {
            return Err(Why::Gone);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Why::Gone)? {
            if bytes.len() + chunk.len() > MAX_IMAGE_BYTES {
                return Err(Why::Heavy(None));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}
