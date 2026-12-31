use super::*;
use bytes::{Buf, BufMut};

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Command {
    Live = 1,
    Available = 2,
    History = 3,
    Image = 4,
}

impl Command {
    pub(super) fn read(data: &mut Bytes) -> Option<Self> {
        match data.try_get_u8().ok()? {
            n if n == Self::Live as u8 => Some(Self::Live),
            n if n == Self::Available as u8 => Some(Self::Available),
            n if n == Self::History as u8 => Some(Self::History),
            n if n == Self::Image as u8 => Some(Self::Image),
            _ => None,
        }
    }
}

impl Id {
    const SIZE: usize = 25;

    fn write(self, out: &mut Vec<u8>) {
        out.put_u64(self.sequence);
        out.extend_from_slice(self.author.as_bytes());
        out.put_u8(u8::from(self.private));
    }

    fn read(data: &mut Bytes) -> Option<Self> {
        let sequence = data.try_get_u64().ok()?;
        let mut bytes = [0; 16];
        data.try_copy_to_slice(&mut bytes).ok()?;
        Some(Self {
            sequence,
            author: PeerId::from_bytes(bytes)?,
            private: match data.try_get_u8().ok()? {
                0 => false,
                1 => true,
                _ => return None,
            },
        })
    }
}

pub(super) fn ids(kind: Command, items: impl IntoIterator<Item = Id>) -> Bytes {
    let mut out = vec![kind as u8];
    for id in items {
        id.write(&mut out);
    }
    out.into()
}

pub(super) fn read_ids(mut data: Bytes, max: usize) -> Option<Vec<Id>> {
    let count = data.len() / Id::SIZE;
    if !(1..=max).contains(&count) || !data.len().is_multiple_of(Id::SIZE) {
        return None;
    }
    (0..count).map(|_| Id::read(&mut data)).collect()
}

fn string(data: &mut Bytes, len: usize) -> Option<Arc<str>> {
    let text: Arc<str> = str::from_utf8(data.get(..len)?).ok()?.into();
    data.advance(len);
    Some(text)
}

impl ChatMessage {
    // 实时文字和历史共用消息格式。图片始终单独请求，避免卡住后续消息。
    fn write(&self, out: &mut Vec<u8>) {
        self.id().write(out);
        out.put_i64(self.sent_at);
        out.put_u8(self.nickname.len() as u8);
        out.put_u16(self.text.len() as u16);
        out.put_u16(self.image.as_ref().map_or(0, |image| image.width));
        out.put_u16(self.image.as_ref().map_or(0, |image| image.height));
        out.extend_from_slice(self.nickname.as_bytes());
        out.extend_from_slice(self.text.as_bytes());
    }

    fn read(data: &mut Bytes, peer: PeerId) -> Option<Self> {
        let Id {
            author,
            sequence,
            private,
        } = Id::read(data)?;
        if private && author != peer {
            return None;
        }
        let sent_at = data.try_get_i64().ok()?;
        let name_len = data.try_get_u8().ok()? as usize;
        let text_len = data.try_get_u16().ok()? as usize;
        let width = data.try_get_u16().ok()?;
        let height = data.try_get_u16().ok()?;
        let nickname = string(data, name_len)?;
        if MemberState::new(&nickname, false, false)?.nickname() != &*nickname {
            return None;
        }
        let text = string(data, text_len)?;
        let image = (width != 0 || height != 0).then_some(ChatImage {
            width,
            height,
            data: Bytes::new(),
        });
        let message = Self {
            author,
            peer: private.then_some(peer),
            sequence,
            nickname,
            sent_at,
            text,
            image,
            file: None,
        };
        message.valid().then_some(message)
    }

    pub(super) fn live(&self) -> Bytes {
        let mut out = vec![Command::Live as u8];
        self.write(&mut out);
        out.into()
    }

    pub(super) fn read_live(mut data: Bytes, peer: PeerId) -> Option<Self> {
        let message = Self::read(&mut data, peer)?;
        (message.author == peer && data.is_empty()).then_some(message)
    }
}

pub(super) fn history<'a>(messages: impl Iterator<Item = &'a ChatMessage>) -> Bytes {
    let mut out = vec![0];
    for message in messages {
        message.write(&mut out);
        out[0] += 1;
    }
    out.into()
}

pub(super) fn read_history(
    mut data: Bytes,
    requested: &[Id],
    peer: PeerId,
) -> Option<Vec<ChatMessage>> {
    let count = data.try_get_u8().ok()? as usize;
    if count > requested.len() {
        return None;
    }
    let mut messages = Vec::with_capacity(count);
    for _ in 0..count {
        let message = ChatMessage::read(&mut data, peer)?;
        if !requested.contains(&message.id()) {
            return None;
        }
        messages.push(message);
    }
    data.is_empty().then_some(messages)
}
