mod support;
use support::{INPUT, Server};
use uuid::Uuid;

#[tokio::test]
#[ignore = "Requires the updated real WIFI_TEST_ENGINE; verifies range boundaries and restart/resume"]
async fn incremental_job_preserves_range_budget_identity_and_checkpoint() {
    let search = serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"synthetic-test-passwor?l"}], "increment":true,
        "increment_min":22, "increment_max":23, "candidate_limit":"1"});
    range_restart_resume(search).await;
}

#[tokio::test]
#[ignore = "Requires the updated real WIFI_TEST_ENGINE; verifies compact repetition across restart/resume"]
async fn compact_job_preserves_range_budget_identity_and_checkpoint() {
    let search = serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"synthetic-test-passwor?l{0,1}"}],
        "candidate_limit":"1"});
    range_restart_resume(search).await;
}

async fn range_restart_resume(search: serde_json::Value) {
    let mut server = Server::start().await;
    let fixed = server.submit("wrongpass", 0, 0, None).await;
    assert_eq!(fixed.status(), 201);
    let key = Uuid::new_v4();
    // One literal candidate at length 22, then 26 at length 23. The known
    // synthetic password has length 23 and ends in 'd'.
    let response = server
        .submit_search(search.clone(), Some(key), INPUT.to_vec())
        .await;
    assert_eq!(response.status(), 201);
    let job: serde_json::Value = response.json().await.unwrap();
    let id = job["id"].as_str().unwrap();
    server.wait(id, &["limit_reached"]).await;
    let detail = server.get(&format!("/v2/jobs/{id}")).await;
    assert_eq!(detail["progress"]["total_candidates"], "27");
    assert_eq!(detail["progress"]["tested_candidates"], "1");
    server.restart().await;
    let detail = server.get(&format!("/v2/jobs/{id}")).await;
    assert_eq!(detail["search"]["masks"], search["masks"]);
    let retry = server
        .submit_search(search.clone(), Some(key), INPUT.to_vec())
        .await;
    assert_eq!(retry.status(), 200);
    assert_eq!(retry.json::<serde_json::Value>().await.unwrap()["id"], id);
    let mut changed = search.clone();
    changed["masks"][0]["value"] = "wrongpass".into();
    assert_eq!(
        server
            .submit_search(changed, Some(key), INPUT.to_vec())
            .await
            .status(),
        409
    );
    resume_to_password(&server, id).await;
}

async fn resume_to_password(server: &Server, id: &str) {
    for attempt in 2..=5 {
        assert!(server.action(id, "resume").await.status().is_success());
        let expected = if attempt == 5 {
            "recovered"
        } else {
            "limit_reached"
        };
        let detail = server.wait(id, &[expected]).await;
        assert_eq!(detail["attempts"].as_array().unwrap().len(), attempt);
    }
    let result = server.get(&format!("/v2/jobs/{id}/result")).await;
    assert_eq!(
        result["engine_result"]["matches"][0]["password_hex"],
        hex::encode("synthetic-test-password")
    );
}

#[tokio::test]
#[ignore = "Requires the updated real WIFI_TEST_ENGINE; validates HTTP range requests"]
async fn incremental_http_preview_defaults_and_rejections() {
    let server = Server::start().await;
    let preview = server
        .http
        .post(format!("{}/v2/previews", server.url))
        .multipart(reqwest::multipart::Form::new().text("metadata", serde_json::json!({"search":{"mode":"mask","masks":[{"kind":"mask","value":"Home?d?d?d?d?d?d"}], "increment":true}}).to_string()))
        .send()
        .await
        .unwrap();
    assert_eq!(preview.status(), 200);
    let preview: serde_json::Value = preview.json().await.unwrap();
    assert_eq!(preview["valid_candidates"], "1110000");
    assert_eq!(preview["request"]["search"]["increment_min"], 8);
    for invalid in [
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"password"}], "increment_min":8}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"password"}], "increment":true, "increment_min":9}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"password"}], "increment":true, "increment_max":64}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"password"}], "increment":true, "unknown":1}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"?H{10}"}], "increment":true}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"password?d{4,0}"}]}),
        serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"?d{7,8}"}]}),
    ] {
        assert_eq!(
            server
                .submit_search(invalid, None, INPUT.to_vec())
                .await
                .status(),
            400
        );
    }
    let fixed = server.submit("wrongpass", 0, 0, None).await;
    assert_eq!(fixed.status(), 201);
    let key = Uuid::new_v4();
    let default = serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"wrongpass"}], "increment":true});
    let response = server
        .submit_search(default, Some(key), INPUT.to_vec())
        .await;
    assert_eq!(response.status(), 201);
    let explicit = serde_json::json!({"mode":"mask","masks":[{"kind":"mask","value":"wrongpass"}], "increment":true, "increment_min":8, "increment_max":63});
    assert_eq!(
        server
            .submit_search(explicit, Some(key), INPUT.to_vec())
            .await
            .status(),
        200
    );
}
