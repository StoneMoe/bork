use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Control {
    Offer = 1,
    Accept = 2,
    Reject = 3,
    Cancel = 4,
    Ack = 5,
    Queued = 6, // 只通知排队状态，不允许发送正文。
    Share = 7,
    Withdraw = 8,
    Fetch = 9,
    IntegrityError = 10,
    Have = 11,
}

impl Control {
    pub(super) fn read(msg: &mut Bytes) -> Option<Self> {
        use Control::*;
        let code = msg.try_get_u8().ok()?;
        [
            Offer,
            Accept,
            Reject,
            Cancel,
            Ack,
            Queued,
            Share,
            Withdraw,
            Fetch,
            IntegrityError,
            Have,
        ]
        .into_iter()
        .find(|&kind| kind as u8 == code)
    }

    fn header(self, id: TransferId) -> Vec<u8> {
        let mut msg = vec![self as u8];
        msg.extend_from_slice(&id.0);
        msg
    }

    pub(super) fn message(self, id: TransferId) -> Bytes {
        self.header(id).into()
    }
}

impl TransferId {
    pub(super) fn read(data: &mut Bytes) -> Option<Self> {
        let mut value = [0; 16];
        data.try_copy_to_slice(&mut value).ok()?;
        Some(Self(value))
    }
}

impl Entry {
    pub(super) fn proposal(&self, bits: &[u8]) -> Bytes {
        let card = self.card().expect("只有用户发起的文件能生成提议");
        let kind = if self.info.shared {
            Control::Share
        } else {
            Control::Offer
        };
        let mut msg = kind.header(self.info.id);
        msg.put_u64(self.info.size);
        msg.extend_from_slice(&self.info.digest);
        if self.info.shared {
            msg.extend_from_slice(&self.root);
            msg.put_u16(bits.len() as u16);
            msg.extend_from_slice(bits);
        }
        msg.extend_from_slice(card.author.as_bytes());
        msg.put_u64(card.sequence);
        msg.put_i64(card.sent_at);
        msg.put_u8(card.nickname.len() as u8);
        msg.extend_from_slice(card.nickname.as_bytes());
        msg.extend_from_slice(self.info.name.as_bytes());
        msg.into()
    }
}

pub(super) struct Offer {
    pub info: Transfer,
    pub card: ChatMessage,
    pub root: [u8; 32],
    pub pieces: Pieces,
}

pub(super) fn offer(peer: PeerId, id: TransferId, shared: bool, mut msg: Bytes) -> Option<Offer> {
    let size = msg.try_get_u64().ok()?;
    let mut digest = [0; 32];
    msg.try_copy_to_slice(&mut digest).ok()?;
    if size > MAX_FILE_BYTES {
        return None;
    }
    let mut root = [0; 32];
    let mut pieces = Pieces::All;
    if shared {
        msg.try_copy_to_slice(&mut root).ok()?;
        let len = usize::from(msg.try_get_u16().ok()?);
        if len > 0 {
            if len != piece_count(size).div_ceil(8) || len > msg.len() {
                return None;
            }
            pieces = Pieces::Partial(msg.split_to(len).to_vec());
        }
    }
    let mut raw = [0; 16];
    msg.try_copy_to_slice(&mut raw).ok()?;
    let author = PeerId::from_bytes(raw)?;
    if !shared && author != peer {
        return None;
    }
    let sequence = msg.try_get_u64().ok()?;
    let sent_at = msg.try_get_i64().ok()?;
    let len = msg.try_get_u8().ok()? as usize;
    let (nickname, name) = msg.split_at_checked(len)?;
    let nickname = str::from_utf8(nickname).ok()?;
    let name = str::from_utf8(name).ok()?;
    if !valid_name(name) || MemberState::new(nickname, false, false)?.nickname() != nickname {
        return None;
    }
    let card = ChatMessage {
        file: Some(id),
        author,
        peer: (!shared).then_some(peer),
        sequence,
        nickname: nickname.into(),
        sent_at,
        text: Arc::default(),
        image: None,
    };
    let offer = Transfer {
        id,
        peer,
        shared,
        sharing: false,
        outgoing: false,
        name: name.into(),
        status: FileStatus::Offered,
        size,
        digest,
        transferred: 0,
    };
    Some(Offer {
        info: offer,
        card,
        root,
        pieces,
    })
}

pub(super) fn request(id: TransferId, info: &Transfer, piece: u16) -> Bytes {
    let mut msg = Control::Fetch.header(id);
    msg.extend_from_slice(&info.id.0);
    msg.put_u16(piece);
    msg.extend_from_slice(&info.digest);
    msg.into()
}

pub(super) fn read_request(mut msg: Bytes) -> Option<(TransferId, u16, [u8; 32])> {
    let source = TransferId::read(&mut msg)?;
    let piece = msg.try_get_u16().ok()?;
    Some((source, piece, (*msg).try_into().ok()?))
}

pub(super) fn have(id: TransferId, pieces: &[u16]) -> Bytes {
    let mut msg = Control::Have.header(id);
    for &piece in pieces {
        msg.put_u16(piece);
    }
    msg.into()
}
