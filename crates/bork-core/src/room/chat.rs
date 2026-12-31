//! 聊天只属于这一次入房。快照共享正文和图片，成员离线不影响其他人已有的副本。
use super::*;
use std::fmt;
use std::sync::OnceLock;
mod wire;
use wire::Command;

pub const MAX_CHAT_CHARS: usize = 1000;
pub const MAX_CHAT_IMAGE_SIDE: u16 = 1600;
pub const MAX_CHAT_IMAGE_BYTES: usize = 512 * 1024;
const MAX_MESSAGES: usize = 200;
const MAX_CONTENT: usize = 8 * 1024 * 1024;
const BATCH: usize = 32; // 一次请求的编号可以装进一个可靠分片。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatError {
    Invalid,
    Busy,
    Disconnected,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChatImage {
    pub width: u16,
    pub height: u16,
    pub data: Bytes, // JPEG。图片到达前此处为空，界面可按宽高预留位置。
}

impl fmt::Debug for ChatImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.data.len())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub author: PeerId,
    pub peer: Option<PeerId>, // 本机视角的私聊对方。房间消息为 None。
    pub sequence: u64,
    pub nickname: Arc<str>,
    pub sent_at: i64, // Unix 毫秒，仅供显示。
    pub text: Arc<str>,
    pub image: Option<ChatImage>,
    pub file: Option<TransferId>, // 仅供本机界面查找文件记录，不参加图文同步。
}

impl fmt::Debug for ChatMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatMessage")
            .field("id", &self.id())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Id {
    sequence: u64,
    author: PeerId,
    private: bool, // 请求和答复都要匹配范围，不能用房间消息的编号取私聊图片。
}

impl ChatMessage {
    pub(super) fn id(&self) -> Id {
        Id {
            sequence: self.sequence,
            author: self.author,
            private: self.peer.is_some(),
        }
    }

    fn available_to(&self, target: PeerId) -> bool {
        // 只有原作者可以为私聊对方补发消息和图片。
        self.peer
            .is_none_or(|peer| peer == target && peer != self.author)
    }

    fn size(&self) -> usize {
        self.nickname.len()
            + self.text.len()
            + self.image.as_ref().map_or(0, |image| image.data.len())
    }

    fn complete(&self) -> bool {
        self.image
            .as_ref()
            .is_none_or(|image| !image.data.is_empty())
    }

    fn valid(&self) -> bool {
        (self.image.is_some() || !self.text.is_empty())
            && self.text.trim() == &*self.text
            && self.text.chars().count() <= MAX_CHAT_CHARS
            && !self
                .text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
            && self.image.as_ref().is_none_or(ChatImage::valid_size)
    }
}

impl ChatImage {
    fn valid_size(&self) -> bool {
        let side = 1..=MAX_CHAT_IMAGE_SIDE;
        side.contains(&self.width) && side.contains(&self.height)
    }

    fn accepts(&self, jpeg: &[u8]) -> bool {
        jpeg.len() <= MAX_CHAT_IMAGE_BYTES && jpeg_size(jpeg) == Some((self.width, self.height))
    }
}

// 仅核对编码器输出的基线或渐进 JPEG 帧头，在网络线程上不解码像素。
fn jpeg_size(jpeg: &[u8]) -> Option<(u16, u16)> {
    let mut data = jpeg
        .strip_prefix(&[0xff, 0xd8])?
        .strip_suffix(&[0xff, 0xd9])?;
    loop {
        let (&marker, rest) = data.strip_prefix(&[0xff])?.split_first()?;
        let size = u16::from_be_bytes(*rest.first_chunk()?) as usize;
        let (segment, tail) = rest.split_at_checked(size)?;
        if matches!(marker, 0xc0 | 0xc2) {
            let [_, _, 8, h1, h2, w1, w2, _, ..] = *segment else {
                return None;
            };
            return Some((u16::from_be_bytes([w1, w2]), u16::from_be_bytes([h1, h2])));
        }
        if marker == 0xda || size < 2 {
            return None;
        }
        data = tail;
    }
}

#[derive(Default)]
pub(super) struct PeerChat {
    offers: BTreeSet<Id>,
    fetching: Option<Request>, // 同一会话最多等一份有序答复。图片可直接发送共享的 JPEG 字节。
}

enum Request {
    History(Vec<Id>),
    Image(Id),
}

impl PeerChat {
    fn offer(&mut self, ids: impl IntoIterator<Item = Id>) {
        self.offers.extend(ids);
        while self.offers.len() > MAX_MESSAGES {
            self.offers.pop_first();
        }
    }

