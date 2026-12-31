use super::*;

fn virtual_devices() -> Catalog {
    let ctx = ContextBuilder::new()
        .preferred_backends([Backend::Null])
        .build()
        .unwrap();
    Catalog::load(ctx).unwrap()
}

#[test]
fn selecting_a_renumbered_device_changes_the_reconnect_target() {
    let device = |name: &str, id| AudioDevice {
        name: name.into(),
        id: Arc::new(DeviceId::custom_from_id(id).into()),
    };
    let mut choice = AudioDevice::from("USB");
    let original = [device("USB", 1), device("USB (2)", 2)];
    Catalog::selected(&original, &choice).unwrap();
    let mut reordered = [original[1].clone(), original[0].clone()];
    reordered[0].name = "USB".into();
    reordered[1].name = "USB (2)".into();
    assert!(Catalog::selected(&reordered[..1], &choice).is_err());
    assert!(choice.matches(&reordered[1]));
    assert_ne!(choice, reordered[0]);
    choice = reordered[0].clone();
    assert!(Catalog::selected(&original[..1], &choice).is_err());
    assert!(choice.matches(&original[1]));
    assert_eq!(yaml_serde::to_string(&choice).unwrap().trim(), "USB");
}

#[test]
fn microphone_reconnects_muted_until_user_unmutes() {
    use super::super::processing::Worker;
    use tokio::sync::{mpsc, watch};

    let mut catalog = virtual_devices();
    let settings = AudioSettings {
        input: catalog.inputs.remove(0),
        ..Default::default()
    };
    let gates = Arc::new(Gates::default());
    let mut run = catalog.start(&settings, gates.clone());
    let (reports, status) = watch::channel(Default::default());
    let mut worker = Worker::new(
        Default::default(),
        gates.clone(),
        settings,
        mpsc::channel(1).0,
        reports,
    );
    worker.maintain(&mut run);
    assert!(!status.borrow().capture);
    assert!(status.borrow().playback);
    assert_eq!(gates.generation() & 1, 1);
    let deadline = Instant::now() + Duration::from_secs(4);
    while !run.capturing() && Instant::now() < deadline {
        thread::park_timeout(Duration::from_millis(20));
        worker.maintain(&mut run);
    }
    assert!(status.borrow().capture);
    assert!(status.borrow().error.is_none());
    assert_eq!(gates.generation() & 1, 1);
    assert!(run.port.recorded.is_empty());
    gates.set(false, false);
    while run.port.recorded.is_empty() && Instant::now() < deadline {
        thread::park_timeout(Duration::from_millis(10));
    }
    assert_eq!(
        run.port.recorded.pop().unwrap().generation,
        gates.generation()
    );
    let Endpoint::Active(device) = &mut run.microphone else {
        unreachable!()
    };
    device.device_stop().unwrap();
    worker.maintain(&mut run);
    assert_eq!(gates.generation() & 1, 1);
    assert!(!status.borrow().capture);
    assert!(status.borrow().playback);
}

#[test]
fn selected_output_recovers_without_falling_back_or_restarting_capture() {
    let mut catalog = virtual_devices();
    // 仅从初次枚举中移除所选设备。默认设备仍可播放，下次枚举能再次找到原设备。
    let settings = AudioSettings {
        output: catalog.outputs.remove(0),
        ..Default::default()
    };
    let gates = Arc::new(Gates::default());
    gates.set(false, true);
    let mut run = catalog.start(&settings, gates.clone());
    assert!(!run.active());
    assert!(run.capturing());
    let deadline = Instant::now() + Duration::from_secs(4);
    while !run.active() && Instant::now() < deadline {
        while run.port.recorded.pop().is_ok() {}
        thread::park_timeout(Duration::from_millis(20));
        run.maintain(&settings, &gates);
    }
    assert!(run.active());
    assert!(run.capturing());
    assert!(gates.playback_muted());
    assert!(run.devices.outputs.contains(&settings.output));
    while run.port.played.is_empty() && Instant::now() < deadline {
        thread::park_timeout(Duration::from_millis(10));
    }
    assert!(run.port.played.pop().is_ok());

    let Endpoint::Active(device) = &mut run.output else {
        unreachable!()
    };
    device.device_stop().unwrap();
    run.maintain(&settings, &gates);
    assert!(matches!(run.output, Endpoint::Recovering(_)));
    assert!(run.capturing());
}

#[test]
fn opens_and_switches_native_device_modes_without_recording() {
    let catalog = virtual_devices();
    for (allow_capture, input, expected) in [
        (true, "", true),
        (false, "", false),
        (true, "missing", false),
    ] {
        let settings = AudioSettings {
            allow_capture,
            input: input.into(),
            ..Default::default()
        };
        let mut run = catalog.start(&settings, Arc::default());
        assert_eq!(run.capturing(), expected);
        let start = std::time::Instant::now();
        while run.port.played.is_empty() && start.elapsed().as_secs() < 2 {
            std::thread::park_timeout(std::time::Duration::from_millis(10));
        }
        assert!(run.active());
        assert!(run.port.played.pop().is_ok());
    }
}
