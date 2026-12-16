//! `TelegramChannel`: the outbound side of the delivery contract over the Bot API client.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::menu::Item;
use lobstah_core::channel::typing::ACTION;
use lobstah_core::channel::utf16_len;
use lobstah_core::channel::{MESSAGE_UNITS, Outgoing, TITLE_UNITS, Title};
use lobstah_delivery::{
    Channel, ChannelName, CommandSpec, DeliveryError, FileRef, IconSet, Limits, MessageRef, Outbound, SurfaceRef,
    Urgency,
};

use crate::callback::DATA_MAX;
use crate::cards::Button;
use crate::client::{BotClient, BotTransport};
use crate::deliver_error::{map_error, mapped, refuse};
use crate::ids;
use crate::menu::SCOPES;
use crate::photo_rules::{CAPTION_UNITS, MAX_PHOTO_BYTES, over_limit};
use crate::topic_icon::{FETCH_RETRY_MS, find_id};

/// What Telegram takes and does today. The edit and file download calls are not built, so those are false.
pub const LIMITS: Limits = Limits {
    max_text: MESSAGE_UNITS,
    max_title: TITLE_UNITS,
    max_caption: CAPTION_UNITS,
    max_file_bytes: MAX_PHOTO_BYTES,
    max_action_id: DATA_MAX,
    min_send_gap_ms: 0,
    typing: true,
    state_icon: true,
    command_menu: true,
    edit: false,
    files_in: false,
    files_out: true,
};

/// The wait after a failed icon list fetch (`topic_icon::FETCH_RETRY_MS`).
const ICON_RETRY: Duration = Duration::from_millis(FETCH_RETRY_MS.unsigned_abs());

/// The icon list of one topic sticker fetch: (emoji, custom emoji id).
type Stickers = Vec<(String, String)>;

/// One Telegram chat. It holds the client, the chat id and the fetched icon list.
pub struct TelegramChannel<T> {
    client: BotClient<T>,
    chat_id: i64,
    stickers: Mutex<Option<Stickers>>,
    /// When the last icon list fetch failed.
    list_failed_at: Mutex<Option<Instant>>,
}

impl<T: BotTransport> TelegramChannel<T> {
    pub const fn new(client: BotClient<T>, chat_id: i64) -> Self {
        Self { client, chat_id, stickers: Mutex::new(None), list_failed_at: Mutex::new(None) }
    }

    fn place(&self, s: &SurfaceRef) -> Result<(i64, i64), DeliveryError> {
        match ids::ids_of(s) {
            Some(p) if s.channel == ids::CHANNEL => Ok(p),
            _ => refuse("not a Telegram surface"),
        }
    }

    fn message_place(&self, at: &MessageRef) -> Result<(i64, i64), DeliveryError> {
        let (chat, _) = self.place(&at.surface)?;
        ids::message_id(&at.id).map(|m| (chat, m)).map_or_else(|| refuse("not a Telegram message"), Ok)
    }

    fn sticker_list(&self) -> Result<Stickers, DeliveryError> {
        if let Some(list) = self.stickers.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Ok(list);
        }
        let failed = *self.list_failed_at.lock().unwrap_or_else(PoisonError::into_inner);
        if failed.is_some_and(|at| at.elapsed() < ICON_RETRY) {
            return Err(DeliveryError::Down("the icon list failed a moment ago".to_owned()));
        }
        match mapped(self.client.forum_topic_icon_stickers()) {
            Ok(list) => {
                *self.stickers.lock().unwrap_or_else(PoisonError::into_inner) = Some(list.clone());
                Ok(list)
            }
            Err(e) => {
                *self.list_failed_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                Err(e)
            }
        }
    }

    /// Sets the topic icon. The default icon is an empty id, which removes it. A missing sticker leaves it as is.
    fn apply_icon(&self, chat: i64, thread_id: i64, icon: Icon) -> Result<(), DeliveryError> {
        let id = if icon == Icon::Default {
            String::new()
        } else {
            let list = self.sticker_list()?;
            let pairs: Vec<(&str, &str)> = list.iter().map(|(e, i)| (e.as_str(), i.as_str())).collect();
            match find_id(&pairs, icon) {
                Some(id) => id.to_owned(),
                None => return Ok(()),
            }
        };
        mapped(self.client.set_topic_icon(chat, thread_id, &id))
    }

    /// The title edit that comes before another step. A title that did not change is no failure.
    fn retitle_at(&self, chat: i64, thread_id: i64, title: &Title) -> Result<(), DeliveryError> {
        match mapped(self.client.edit_forum_topic(chat, thread_id, title)) {
            Err(DeliveryError::Unchanged) => Ok(()),
            other => other,
        }
    }
}

fn keyboard(msg: &Outbound) -> Option<Vec<Vec<Button>>> {
    let card = msg.card.as_ref()?;
    let row = |r: &Vec<lobstah_delivery::Button>| {
        r.iter()
            .map(|b| Button { text: b.label.as_str().to_owned(), callback_data: b.action.as_str().to_owned() })
            .collect()
    };
    Some(card.rows.iter().map(row).collect())
}