    fn request(&mut self, chat: &Chat) -> Option<Bytes> {
        if self.offers.is_empty() {
            return None;
        }
        self.offers.retain(|id| chat.needs(*id));
        let ids: Vec<_> = self
            .offers
            .iter()
            .rev()
            .copied()
            .filter(|&id| chat.get(id).is_none())
            .take(BATCH)
            .collect();
        if ids.is_empty() {
            let id = self.offers.pop_last()?;
            self.fetching = Some(Request::Image(id));
            return Some(wire::ids(Command::Image, [id]));
        }
        let request = wire::ids(Command::History, ids.iter().copied());
        for id in &ids {
            self.offers.remove(id);
        }
        self.fetching = Some(Request::History(ids));
        Some(request)
    }
}

#[derive(Default)]
pub(super) struct Chat {
    messages: Arc<Vec<ChatMessage>>,
    timeline: OnceLock<Arc<Vec<ChatMessage>>>,
    evicted: Option<Id>,
}

impl Chat {
    pub(super) fn evicted(&self, message: &ChatMessage) -> bool {
        self.evicted.is_some_and(|old| message.id() <= old)
    }

    pub(super) fn files_changed(&mut self) {
        self.timeline.take();
    }

    fn lookup(&self, id: Id) -> Option<usize> {
        self.position(id)
            .ok()
            .filter(|&at| self.messages[at].id() == id)
    }

    fn get(&self, id: Id) -> Option<&ChatMessage> {
        self.lookup(id).map(|at| &self.messages[at])
    }

    fn for_peer(&self, id: Id, peer: PeerId) -> Option<&ChatMessage> {
        self.get(id).filter(|m| m.available_to(peer))
    }

    fn needs(&self, id: Id) -> bool {
        self.evicted.is_none_or(|old| id > old) && self.get(id).is_none_or(|m| !m.complete())
    }

    fn image(&self, id: Id, peer: PeerId) -> Option<Bytes> {
        let data = &self.for_peer(id, peer)?.image.as_ref()?.data;
        (!data.is_empty()).then(|| data.clone())
    }

    fn attach(&mut self, id: Id, data: Bytes) -> bool {
        let Some(at) = self.lookup(id) else {
            return false;
        };
        let Some(image) = &self.messages[at].image else {
            return false;
        };
        if !image.data.is_empty() || !image.accepts(&data) {
            return false;
        }
        let updated = ChatImage {
            data,
            ..image.clone()
        };
        Arc::make_mut(&mut self.messages)[at].image = Some(updated);
        self.trim();
        true
    }

    fn position(&self, id: Id) -> Result<usize, usize> {
        // 同一作者的所有对话共用一套序号。范围不同也不能插入重复记录。
        self.messages
            .binary_search_by_key(&(id.sequence, id.author), |m| (m.sequence, m.author))
    }

    fn insert(&mut self, message: ChatMessage) -> bool {
        let id = message.id();
        if self.evicted.is_some_and(|old| id <= old) {
            return false;
        }
        let Err(at) = self.position(id) else {
            return false;
        };
        Arc::make_mut(&mut self.messages).insert(at, message);
        self.trim();
        self.evicted.is_none_or(|old| old < id)
    }

    fn trim(&mut self) {
        self.timeline.take();
        let mut size = 0;
        let messages = Arc::make_mut(&mut self.messages);
        let keep = messages
            .iter()
            .rev()
            .take(MAX_MESSAGES)
            .take_while(|m| {
                size += m.size();
                size <= MAX_CONTENT
            })
            .count();
        let remove = messages.len() - keep;
        if remove > 0 {
            self.evicted = Some(messages[remove - 1].id());
            messages.drain(..remove);
        }
    }
}

impl Room {
    // 文件和图文走不同的同步通道，只在本机用同一条历史边界。仍在收发的卡片
    // 即使跨过了边界也保留到任务结束。清理卡片不会释放正在提供的共享源。
    pub(super) fn trim_chat(&mut self) {
        if self.files.is_empty() {
            return;
        }
        let mut cutoff = self.chat.evicted;
        if self.files.len() + self.chat.messages.len() > MAX_MESSAGES {
            let limit = self
                .chat()
                .iter()
                .rev()
                .nth(MAX_MESSAGES)
                .map(ChatMessage::id);
            cutoff = cutoff.max(limit);
        }
        let Some(old) = cutoff else { return };
        let before = self.files.len();
        self.files.retain(|entry| entry.keep_card(old));
        let drop_count = self.chat.messages.partition_point(|m| m.id() <= old);
        if drop_count > 0 {
            Arc::make_mut(&mut self.chat.messages).drain(..drop_count);
        }
        if before != self.files.len() || drop_count > 0 {
            self.chat.files_changed();
        }
        self.chat.evicted = Some(old);
    }

