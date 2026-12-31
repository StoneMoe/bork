use super::*;

#[test]
fn room_name_counts_code_points_but_input_limit_includes_outer_whitespace() {
    let name = "🐕".repeat(64);
    let invite = Invite::new(&format!(" {name} "), [7; 32]).unwrap();
    assert_eq!(invite.name(), name);
    assert!(Invite::new(&"名".repeat(65), [7; 32]).is_err());

    let padded = format!("{:512}", invite.to_link());
    let parsed = padded.parse::<Invite>().unwrap();
    assert_eq!(parsed.name(), name);
    assert_eq!(parsed.seed(), invite.seed());
    assert!(format!(" {padded}").parse::<Invite>().is_err());
}

#[test]
fn reject_noncanonical_name_even_with_valid_checksum() {
    let invite = Invite {
        name: "房间 ".into(),
        seed: [9; 32],
    };
    assert!(invite.to_link().parse::<Invite>().is_err());
}
