use serde_json::json;
use wifi_recovery_api::{
    capture::Options,
    model::{Job, Request},
};

#[test]
fn normalization_is_canonical_and_absent_metadata_preserves_v2() {
    let mut options = Some(Options {
        bssid: Some("02:AA:BB:CC:DD:EE".into()),
        ssid_hex: Some("C485".into()),
    });
    Options::normalize(&mut options).unwrap();
    assert_eq!(
        serde_json::to_value(options).unwrap(),
        json!({"bssid":"02aabbccddee","ssid_hex":"c485"})
    );
    let mut empty = Some(Options::default());
    Options::normalize(&mut empty).unwrap();
    assert!(empty.is_none());
    let request: Request = serde_json::from_value(
        json!({"search":{"mode":"mask","masks":[{"kind":"mask","value":"password"}]}}),
    )
    .unwrap();
    assert!(
        serde_json::to_value(request)
            .unwrap()
            .get("conversion")
            .is_none()
    );
    let job: Job = serde_json::from_str(include_str!("fixtures/job-v2.json")).unwrap();
    assert!(job.conversion.is_none());
}

#[test]
fn ssid_bounds_are_bytes_and_unknown_options_fail() {
    for (hex, valid) in [
        ("41".repeat(32), true),
        ("c485".repeat(16), true),
        ("c485".repeat(17), false),
        (String::new(), false),
        ("xx".into(), false),
    ] {
        let mut options = Some(Options {
            bssid: Some("021122334455".into()),
            ssid_hex: Some(hex),
        });
        assert_eq!(Options::normalize(&mut options).is_ok(), valid);
    }
    assert!(serde_json::from_value::<Options>(json!({"ssid":"test"})).is_err());
}