    pub fn chat(&self) -> &Arc<Vec<ChatMessage>> {
        // 文件只在生成界面快照时合入，定向文件不会出现在任何人的历史同步响应里。
        // 文件进度单独刷新，不会使移动端重新取得所有图片。
        if self.files.is_empty() {
            return &self.chat.messages;
        }
        self.chat.timeline.get_or_init(|| {
            let mut result = self.chat.messages.as_ref().clone();
            result.extend(self.files.iter().filter_map(file::Entry::card).cloned());
            result.sort_by_key(ChatMessage::id);
            Arc::new(result)
        })
    }

    pub(super) fn new_message(&self, sent_at: i64) -> ChatMessage {
        let last = self.chat().last().map_or(0, |m| m.sequence);
        // 首次同步前也可以发言。用当前时间给序号起步，之后保证新消息排在已读消息后。
        ChatMessage {
            author: self.local,
            peer: None,
            sequence: last.saturating_add(1).max(sent_at.max(0) as u64),
            nickname: self.state.nickname().into(),
            sent_at,
            text: Arc::default(),
            image: None,
            file: None,
        }
    }

    pub fn send_chat(
        &mut self,
        now: Instant,
        sent_at: i64,
        peer: Option<PeerId>,
        text: String,
        image: Option<ChatImage>,
    ) -> Result<(), ChatError> {
        self.now = now;
        let message = ChatMessage {
            peer,
            text: text.trim().into(),
            image,
            ..self.new_message(sent_at)
        };
        if !message.valid()
            || message
                .image
                .as_ref()
                .is_some_and(|img| !img.accepts(&img.data))
        {
            return Err(ChatError::Invalid);
        }
        if let Some(target) = peer {
            self.send_private(target, &message)?;
        } else {
            self.broadcast_chat(None, message.live(), false);
        }
        if !self.chat.insert(message) {
            return Err(ChatError::Invalid);
        }
        self.trim_chat();
        Ok(())
    }

    fn send_private(&mut self, target: PeerId, message: &ChatMessage) -> Result<(), ChatError> {
        let peer = self
            .peers
            .get_mut(&target)
            .filter(|p| p.path().is_some())
            .ok_or(ChatError::Disconnected)?;
        if !peer.reliable.queue(Channel::Chat, message.live()) {
            return Err(ChatError::Busy);
        }
        self.next_reliable = Some(self.now);
        Ok(())
    }

    pub(super) fn start_chat(&mut self, id: PeerId) {
        let peer = self.peers.get_mut(&id).unwrap();
        let mut available = self
            .chat
            .messages
            .iter()
            .filter(|m| m.available_to(id))
            .map(ChatMessage::id)
            .peekable();
        if available.peek().is_some() {
            peer.reliable
                .queue(Channel::Chat, wire::ids(Command::Available, available));
            self.next_reliable = Some(self.now);
        }
        self.fetch_chat();
    }

    // 离房时把可能还没送达的消息沿 PeerID 顺序传一圈。每一端只通知一个邻居，
    // 对方缺消息才请求补发。已有的消息不用重复转告，整间房无需互相广播清单。
    fn next_chat_peer(&self) -> Option<PeerId> {
        self.peers
            .iter()
            .filter(|(_, p)| p.path().is_some())
            .map(|(&id, _)| id)
            .min_by_key(|&id| (id < self.local, id))
    }

    fn broadcast_chat(&mut self, source: Option<PeerId>, message: Bytes, relay: bool) {
        let next = if relay { self.next_chat_peer() } else { None };
        for (&id, peer) in &mut self.peers {
            // 直连来源的成员已经能从该会话收到消息。只跨越未连通的部分转告编号。
            if !peer.ready()
                || source.is_some_and(|from| {
                    id == from || (Some(id) != next && peer.claims(from, self.now))
                })
            {
                continue;
            }
            peer.reliable.queue(Channel::Chat, message.clone());
            self.next_reliable = Some(self.now);
        }
    }

    fn announce_chat(&mut self, source: PeerId, ids: &[Id]) {
        let mut public = ids.iter().copied().filter(|key| !key.private).peekable();
        if public.peek().is_none() {
            return;
        }
        let relay = public.clone().any(|id| id.author != source);
        let message = wire::ids(Command::Available, public);
        self.broadcast_chat(Some(source), message, relay);
    }

