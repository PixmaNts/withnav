//! What the owner sends that is not text: photos and images reach the persona as the page's
//! images do, an album as one message, and everything else is answered with what Bosco does not
//! read here. Nothing he sends in one of his places stays without an answer.
//!
//! The download address holds the bot token: no error of a download is kept or shown.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::task::JoinSet;
use withnav_client_api::command::ContentBlock;
use withnav_harness::session::attachments::{
    AttachmentError, MAX_ATTACHMENTS_PER_SESSION, MAX_IMAGE_BYTES, MAX_IMAGES_PER_MESSAGE, inspect,
};
use withnav_harness::session::{Service, SessionId};

use super::{Blocked, ChannelError, Claim, Inner, Place, TURN, Target, clip};
use crate::persona_host::{OwnerText, PersonaHost};

/// How long an album is waited for after its last item: Telegram sends each as its own update.
const ALBUM_QUIET: Duration = Duration::from_secs(2);
/// How many finished albums are remembered, to tell a late item from a new album.
const ALBUMS_KEPT: usize = 32;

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
            Self::NotRead(what) => {
                format!("Bosco ne lit pas encore {what} ici. La page de Bosco prend des fichiers.")
            }
            Self::File(name) => format!(
                "Bosco ne lit pas encore le fichier « {name} » ici. La page de Bosco prend des \
                 fichiers : joignez-le là."
            ),
            Self::Heavy(None) => "L’image est trop lourde (3,75 Mo au plus). Réduisez-la, ou \
                                  joignez-la sur la page de Bosco."
                .to_owned(),
            Self::Heavy(Some(name)) => format!(
                "Le fichier « {name} » est trop lourd pour une image (3,75 Mo au plus). \
                 Réduisez-le, envoyez-le comme photo, ou joignez-le sur la page de Bosco."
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

/// The albums being gathered, and the last ones taken.
#[derive(Debug, Default)]
pub(super) struct Albums {
    open: HashMap<String, (Vec<Item>, Instant)>,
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
}

/// An image received whole and read as one.
struct Image {
    name: String,
    bytes: Vec<u8>,
    /// What names it in the list of what was not read.
    noun: String,
}

/// What one message leaves to do once its files are read.
struct Ready {
    service: Service,
    session: SessionId,
    content: Vec<ContentBlock>,
}

impl Inner {
    /// Takes one non-text message: gathers an album, claims the place and starts its job, or says
    /// at once that the place is not free.
    pub(super) fn dispatch_media(
        self: &Arc<Self>,
        place: Place,
        item: Item,
        jobs: &mut JoinSet<()>,
    ) {
        let album = item
            .album
            .as_ref()
            .map(|group| format!("{}/{group}", place.key));
        let mut albums = self.albums.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = &album {
            if let Some((items, last)) = albums.open.get_mut(key) {
                items.push(item);
                *last = Instant::now();
                return;
            }
            if let Some((_, told)) = albums.done.iter_mut().find(|(done, _)| done == key) {
                if !std::mem::replace(told, true) {
                    self.say(
                        jobs,
                        place.target,
                        "Une partie de l’album est arrivée trop tard. Renvoyez-la.".to_owned(),
                    );
                }
                return;
            }
        }
        // What is only refused needs no turn, so no free place.
        let needs_turn = album.is_some() || matches!(item.content, Content::Image { .. });
        if !needs_turn {
            let Content::Unread(why) = item.content else {
                return;
            };
            self.say(jobs, place.target, why.sentence());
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
            );
            return;
        }
        let claim = Claim {
            inner: Arc::clone(self),
            key: place.key.clone(),
        };
        let first = match album.clone() {
            Some(key) => {
                albums.open.insert(key, (vec![item], Instant::now()));
                None
            }
            None => Some(item),
        };
        drop(albums);
        // Written before the job starts: a stop before the files are kept is told at the next
        // start.
        let target = place.target;
        if let Err(error) = self.update_state(|state| {
            state
                .receiving
                .insert(place.key.clone(), (target.chat_id, target.topic));
        }) {
            tracing::warn!(%error, "a Telegram message being received was not noted");
        }
        let this = Arc::clone(self);
        jobs.spawn(async move {
            let _claim = claim;
            let items = match (first, album) {
                (Some(item), _) => vec![item],
                (None, Some(key)) => this.gather(&key).await,
                (None, None) => return,
            };
            if let Err(error) = this.handle_media(&place, items).await {
                tracing::warn!(%error, "a Telegram message was not answered");
            }
        });
    }

    /// Waits until the album `key` has been quiet for [`ALBUM_QUIET`], then takes it.
    async fn gather(&self, key: &str) -> Vec<Item> {
        loop {
            let wait = {
                let mut albums = self.albums.lock().unwrap_or_else(|e| e.into_inner());
                let Some((_, last)) = albums.open.get(key) else {
                    return Vec::new();
                };
                match ALBUM_QUIET.checked_sub(last.elapsed()) {
                    Some(wait) if !wait.is_zero() => wait,
                    _ => {
                        let items = albums.open.remove(key).map(|(items, _)| items);
                        albums.finish(key.to_owned(), false);
                        return items.unwrap_or_default();
                    }
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    fn say(self: &Arc<Self>, jobs: &mut JoinSet<()>, target: Target, text: String) {
        let this = Arc::clone(self);
        jobs.spawn(async move {
            if let Err(error) = this.send(&target, &text).await {
                tracing::warn!(%error, "a Telegram notice was not delivered");
            }
        });
    }

    /// Tells, once, what a stop interrupted while it was being received.
    pub(super) async fn tell_lost(&self) -> Result<(), ChannelError> {
        if self.snapshot_state()?.receiving.is_empty() {
            return Ok(());
        }
        let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let lost = self.update_state(|state| {
            let gone: Vec<String> = state
                .receiving
                .keys()
                .filter(|key| !busy.contains(*key))
                .cloned()
                .collect();
            gone.iter()
                .filter_map(|key| state.receiving.remove(key))
                .collect::<Vec<_>>()
        })?;
        for (chat_id, topic) in lost {
            self.send(
                &Target { chat_id, topic },
                "Bosco a redémarré pendant qu’il recevait votre envoi : il est perdu. \
                 Renvoyez-le.",
            )
            .await?;
        }
        Ok(())
    }

    async fn handle_media(&self, place: &Place, items: Vec<Item>) -> Result<(), ChannelError> {
        let ready = self.receive(place, items).await;
        // Kept in the conversation, or refused and said: nothing is left to lose.
        self.update_state(|state| {
            state.receiving.remove(&place.key);
        })?;
        let Some(ready) = ready? else {
            return Ok(());
        };
        let host = PersonaHost::from_core(self.host.upgrade().ok_or(ChannelError::Stopped)?);
        let reply = host
            .say_in(&ready.service, ready.session, ready.content, TURN)
            .await;
        self.answer(place, reply).await
    }

    /// Reads the files of one message and keeps its images in the place's conversation; `None`
    /// when there is nothing to say to the persona, the owner having been told why.
    async fn receive(
        &self,
        place: &Place,
        items: Vec<Item>,
    ) -> Result<Option<Ready>, ChannelError> {
        let album = items.len() > 1;
        let caption: Vec<String> = items.iter().filter_map(|i| i.caption.clone()).collect();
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
                        wanted.push((noun, file_id, name));
                    }
                }
            }
        }
        if wanted.is_empty() {
            self.not_read(place, album, &refused).await?;
            return Ok(None);
        }
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        let host = PersonaHost::from_core(core);
        let persona = &place.persona;
        let (service, thread) = match self.free(&host, place).await? {
            Ok(free) => free,
            Err(blocked) => {
                let why = match blocked {
                    Blocked::NotRunning => "ce persona ne tourne pas.",
                    Blocked::Paused => {
                        "ce persona est en pause. Reprenez-le dans « Personas », puis renvoyez."
                    }
                    Blocked::Waiting => {
                        "la conversation attend votre réponse à une carte. Répondez sur la page de \
                         Bosco, puis renvoyez."
                    }
                    Blocked::Running => {
                        "la conversation travaille encore sur un tour précédent. Renvoyez quand sa \
                         réponse sera arrivée."
                    }
                };
                self.send(&place.target, &format!("Pas reçu : {why}"))
                    .await?;
                return Ok(None);
            }
        };
        let mut images = Vec::new();
        for (noun, file_id, name) in wanted {
            let read = match self.download(&file_id).await {
                Ok(bytes) => match inspect(&bytes) {
                    Ok(_) => Ok(bytes),
                    Err(AttachmentError::Unsupported(_)) if name.is_some() => {
                        Err(Why::File(name.clone().unwrap_or_default()))
                    }
                    Err(_) => Err(Why::Damaged),
                },
                Err(Why::Heavy(_)) => Err(Why::Heavy(name.clone())),
                Err(why) => Err(why),
            };
            match read {
                Ok(bytes) => images.push(Image {
                    name: name.unwrap_or_else(|| "telegram".to_owned()),
                    bytes,
                    noun,
                }),
                Err(why) => refused.push((noun, why)),
            }
        }
        if images.is_empty() {
            self.not_read(place, album, &refused).await?;
            return Ok(None);
        }
        let Some(store) = service.attachments() else {
            return Err(ChannelError::Request("no attachment store".into()));
        };
        let session = match host.open_conversation(persona, thread).await {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "a Telegram message was not delivered");
                self.send(
                    &place.target,
                    "Pas reçu : Bosco n’a pas pu ouvrir la conversation.",
                )
                .await?;
                return Ok(None);
            }
        };
        let fresh = thread != Some(session);
        if let Some(model) = self.blind_model(&host, place, &service, session).await {
            if fresh {
                let _ = service.delete(session).await;
            }
            let said = format!(
                "Le modèle « {model} » ne lit pas les images : rien n’est enregistré. S’il les lit, \
                 cochez « Images » pour lui dans Administration › Modèles, sinon choisissez un \
                 modèle qui les lit."
            );
            self.send(&place.target, &said).await?;
            return Ok(None);
        }
        let data = host.core().dirs.data_dir.clone();
        let kept = tokio::task::spawn_blocking(move || {
            let mut content = Vec::new();
            let mut lost = Vec::new();
            for image in images {
                let needed = crate::web::KEEP_FREE.saturating_add(image.bytes.len() as u64);
                if !assistant_engine::available_bytes(&data).is_ok_and(|free| free >= needed) {
                    lost.push((image.noun, Why::DiskFull));
                    continue;
                }
                match store.insert(&session.to_string(), Some(&image.name), &image.bytes) {
                    Ok(stored) => content.push(ContentBlock::Image(stored)),
                    Err(AttachmentError::Quota(_)) => lost.push((image.noun, Why::Quota)),
                    Err(error) => {
                        tracing::error!(%error, "a Telegram image was not stored");
                        lost.push((image.noun, Why::Damaged));
                    }
                }
            }
            (content, lost)
        })
        .await;
        let (mut content, lost) =
            kept.map_err(|_| ChannelError::Request("storing an image stopped".into()))?;
        refused.extend(lost);
        if !refused.is_empty() {
            self.not_read(place, album, &refused).await?;
        }
        if content.is_empty() {
            if fresh {
                let _ = service.delete(session).await;
            }
            return Ok(None);
        }
        if !caption.is_empty() {
            let text = OwnerText::authenticated(caption.join("\n"));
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
        }))
    }

    /// One message saying what was not read, and why.
    async fn not_read(
        &self,
        place: &Place,
        album: bool,
        refused: &[(String, Why)],
    ) -> Result<(), ChannelError> {
        let Some((_, first)) = refused.first() else {
            return Ok(());
        };
        let same = refused.iter().all(|(_, why)| why == first);
        let said = if !album || (same && matches!(first, Why::NotRead(_))) {
            first.sentence()
        } else {
            let list: Vec<String> = refused
                .iter()
                .map(|(noun, why)| format!("{noun} ({})", why.short()))
                .collect();
            format!(
                "Non lu : {}. La page de Bosco prend des fichiers.",
                list.join(", ")
            )
        };
        self.send(&place.target, &said).await
    }

    /// The model of conversation `session` when it does not take images.
    async fn blind_model(
        &self,
        host: &PersonaHost,
        place: &Place,
        service: &Service,
        session: SessionId,
    ) -> Option<String> {
        let model = service.session_summary(session).await.ok()?.model;
        let sees = service
            .resolve_model_metadata(&host.workspace(&place.persona), &model)
            .await
            .ok()
            .and_then(|resolved| resolved.images);
        (sees != Some(true)).then_some(model)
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