impl<T: BotTransport + Send + Sync> Channel for TelegramChannel<T> {
    fn name(&self) -> ChannelName {
        ids::CHANNEL
    }

    fn limits(&self) -> &Limits {
        &LIMITS
    }

    fn open_surface(&self, title: &Title, icon: Icon) -> Result<SurfaceRef, DeliveryError> {
        let made = mapped(self.client.create_forum_topic(self.chat_id, title))?;
        // The icon is cosmetic. A failure must not make the caller create the topic twice.
        if icon != Icon::Default {
            let _ = self.apply_icon(self.chat_id, made.thread_id, icon);
        }
        Ok(ids::surface(self.chat_id, made.thread_id))
    }

    fn send(&self, to: &SurfaceRef, msg: &Outbound) -> Result<MessageRef, DeliveryError> {
        let (chat, thread) = self.place(to)?;
        let rows = keyboard(msg);
        let sent = mapped(self.client.send_with_keyboard(chat, thread, &msg.text, !msg.alert, rows.as_deref()))?;
        Ok(MessageRef { surface: to.clone(), id: ids::message(sent.message_id) })
    }

    fn edit(&self, _at: &MessageRef, _msg: &Outbound) -> Result<(), DeliveryError> {
        refuse("this channel does not edit a message yet")
    }

    fn clear_buttons(&self, at: &MessageRef, urgency: Urgency) -> Result<(), DeliveryError> {
        let (chat, message) = self.message_place(at)?;
        mapped(match urgency {
            Urgency::Normal => self.client.clear_buttons(chat, message),
            Urgency::Quick => self.client.clear_buttons_quick(chat, message),
        })
    }

    fn set_state(&self, surface: &SurfaceRef, title: &Title, icon: Icon) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        self.retitle_at(chat, thread, title)?;
        self.apply_icon(chat, thread, icon)
    }

    fn retitle(&self, surface: &SurfaceRef, title: &Title) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        mapped(self.client.edit_forum_topic(chat, thread, title))
    }

    fn close(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        mapped(self.client.close_forum_topic(chat, thread))
    }

    fn delete(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        mapped(self.client.delete_forum_topic(chat, thread))
    }

    fn reopen(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        mapped(self.client.reopen_forum_topic(chat, thread))
    }

    fn set_icon(&self, surface: &SurfaceRef, icon: Icon) -> Result<IconSet, DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        let id = if icon == Icon::Default {
            String::new()
        } else {
            // A list that cannot be had now, or lacks the emoji, leaves the icon as it is.
            let Ok(list) = self.sticker_list() else { return Ok(IconSet::Missing) };
            let pairs: Vec<(&str, &str)> = list.iter().map(|(e, i)| (e.as_str(), i.as_str())).collect();
            match find_id(&pairs, icon) {
                Some(id) => id.to_owned(),
                None => return Ok(IconSet::Missing),
            }
        };
        mapped(self.client.set_topic_icon(chat, thread, &id)).map(|()| IconSet::Set)
    }

    fn typing(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        let (chat, thread) = self.place(surface)?;
        mapped(self.client.send_chat_action(chat, thread, ACTION))
    }

    fn sync_commands(&self, commands: &[CommandSpec]) -> Result<(), DeliveryError> {
        let items: Vec<Item> = commands.iter().map(|c| Item { name: c.name, text: c.help }).collect();
        SCOPES.iter().try_for_each(|scope| mapped(self.client.set_my_commands(scope, &items)))
    }

    fn answer_tap(&self, token: &str, note: &Outgoing) -> Result<(), DeliveryError> {
        mapped(self.client.answer_callback_query(token, note.as_str()))
    }

    fn fetch_file(&self, _file: &FileRef, _max_bytes: u64) -> Result<Vec<u8>, DeliveryError> {
        refuse("this channel does not download a file yet")
    }

    fn identity(&self) -> Result<String, DeliveryError> {
        let me = self.client.get_me().map_err(|e| map_error(&e))?;
        Ok(me.username.map_or_else(|| me.id.to_string(), |u| format!("@{u}")))
    }

    fn send_file(
        &self,
        to: &SurfaceRef,
        name: &Outgoing,
        ext: &str,
        bytes: &[u8],
        caption: &Outgoing,
    ) -> Result<MessageRef, DeliveryError> {
        let (chat, thread) = self.place(to)?;
        if u64::try_from(bytes.len()).map_or(true, over_limit) {
            return refuse("the file is over the size limit");
        }
        if utf16_len(caption.as_str()) > LIMITS.max_caption {
            return refuse("the caption is over the size limit");
        }
        let cap = (!caption.as_str().is_empty()).then_some(caption);
        let original = if ext.is_empty() { "file".to_owned() } else { format!("file.{ext}") };
        let sent = mapped(self.client.send_photo(chat, thread, cap, name.as_str(), &original, bytes))?;
        Ok(MessageRef { surface: to.clone(), id: ids::message(sent.message_id) })
    }
}