    pub(super) fn chat_disconnected(&mut self, author: PeerId) {
        let mut ids = self
            .chat
            .messages
            .iter()
            .filter(|m| m.author == author && m.peer.is_none())
            .map(ChatMessage::id)
            .peekable();
        if ids.peek().is_some()
            && let Some(next) = self.next_chat_peer()
        {
            let message = wire::ids(Command::Available, ids);
            self.peers
                .get_mut(&next)
                .unwrap()
                .reliable
                .queue(Channel::Chat, message);
            self.next_reliable = Some(self.now);
        }
        self.fetch_chat();
    }

    pub(super) fn fetch_chat(&mut self) {
        // 断线期间可以改向其他成员取同一份历史。原会话恢复后，迟到的答复仍能匹配原请求。
        if self
            .peers
            .values()
            .any(|p| p.chat.fetching.is_some() && p.path().is_some())
        {
            return;
        }
        for peer in self.peers.values_mut().filter(|p| p.path().is_some()) {
            if let Some(request) = peer.chat.request(&self.chat) {
                if peer.reliable.queue(Channel::Chat, request) {
                    self.next_reliable = Some(self.now);
                    break;
                }
                peer.chat.fetching = None;
            }
        }
    }

    pub(super) fn receive_chat(
        &mut self,
        id: PeerId,
        channel: Channel,
        mut data: Bytes,
        out: &mut Actions,
    ) {
        if channel == Channel::ChatData {
            self.receive_reply(id, data, out);
        } else if let Some(command) = Command::read(&mut data) {
            self.chat_command(id, command, data, out);
        }
        self.fetch_chat();
    }

    fn chat_command(&mut self, id: PeerId, command: Command, data: Bytes, out: &mut Actions) {
        match command {
            Command::Live => {
                if let Some(message) = ChatMessage::read_live(data, id) {
                    self.merge_chat(id, vec![message], out);
                }
            }
            Command::Available => {
                if let Some(ids) = wire::read_ids(data, MAX_MESSAGES) {
                    self.peers
                        .get_mut(&id)
                        .unwrap()
                        .chat
                        .offer(ids.into_iter().filter(|key| {
                            key.author != self.local && (!key.private || key.author == id)
                        }));
                }
            }
            Command::History => {
                if let Some(ids) = wire::read_ids(data, BATCH) {
                    let messages = ids
                        .into_iter()
                        .filter_map(|key| self.chat.for_peer(key, id));
                    self.reply_chat(id, wire::history(messages));
                }
            }
            Command::Image => {
                if let Some(keys) = wire::read_ids(data, 1) {
                    // 图片可能刚被淘汰。仍需答复，接收端才能继续从其他成员取图。
                    let image = self
                        .chat
                        .image(keys[0], id)
                        .unwrap_or_else(|| Bytes::from_static(&[0]));
                    self.reply_chat(id, image);
                }
            }
        }
    }

    fn reply_chat(&mut self, peer: PeerId, data: Bytes) {
        self.peers.get_mut(&peer).unwrap().reliable.queue_bulk(
            Channel::ChatData,
            data,
            self.bulk_budget.payload(self.fanout.len()),
        );
        self.next_reliable = Some(self.now);
    }

    fn receive_reply(&mut self, id: PeerId, data: Bytes, out: &mut Actions) {
        match self.peers.get_mut(&id).unwrap().chat.fetching.take() {
            Some(Request::Image(key)) => {
                if self.chat.attach(key, data) {
                    self.trim_chat();
                    self.announce_chat(id, &[key]);
                    out.push(Action::Changed);
                }
            }
            Some(Request::History(keys)) => {
                if let Some(messages) = wire::read_history(data, &keys, id) {
                    self.merge_chat(id, messages, out);
                }
            }
            None => {}
        }
    }

    fn merge_chat(&mut self, id: PeerId, messages: Vec<ChatMessage>, out: &mut Actions) {
        let peer = self.peers.get_mut(&id).unwrap();
        let mut available = vec![];
        for message in messages {
            let key = message.id();
            let complete = message.complete();
            if !complete {
                peer.chat.offer([key]);
            }
            if self.chat.insert(message) {
                available.push(key);
            }
        }
        // 两组成员重新连通时，把补到的记录告知原来在线的成员。只转告编号，避免循环转发正文。
        if !available.is_empty() {
            self.trim_chat();
            self.announce_chat(id, &available);
            out.push(Action::Changed);
        }
    }
}
