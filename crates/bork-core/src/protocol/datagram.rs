use super::{HEADER_SIZE, MAGIC, MEDIA_PAYLOAD, RoomKeys, TAG_SIZE};
use bytes::{BufMut, Bytes};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};

/// 一份密文扇出给所有下一跳。转发时仍需原始报文，解密使用独立缓冲区。
pub(crate) struct Datagram {
    pub kind: u8,
    pub stream: [u8; 16],
    pub sequence: u64,
    pub unit: u32,
    pub data: Bytes,
}

impl Datagram {
    pub fn seal(&self, keys: &RoomKeys) -> Option<Bytes> {
        if self.sequence == 0 || !(1..=MEDIA_PAYLOAD).contains(&self.data.len()) {
            return None;
        }
        let mut packet = Vec::with_capacity(HEADER_SIZE + 4 + self.data.len() + TAG_SIZE);
        packet.extend_from_slice(MAGIC);
        packet.push(self.kind);
        packet.extend_from_slice(&self.stream);
        packet.put_u64(self.sequence);
        packet.put_u32(self.unit);
        packet.extend_from_slice(&self.data);
        let (header, body) = packet.split_at_mut(HEADER_SIZE);
        let cipher = XChaCha20Poly1305::new((&keys.datagram_key).into());
        let tag = cipher
            .encrypt_inout_detached(header[5..].try_into().ok()?, header, body.into())
            .ok()?;
        packet.extend_from_slice(&tag);
        Some(packet.into())
    }

    pub fn open(packet: &[u8], keys: &RoomKeys) -> Option<Self> {
        let (header, sealed) = packet.split_first_chunk::<HEADER_SIZE>()?;
        let (body, tag) = sealed.split_last_chunk::<TAG_SIZE>()?;
        let mut plaintext = body.to_vec();
        let cipher = XChaCha20Poly1305::new((&keys.datagram_key).into());
        cipher
            .decrypt_inout_detached(
                header[5..].try_into().ok()?,
                header,
                plaintext.as_mut_slice().into(),
                tag.into(),
            )
            .ok()?;
        let unit = u32::from_be_bytes(*plaintext.first_chunk::<4>()?);
        Some(Self {
            kind: header[4],
            stream: header[5..21].try_into().ok()?,
            sequence: u64::from_be_bytes(header[21..].try_into().ok()?),
            unit,
            data: Bytes::from(plaintext).slice(4..),
        })
    }
}
