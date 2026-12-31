use super::*;

#[test]
fn tracker_hints_exclude_private_and_duplicates_but_keep_distinct_ports() {
    let mut data = b"d8:intervali15e5:peers30:".to_vec();
    for address in [
        [10, 0, 0, 1, 1, 1],
        [100, 74, 1, 1, 1, 1],
        [203, 0, 113, 1, 2, 2],
        [203, 0, 113, 1, 2, 2],
        [203, 0, 113, 1, 2, 3],
    ] {
        data.extend_from_slice(&address);
    }
    data.push(b'e');
    let reply = Response::decode(&data).unwrap();
    assert_eq!(
        reply.peers,
        [
            SocketAddr::from(([203, 0, 113, 1], 514)),
            SocketAddr::from(([203, 0, 113, 1], 515))
        ]
    );
}

#[tokio::test]
async fn a_full_dual_stack_response_is_delivered_as_one_event() {
    let mut data = b"d8:intervali300e5:peers2994:".to_vec();
    for port in 3000_u16..3499 {
        data.extend_from_slice(&[203, 0, 113, 1]);
        data.extend_from_slice(&port.to_be_bytes());
    }
    data.extend_from_slice(b"6:peers618:");
    let last = "2001:db8::1".parse::<Ipv6Addr>().unwrap();
    data.extend_from_slice(&last.octets());
    data.extend_from_slice(&3500_u16.to_be_bytes());
    data.push(b'e');
    let reply = Response::decode(&data).unwrap();
    let tracker = Tracker::new(
        "https://tracker.example/announce".parse().unwrap(),
        [1; 20],
        PeerId::from_bytes([2; 16]).unwrap(),
    )
    .unwrap();
    let local = SocketAddr::from(([203, 0, 113, 1], 3501));
    let url = tracker.request(local, "started").unwrap();
    assert!(url.query_pairs().any(|(k, v)| k == "numwant" && v == "500"));
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tracker.publish(local, reply, &tx, 1).await;
    let Event::Tracker(
        _,
        _,
        TrackerStatus {
            peers: Ok(peers), ..
        },
    ) = rx.try_recv().unwrap()
    else {
        panic!("未提交 Tracker 候选");
    };
    assert_eq!(peers.len(), 500);
    assert_eq!(peers.last(), Some(&SocketAddr::from((last, 3500))));
}
