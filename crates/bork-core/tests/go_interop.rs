//! 使用 Go 基线 eb81144 生成的测试数据，防止 Rust 收发两端同时偏离线上格式。

use bork_core::{
    Invite,
    protocol::{Control, PeerId, RoomKeys},
};
use chacha20::ChaCha20Rng;
use rand_core::SeedableRng;

const CODE: &str = "3Uj2UzDvfryqoifQM92j3UyqFxLVj9H796fG1Kec1kQkYeqGmgyxuNgPw6RXa59iq";

#[test]
fn go_invite_and_room_keys() {
    let invite = CODE.parse::<Invite>().unwrap();
    assert_eq!(invite.name(), "测试 房间");
    let link = Invite::new("测试 房间", [42; 32]).unwrap().to_link();
    assert_eq!(link, format!("bork://join/{CODE}"));
    assert_eq!(invite.to_link(), link);

    let keys = RoomKeys::derive(&invite);
    assert_eq!(
        hex::encode(keys.tracker_hash),
        "08416f400a99ce8717827e5b4ec44640bad59ad0"
    );
    assert_eq!(
        hex::encode(keys.room_tag),
        "d3082d788c08da291bdcf123a4a28e50"
    );
    assert_eq!(
        hex::encode(keys.datagram_key),
        "92169e9f9a612d7dac4bacd26fd4e536cf4c5559d9ffcff83f56cc201a1a13cf"
    );
    assert!(CODE.replace("59iq", "59ir").parse::<Invite>().is_err());
}

#[test]
fn go_hello_and_encrypted_ping_pong() {
    // 两端的 SessionID 和临时私钥依次取自同一测试字节流。
    let mut rng = ChaCha20Rng::from_seed([1; 32]);
    let keys = RoomKeys::derive(&CODE.parse().unwrap());
    let local = PeerId::from_bytes([1; 16]).unwrap();
    let probe = hex::decode(concat!(
        "42524b330102020202020202020202020202020202",
        "1e0e1dd5d9d762aedf8c56b991e72cb49b5a0c67ffa79c5330409577fae9c57a",
    ))
    .unwrap();
    let peer = keys.parse_probe(&probe).unwrap();
    let pending = keys.initiate(local, peer, &mut rng).unwrap();
    let mut hello = hex::decode(concat!(
        "42524b3302023f37203a2476c42566a61cc55c3ca802020202020202020202020202020202",
        "32a4b01e8a712e8b9fa5f4d2ba524ea6a20943d3d03cb9a91617cf9776edd731",
        "8f74b9879645ee46d5d3c53fd3f85ee838bfdce351bc6c3186897c076ba68fa0",
    ))
    .unwrap();
    let remote = keys.parse_hello(&hello).unwrap();
    hello[37] ^= 1;
    assert!(keys.parse_hello(&hello).is_none());

    let request = keys.parse_hello(pending.hello().packet()).unwrap();
    let mut responder = keys.respond(peer, request, &mut rng).unwrap();
    assert_eq!(responder.hello().packet(), remote.packet());
    let mut session = pending.finish(remote).unwrap();
    let (sequence, ping) = session.ping().unwrap();
    assert_eq!(
        hex::encode(&ping),
        "42524b3303023f37203a2476c42566a61cc55c3ca8000000000000000131aec3ef9ef856f14e0db1d8c5e5ce20"
    );
    assert_eq!(
        responder.open_control(&ping),
        Some(Control::Ping { sequence })
    );

    // Go 端也先发了 Ping，所以它的 Pong 使用发送序号 2，回显对端的序号 1。
    let (_, late_ping) = responder.ping().unwrap();
    let pong = hex::decode(concat!(
        "42524b3304023f37203a2476c42566a61cc55c3ca80000000000000002",
        "33c22adfc1fa994aa2d1c25982f938e559356ec9d05bc2eb",
    ))
    .unwrap();
    assert_eq!(responder.pong(sequence, None).unwrap(), pong);
    let mut damaged = pong.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert_eq!(session.open_control(&damaged), None);
    assert_eq!(
        session.open_control(&pong),
        Some(Control::Pong {
            ping_sequence: sequence,
            reception: None,
        })
    );
    assert_eq!(session.open_control(&pong), None);
    assert_eq!(
        session.open_control(&late_ping),
        Some(Control::Ping { sequence: 1 })
    );
}
