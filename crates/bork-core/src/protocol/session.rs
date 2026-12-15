use super::{MAGIC, PeerId, SessionHello, expand, wire::*};
use bytes::Bytes;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::AeadInOut};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::SharedSecret;

#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    Ping { sequence: u64 },
    Pong { ping_sequence: u64 },
    Leave,
}

/// 已完成密钥交换。房间仍需在候选路径上收到匹配的 Pong 才能交付业务数据。
pub struct Session {
    local: SessionHello,
    remote: SessionHello,
    send: ChaCha20Poly1305,
    receive: ChaCha20Poly1305,
    sent: u64,
    received: ReplayWindow,
}

impl Session {
    pub(super) fn derive(local: SessionHello, remote: SessionHello, shared: &SharedSecret) -> Self {
        // 按 PeerID 排序。两端都把完整的 Hello（含 MAC）写入握手记录，不包含 probe。
        let local_first = local.peer_id() < remote.peer_id();
        let (first, second) = if local_first {
            (&local, &remote)
        } else {
            (&remote, &local)
        };
        let transcript = Sha256::new()
            .chain_update(b"bork/wire-v3/session-transcript\0")
            .chain_update(first.packet())
            .chain_update(second.packet())
            .finalize();
        let hkdf = Hkdf::<Sha256>::new(Some(&transcript), shared.as_bytes());
        let cipher = |label: &[u8]| ChaCha20Poly1305::new(&expand::<32>(&hkdf, label).into());
        let ab = cipher(b"bork/wire-v3/chacha20poly1305/session-packets/a-to-b");
        let ba = cipher(b"bork/wire-v3/chacha20poly1305/session-packets/b-to-a");
        let (send, receive) = if local_first { (ab, ba) } else { (ba, ab) };
        Self {
            local,
            remote,
            send,
            receive,
            sent: 0,
            received: ReplayWindow::default(),
        }
    }

    pub fn hello(&self) -> &SessionHello {
        &self.local
    }

    pub fn remote_hello(&self) -> &SessionHello {
        &self.remote
    }

    pub fn ping(&mut self) -> Option<(u64, Vec<u8>)> {
        let packet = self.seal(PING, &[])?;
        Some((self.sent, packet))
    }

    pub fn pong(&mut self, ping_sequence: u64) -> Option<Vec<u8>> {
        if ping_sequence == 0 {
            return None;
        }
        self.seal(PONG, &ping_sequence.to_be_bytes())
    }

    pub(crate) fn leave(&mut self) -> Option<Vec<u8>> {
        self.seal(LEAVE, &[])
    }

    pub(crate) fn reliable(&mut self, body: &[u8]) -> Option<Vec<u8>> {
        self.seal(RELIABLE, body)
    }

    pub(crate) fn bridge(&mut self, target: PeerId, inner: &[u8], low: bool) -> Option<Vec<u8>> {
        if !valid_inner(inner, low) {
            return None;
        }
        let kind = if low { BRIDGE_LOW } else { BRIDGE };
        let mut body = Vec::with_capacity(16 + inner.len());
        body.extend_from_slice(target.as_bytes());
        body.extend_from_slice(inner);
        self.seal(kind, &body)
    }

    fn seal(&mut self, kind: u8, plaintext: &[u8]) -> Option<Vec<u8>> {
        // 同一方向的所有会话包共用序号。耗尽后必须换密钥，不能回绕复用 nonce。
        self.sent = self.sent.checked_add(1)?;
        let mut packet = Vec::with_capacity(HEADER_SIZE + plaintext.len() + TAG_SIZE);
        packet.extend_from_slice(MAGIC);
        packet.push(kind);
        packet.extend_from_slice(self.local.session_id());
        packet.extend_from_slice(&self.sent.to_be_bytes());
        packet.extend_from_slice(plaintext);
        let (header, body) = packet.split_at_mut(HEADER_SIZE);
        let tag = self
            .send
            .encrypt_inout_detached(nonce(header), header, body.into())
            .ok()?;
        packet.extend_from_slice(&tag);
        Some(packet)
    }

    /// 只在当前会话的已验证路径上交付 Reliable 与 Bridge。
    pub(crate) fn open_data(&mut self, packet: &[u8]) -> Option<Bytes> {
        if !matches!(packet_kind(packet)?, RELIABLE | BRIDGE | BRIDGE_LOW) {
            return None;
        }
        let mut body = packet[HEADER_SIZE..packet.len() - TAG_SIZE].to_vec();
        let sequence = self.decrypt(packet, &mut body)?;
        self.received.accept(sequence).then(|| body.into())
    }

    fn decrypt(&self, packet: &[u8], body: &mut [u8]) -> Option<u64> {
        let (header, sealed) = packet.split_first_chunk::<HEADER_SIZE>()?;
        if &header[..4] != MAGIC || &header[5..21] != self.local.session_id() {
            return None;
        }
        let sequence = u64::from_be_bytes(header[21..].try_into().unwrap());
        let (ciphertext, tag) = sealed.split_last_chunk::<TAG_SIZE>()?;
        if !self.received.permits(sequence) || body.len() != ciphertext.len() {
            return None;
        }
        self.receive
            .decrypt_inout_detached(nonce(header), header, body.into(), tag.into())
            .ok()?;
        Some(sequence)
    }

    pub fn open_control(&mut self, packet: &[u8]) -> Option<Control> {
        let kind = packet_kind(packet)?;
        let mut plaintext = [0; 8];
        let body = match kind {
            PING | LEAVE => &mut plaintext[..0],
            PONG => {
                plaintext.copy_from_slice(&packet[HEADER_SIZE..HEADER_SIZE + 8]);
                &mut plaintext[..]
            }
            _ => return None,
        };
        let sequence = self.decrypt(packet, body)?;
        let control = decode_control(kind, sequence, body)?;
        self.received.accept(sequence).then_some(control)
    }
}

fn decode_control(kind: u8, sequence: u64, body: &[u8]) -> Option<Control> {
    match (kind, body) {
        (PING, []) => Some(Control::Ping { sequence }),
        (LEAVE, []) => Some(Control::Leave),
        (PONG, bytes) => {
            let ping_sequence = u64::from_be_bytes(bytes.try_into().ok()?);
            (ping_sequence != 0).then_some(Control::Pong { ping_sequence })
        }
        _ => None,
    }
}

fn nonce(header: &[u8]) -> &Nonce {
    // v3 取 SessionID 最后 4 字节和大端序号。
    header[HEADER_SIZE - 12..].try_into().unwrap()
}

#[derive(Default, Clone, Copy)]
pub(crate) struct ReplayWindow {
    pub highest: u64,
    pub seen: u64,
}

impl ReplayWindow {
    pub(crate) fn permits(&self, sequence: u64) -> bool {
        let mut next = *self;
        next.accept(sequence)
    }

    // 仅在认证和解码成功后更新，避免伪造的大序号挤掉正常报文。
    pub(crate) fn accept(&mut self, sequence: u64) -> bool {
        if sequence > self.highest {
            let shift = (sequence - self.highest).min(64) as u32;
            self.seen = self.seen.unbounded_shl(shift) | 1;
            self.highest = sequence;
            return true;
        }
        let age = self.highest - sequence;
        if sequence == 0 || age >= 64 || self.seen & (1 << age) != 0 {
            return false;
        }
        self.seen |= 1 << age;
        true
    }
}
