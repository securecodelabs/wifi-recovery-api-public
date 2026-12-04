mod support;
use reqwest::{Response, multipart};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::Server;
use uuid::Uuid;

const PCAPNG: &[u8] = include_bytes!("fixtures/pcapng-full.pcapng");

async fn upload(
    server: &Server,
    endpoint: &str,
    bytes: Option<&[u8]>,
    conversion: Value,
    key: Option<Uuid>,
) -> Response {
    let metadata = json!({"search":{"mode":"mask","masks":[{"kind":"mask","value":"ABCDEF12"}]},"conversion":conversion});
    let mut form = multipart::Form::new().text("metadata", metadata.to_string());
    if let Some(bytes) = bytes {
        form = form.part(
            "file",
            multipart::Part::bytes(bytes.to_vec()).file_name("misleading.hc22000"),
        );
    }
    let mut request = server
        .http
        .post(format!("{}/v2/{endpoint}", server.url))
        .multipart(form);
    if let Some(key) = key {
        request = request.header("Idempotency-Key", key.to_string());
    }
    request.send().await.unwrap()
}

#[tokio::test]
#[ignore = "requires matched API, engine, converter and wordlists executables"]
async fn capture_formats_and_partial_handshakes_recover_actual_password() {
    let server = Server::start().await;
    for (format, bytes) in [
        ("pcap", include_bytes!("fixtures/pcap-full.pcap").as_slice()),
        (
            "pcap",
            include_bytes!("fixtures/pcap-m1-m2.pcap").as_slice(),
        ),
        (
            "pcap",
            include_bytes!("fixtures/pcap-m2-m3.pcap").as_slice(),
        ),
        ("pcapng", PCAPNG),
        (
            "pcapng",
            include_bytes!("fixtures/pcapng-m1-m2.pcapng").as_slice(),
        ),
        (
            "pcapng",
            include_bytes!("fixtures/pcapng-m2-m3.pcapng").as_slice(),
        ),
    ] {
        let response = upload(&server, "previews", Some(bytes), Value::Null, None).await;
        let preview: Value = response.error_for_status().unwrap().json().await.unwrap();
        assert_eq!(preview["conversion"]["format"], format);
        assert_eq!(preview["conversion"]["exported_records"], "1");
        assert_eq!(preview["input"]["record_count"], 1);
        assert_eq!(preview["input"]["duplicates"], 0);
        assert!(preview.get("search").is_none());
        let response = upload(&server, "jobs", Some(bytes), Value::Null, None).await;
        assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
        let job: Value = response.json().await.unwrap();
        verify_storage(&server, &job, bytes);
        let id = job["id"].as_str().unwrap();
        server.wait(id, &["recovered"]).await;
        let result = server.get(&format!("/v2/jobs/{id}/result")).await;
        assert_eq!(result["engine_result"]["recovered"], 1);
        let serialized = result.to_string();
        assert!(serialized.contains("4142434445463132"));
        assert!(serialized.contains("\"verified\":true"));
    }
    assert_eq!(
        std::fs::read_dir(server.data.path().join("staging"))
            .unwrap()
            .count(),
        0
    );
}

fn verify_storage(server: &Server, job: &Value, bytes: &[u8]) {
    assert_eq!(job["input_sha256"], hex::encode(Sha256::digest(bytes)));
    assert_eq!(job["input_bytes"], bytes.len().to_string());
    let directory = server
        .data
        .path()
        .join("jobs")
        .join(job["id"].as_str().unwrap());
    let hashes = std::fs::read(directory.join("input.hc22000")).unwrap();
    assert_eq!(
        job["artifacts"]["file"]["sha256"],
        hex::encode(Sha256::digest(&hashes))
    );
    assert_ne!(job["input_sha256"], job["artifacts"]["file"]["sha256"]);
    for entry in std::fs::read_dir(directory).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".capture") && !name.ends_with(".pcapng") && name != "report.json");
    }
    assert!(!job.to_string().contains("source.capture"));
}

#[tokio::test]
#[ignore = "requires matched executables"]
async fn equivalent_filters_and_concurrent_retries_keep_one_job() {
    let server = Server::start().await;
    let key = Uuid::new_v4();
    let ssid = hex::encode("synthetic-wifi-lab");
    let first = json!({"bssid":"02:00:00:00:00:01","ssid_hex":ssid.to_uppercase()});
    let second = json!({"bssid":"020000000001","ssid_hex":ssid});
    let (a, b) = tokio::join!(
        upload(&server, "jobs", Some(PCAPNG), first, Some(key)),
        upload(&server, "jobs", Some(PCAPNG), second.clone(), Some(key))
    );
    assert!([200, 201, 409].contains(&a.status().as_u16()));
    assert!([200, 201, 409].contains(&b.status().as_u16()));
    assert!(a.status() == 201 || b.status() == 201);
    let jobs = server.get("/v2/jobs").await;
    assert_eq!(jobs["total"], "1");
    let id = jobs["jobs"][0]["id"].as_str().unwrap();
    server.wait(id, &["recovered"]).await;
    let replay = upload(&server, "jobs", Some(PCAPNG), second, Some(key)).await;
    assert_eq!(replay.status(), 200);
    assert_eq!(replay.json::<Value>().await.unwrap()["id"], id);
    // Direct HC22000 retains BOM/comment handling without conversion metadata.
    let hashes = std::fs::read(
        server
            .data
            .path()
            .join("jobs")
            .join(id)
            .join("input.hc22000"),
    )
    .unwrap();
    let decorated = [b"\xef\xbb\xbf# synthetic\n\n".as_slice(), &hashes].concat();
    let direct = upload(&server, "previews", Some(&decorated), Value::Null, None).await;
    assert_eq!(direct.status(), 200);
    assert!(
        direct
            .json::<Value>()
            .await
            .unwrap()
            .get("conversion")
            .is_none()
    );
}

