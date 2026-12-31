use super::*;

#[test]
fn binding_requires_source_and_token_and_a_public_endpoint() {
    let mut map = Bindings::default();
    let server: SocketAddr = ([127, 0, 0, 1], 3478).into();
    let first = map.request(server, Attempt::Initial).unwrap();
    let retry = map.request(server, Attempt::Retry).unwrap();
    assert_eq!(retry, first);
    let mut reply = first.to_vec();
    reply[0] = 1;
    reply[3] = 12;
    reply.extend_from_slice(&[0, 32, 0, 8, 0, 1, 0x30 ^ 0x21, 0x39 ^ 0x12]);
    reply.extend_from_slice(&[100 ^ 0x21, 64 ^ 0x12, 1 ^ 0xa4, 1 ^ 0x42]);
    assert!(!map.accept(server, &reply));
    assert!(map.request(server, Attempt::Retry).is_some());
    reply[28] = 203 ^ 0x21;
    let other = ([127, 0, 0, 1], 3479).into();
    assert!(!map.accept(other, &reply));
    reply[8] ^= 1;
    assert!(!map.accept(server, &reply));
    reply[8] ^= 1;
    assert!(map.accept(server, &reply));
    assert!(map.request(server, Attempt::Retry).is_none());
    assert_eq!(
        map.mapped[&server].address,
        SocketAddr::from(([203, 64, 1, 1], 12345))
    );
    assert!(!map.accept(server, &reply));
}

#[test]
fn dns_rotation_keeps_both_families_and_reaches_the_last_server() {
    let v4 = |n| SocketAddr::from(([192, 0, 2, n], 3478));
    let v6 = SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1], 3478));
    let servers = [v4(1), v4(1), v4(2), v4(3), v4(4), v4(5), v6];
    let dual_stack = SocketAddr::from(([0; 8], 9000));
    assert_eq!(
        targets(servers, dual_stack, 0),
        [v4(1), v4(2), v4(3), v4(4), v6]
    );
    let next = targets(servers.into_iter().rev(), dual_stack, SERVERS_PER_FAMILY);
    assert!(next.contains(&v4(5)));
    assert_eq!(targets(servers, v6, 0), [v6]);
    assert!(targets(servers, v4(6), 0).iter().all(SocketAddr::is_ipv4));
}
