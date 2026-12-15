use super::{HELLO, HELLO_SIZE, MAGIC, PROBE, PROBE_SIZE, PeerId, RoomKeys, Session};
use hmac::{Hmac, KeyInit, Mac};
use rand_core::CryptoRng;
use sha2::Sha256;
use x25519_dalek::{EphemeralSecret, PublicKey};

/// 仅保存完整的认证报文。重发和派生密钥都需要用到原始字节。
#[derive(PartialEq, Eq)]
pub struct SessionHello([u8; HELLO_SIZE]);

impl SessionHello {
    pub fn packet(&self) -> &[u8] {
        &self.0
    }

    pub fn session_id(&self) -> &[u8; 16] {
        self.0[5..21].try_into().unwrap()
    }

    pub fn peer_id(&self) -> PeerId {
        PeerId(self.0[21..37].try_into().unwrap())
    }

    fn public_key(&self) -> [u8; 32] {
        self.0[37..69].try_into().unwrap()
    }
}

impl RoomKeys {
    pub fn probe(&self, local: PeerId) -> [u8; PROBE_SIZE] {
        let mut packet = [0; PROBE_SIZE];
        packet[5..21].copy_from_slice(local.as_bytes());
        self.sign(&mut packet, PROBE);
        packet
    }

    pub fn parse_probe(&self, packet: &[u8]) -> Option<PeerId> {
        let packet = self.verify::<PROBE_SIZE>(packet, PROBE)?;
        PeerId::from_bytes(packet[5..21].try_into().unwrap())
    }

    pub fn parse_hello(&self, packet: &[u8]) -> Option<SessionHello> {
        let hello = SessionHello(*self.verify(packet, HELLO)?);
        if hello.session_id() == &[0; 16]
            || hello.peer_id().0 == [0; 16]
            || hello.public_key() == [0; 32]
        {
            return None;
        }
        Some(hello)
    }

    fn sign(&self, packet: &mut [u8], kind: u8) {
        packet[..4].copy_from_slice(MAGIC);
        packet[4] = kind;
        let (body, tag) = packet.split_last_chunk_mut::<32>().unwrap();
        tag.copy_from_slice(&self.mac(body).finalize().into_bytes());
    }

    fn verify<'a, const N: usize>(&self, packet: &'a [u8], kind: u8) -> Option<&'a [u8; N]> {
        let packet: &[u8; N] = packet.try_into().ok()?;
        if &packet[..4] != MAGIC || packet[4] != kind {
            return None;
        }
        let (body, tag) = packet.split_last_chunk::<32>()?;
        self.mac(body).verify_slice(tag).ok()?;
        Some(packet)
    }

    fn mac(&self, body: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::new_from_slice(&self.admission).expect("HMAC 支持 32 字节密钥");
        mac.update(body);
        mac
    }

    /// 只有 PeerID 较小的一方选择 SessionID，避免同时探测时创建两个会话。
    pub fn initiate(
        &self,
        local: PeerId,
        remote: PeerId,
        rng: &mut impl CryptoRng,
    ) -> Option<Handshake> {
        if local >= remote {
            return None;
        }
        let mut id = [0; 16];
        rng.fill_bytes(&mut id);
        if id == [0; 16] {
            return None;
        }
        Some(self.handshake(local, remote, id, rng))
    }

    pub fn respond(
        &self,
        local: PeerId,
        remote: SessionHello,
        rng: &mut impl CryptoRng,
    ) -> Option<Session> {
        if local <= remote.peer_id() {
            return None;
        }
        self.handshake(local, remote.peer_id(), *remote.session_id(), rng)
            .finish(remote)
    }

    fn handshake(
        &self,
        local: PeerId,
        peer: PeerId,
        id: [u8; 16],
        rng: &mut impl CryptoRng,
    ) -> Handshake {
        let secret = EphemeralSecret::random_from_rng(rng);
        let mut packet = [0; HELLO_SIZE];
        packet[5..21].copy_from_slice(&id);
        packet[21..37].copy_from_slice(local.as_bytes());
        packet[37..69].copy_from_slice(PublicKey::from(&secret).as_bytes());
        self.sign(&mut packet, HELLO);
        Handshake {
            local: SessionHello(packet),
            peer,
            secret,
        }
    }
}

pub struct Handshake {
    local: SessionHello,
    peer: PeerId,
    secret: EphemeralSecret,
}

impl Handshake {
    pub fn hello(&self) -> &SessionHello {
        &self.local
    }

    /// 消耗临时私钥。房间应先用 SessionID 区分回包与迟到的旧 Hello。
    pub fn finish(self, remote: SessionHello) -> Option<Session> {
        if remote.peer_id() != self.peer || remote.session_id() != self.local.session_id() {
            return None;
        }
        let shared = self
            .secret
            .diffie_hellman(&PublicKey::from(remote.public_key()));
        if !shared.was_contributory() {
            return None;
        }
        Some(Session::derive(self.local, remote, &shared))
    }
}