#[tokio::test]
#[ignore = "requires matched executables"]
async fn capture_retries_preserve_source_identity_and_tombstones() {
    let mut server = Server::start().await;
    let key = Uuid::new_v4();
    let first = upload(&server, "jobs", Some(PCAPNG), Value::Null, Some(key)).await;
    assert_eq!(first.status(), 201);
    let original: Value = first.json().await.unwrap();
    let id = original["id"].as_str().unwrap();
    server.wait(id, &["recovered"]).await;
    server.restart().await;
    let replay = upload(&server, "jobs", Some(PCAPNG), json!({}), Some(key)).await;
    assert_eq!(replay.status(), 200);
    assert_eq!(replay.json::<Value>().await.unwrap()["id"], id);
    // Two sections produce the same deduplicated hashes but are different source bytes.
    let doubled = [PCAPNG, PCAPNG].concat();
    assert_eq!(
        upload(&server, "jobs", Some(&doubled), Value::Null, Some(key))
            .await
            .status(),
        409
    );
    let preview = upload(&server, "previews", Some(&doubled), Value::Null, None)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(preview["conversion"]["exported_records"], "1");
    assert_eq!(preview["conversion"]["warnings"]["duplicate_exports"], "1");
    server
        .http
        .delete(format!("{}/v2/jobs/{id}", server.url))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        upload(&server, "jobs", Some(PCAPNG), Value::Null, Some(key))
            .await
            .status(),
        409
    );
}

#[tokio::test]
#[ignore = "requires matched executables"]
async fn conversion_validation_rejects_bad_inputs_without_admission() {
    let server = Server::start().await;
    for bytes in [
        include_bytes!("fixtures/pcapng-m2-only.pcapng").as_slice(),
        include_bytes!("fixtures/pcap-m2-only.pcap").as_slice(),
        &PCAPNG[..20],
    ] {
        let response = upload(&server, "jobs", Some(bytes), Value::Null, None).await;
        assert_eq!(response.status(), 400);
        let text = response.text().await.unwrap();
        assert!(!text.contains("source.capture"));
    }
    for options in [
        json!({"bssid":"000000000000"}),
        json!({"bssid":"010203040506"}),
        json!({"bssid":"02:123:4:56:78:90"}),
        json!({"ssid_hex":"41"}),
        json!({"bssid":"021122334455","ssid_hex":""}),
        json!({"bssid":"021122334455","ssid_hex":"41".repeat(33)}),
        json!({"unknown":true}),
    ] {
        assert_eq!(
            upload(&server, "previews", Some(PCAPNG), options, None)
                .await
                .status(),
            400
        );
    }
    for bytes in [None, Some(support::INPUT)] {
        assert_eq!(
            upload(
                &server,
                "previews",
                bytes,
                json!({"bssid":"021122334455"}),
                None
            )
            .await
            .status(),
            400
        );
    }
    assert_eq!(server.get("/v2/jobs").await["total"], "0");
    // Invalid search syntax is still a caller error, even with valid conversion.
    let invalid_mask = server
        .submit_bytes("?unknown", 0, 0, None, PCAPNG.to_vec())
        .await;
    assert_eq!(invalid_mask.status(), 400);
    assert!(
        !invalid_mask
            .text()
            .await
            .unwrap()
            .contains(&server.data.path().display().to_string())
    );
    let invalid_hash = server
        .submit_bytes("ABCDEF12", 0, 0, None, b"not-hashes\n".to_vec())
        .await;
    assert_eq!(invalid_hash.status(), 400);
    assert!(
        !invalid_hash
            .text()
            .await
            .unwrap()
            .contains(&server.data.path().display().to_string())
    );
    let direct = server
        .submit("synthetic-test-password", 1, 0, None)
        .await
        .json::<Value>()
        .await
        .unwrap();
    let id = direct["id"].as_str().unwrap();
    server.wait(id, &["recovered", "limit_reached"]).await;
    assert!(server.action(id, "stop").await.status().is_success());
    assert!(direct.get("conversion").is_none());
    assert_eq!(
        std::fs::read_dir(server.data.path().join("staging"))
            .unwrap()
            .count(),
        0
    );
}
