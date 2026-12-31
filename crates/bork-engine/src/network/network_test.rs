use super::*;

#[test]
fn announce_keeps_all_distinct_public_ports_and_ipv6_interfaces() {
    let ports = (3000..3005).map(|port| SocketAddr::from(([203, 0, 113, 5], port)));
    let interfaces = (1..=3).map(|n| SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, n], 3000)));
    let expected: BTreeSet<_> = ports.chain(interfaces).collect();
    let mut candidates: Vec<_> = expected.iter().copied().collect();
    candidates.extend([
        ([203, 0, 113, 5], 3000).into(),
        ([100, 64, 0, 1], 3000).into(),
        ([10, 0, 0, 1], 3000).into(),
        "[fd00::1]:3000".parse::<SocketAddr>().unwrap(),
    ]);
    assert_eq!(public_candidates(candidates), expected);
}
