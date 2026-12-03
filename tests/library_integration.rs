pub mod support;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::{INPUT, Server};
use uuid::Uuid;

const WORDS: &str = "wrong-password\nsynthetic-test-password\n";

async fn fixture() -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes = axum::Router::new()
        .route(
            "/words",
            axum::routing::get(|| async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                WORDS
            }),
        )
        .route(
            "/slow",
            axum::routing::get(|| async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                WORDS
            }),
        );
    let task = tokio::spawn(async move {
        axum::serve(listener, routes).await.unwrap();
    });
    let mut catalog = "schema_version = 2\nstorage_dir = 'unused'\n".to_owned();
    for id in ["words", "slow"] {
        catalog += &format!(
            "\n[[wordlists]]\nid = '{id}'\nname = 'Synthetic words'\ncategory = 'Test'\ndescription = 'Synthetic fixture'\nsource_page = 'http://127.0.0.1:{port}/'\nurl = 'http://127.0.0.1:{port}/{id}'\nfilename = '{id}.txt'\nformat = 'plain'\nlicense = 'CC0 synthetic'\nmax_download_bytes = 1048576\nmax_unpacked_bytes = 1048576\n"
        );
    }
    (catalog, task)
}

async fn begin(server: &Server, operation: Value) -> Value {
    let response = server
        .http
        .post(format!("{}/v2/library/tasks", server.url))
        .json(&operation)
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    response.json().await.unwrap()
}

async fn finished(server: &Server, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let task = server.get("/v2/library/task").await;
        assert_eq!(task["id"], id);
        if task["state"] != "running" {
            return task;
        }
        assert!(Instant::now() < deadline, "Task timed out: {task}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn complete(server: &Server, operation: Value) -> Value {
    let task = begin(server, operation).await;
    let task = finished(server, task["id"].as_str().unwrap()).await;
    assert_eq!(task["state"], "completed", "{task}");
    task
}

#[tokio::test]
#[ignore = "Requires the real v2 engine and wordlists helper"]
async fn restart_resolves_helper_ownership_and_cleans_unpublished_staging() {
    let (catalog, source) = fixture().await;
    let mut server = Server::configured(Some(&catalog)).await;
    let launched = begin(&server, json!({"action":"download","catalog_id":"slow"})).await;
    // Model a preparation/import publication interrupted before durable rename.
    let library = server.data.path().join("wordlists");
    let deadline = Instant::now() + Duration::from_secs(10);
    while wifi_recovery_api::process::lock(&library.join(".wifi-wordlists.lock")).is_ok() {
        assert!(
            Instant::now() < deadline,
            "Helper never took library ownership"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let scratch = library.join(".prepare-interrupted");
    std::fs::create_dir(&scratch).unwrap();
    std::fs::write(scratch.join("incomplete"), b"not a published version").unwrap();
    let importing = library.join("versions/.import-interrupted");
    std::fs::create_dir_all(&importing).unwrap();
    std::fs::write(importing.join("words.txt"), b"partial").unwrap();
    server.restart().await;
    let task = server.get("/v2/library/task").await;
    assert_eq!(task["id"], launched["id"]);
    assert_eq!(task["state"], "interrupted");
    assert!(!scratch.exists());
    assert!(!importing.exists());
    assert_eq!(
        server.get("/v2/library/wordlists").await["versions"],
        json!([])
    );
    complete(&server, json!({"action":"download","catalog_id":"words"})).await;
    source.abort();
}

#[tokio::test]
#[ignore = "Requires the real v2 engine and wordlists helper"]
async fn catalog_library_references_busy_and_replay_work_together() {
    let (catalog, source) = fixture().await;
    let mut server = Server::configured(Some(&catalog)).await;
    let key = Uuid::new_v4();
    let response = server.submit("wrong-password", 0, 0, Some(key)).await;
    assert_eq!(response.status(), 201);
    let job: Value = response.json().await.unwrap();
    server
        .wait(job["id"].as_str().unwrap(), &["exhausted"])
        .await;
    let task = begin(&server, json!({"action":"download","catalog_id":"words"})).await;
    assert_eq!(
        server
            .submit("wrong-password", 0, 0, Some(key))
            .await
            .status(),
        200
    );
    assert_eq!(
        server.submit("wrong-password", 0, 0, None).await.status(),
        409
    );
    assert_eq!(
        server
            .http
            .get(format!("{}/v2/library/wordlists", server.url))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        finished(&server, task["id"].as_str().unwrap()).await["state"],
        "completed"
    );
    complete(&server, json!({"action":"unpack","catalog_id":"words"})).await;
    let files = server.get("/v2/library/catalog/words/files").await;
    assert_eq!(files["files"], json!(["words.txt"]));
    let imported = complete(
        &server,
        json!({"action":"register","catalog_id":"words","file":"words.txt","format":"text"}),
    )
    .await;
    let id = imported["result"]["manifest"]["id"].as_str().unwrap();
    let response = server
        .submit_search(
            json!({"mode":"wordlist","wordlist_ids":[id]}),
            None,
            INPUT.to_vec(),
        )
        .await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
    let job: Value = response.json().await.unwrap();
    let job_id = job["id"].as_str().unwrap();
    server.wait(job_id, &["recovered"]).await;
    let info = server.get(&format!("/v2/library/wordlists/{id}")).await;
    assert_eq!(info["references"], json!([format!("api-job-{job_id}")]));
    server.restart().await;
    let denied = begin(&server, json!({"action":"delete","wordlist_id":id})).await;
    assert_eq!(
        finished(&server, denied["id"].as_str().unwrap()).await["state"],
        "failed"
    );
    let deleted = server
        .http
        .delete(format!("{}/v2/jobs/{job_id}", server.url))
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 204);
    complete(&server, json!({"action":"delete","wordlist_id":id})).await;
    assert_eq!(
        server.get("/v2/library/wordlists").await["versions"],
        json!([])
    );
    source.abort();
}

#[tokio::test]
#[ignore = "Requires the real v2 engine and wordlists helper"]
async fn cleanup_failure_blocks_new_work_until_restart_reconciles() {
    let (catalog, source) = fixture().await;
    let mut server = Server::configured(Some(&catalog)).await;
    complete(&server, json!({"action":"download","catalog_id":"words"})).await;
    complete(&server, json!({"action":"unpack","catalog_id":"words"})).await;
    let imported = complete(
        &server,
        json!({"action":"register","catalog_id":"words","file":"words.txt","format":"text"}),
    )
    .await;
    let id = imported["result"]["manifest"]["id"].as_str().unwrap();
    let response = server
        .submit_search(
            json!({"mode":"wordlist","wordlist_ids":[id]}),
            None,
            INPUT.to_vec(),
        )
        .await;
    assert_eq!(response.status(), 201);
    let job: Value = response.json().await.unwrap();
    let job_id = job["id"].as_str().unwrap();
    server.wait(job_id, &["recovered"]).await;
    // Inject a reference read failure after admission, before deletion cleanup.
    let reference = server.data.path().join(format!(
        "wordlists/versions/{id}/references/api-job-{job_id}"
    ));
    let record = std::fs::read(&reference).unwrap();
    std::fs::write(&reference, b"invalid reference record").unwrap();
    let deleted = server
        .http
        .delete(format!("{}/v2/jobs/{job_id}", server.url))
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 500);
    let readiness = server
        .http
        .get(format!("{}/readyz", server.url))
        .send()
        .await
        .unwrap();
    assert_eq!(readiness.status(), 503);
    assert!(readiness.text().await.unwrap().contains("restart"));
    assert_eq!(
        server.submit("wrong-password", 0, 0, None).await.status(),
        409
    );
    assert!(server.get("/v2/jobs").await["jobs"].is_array());
    std::fs::write(&reference, record).unwrap();
    server.restart().await;
    assert_eq!(
        server.get(&format!("/v2/library/wordlists/{id}")).await["references"],
        json!([])
    );
    assert!(!server.data.path().join("jobs").join(job_id).exists());
    let admitted = server.submit("wrong-password", 0, 0, None).await;
    assert_eq!(admitted.status(), 201);
    let admitted: Value = admitted.json().await.unwrap();
    server
        .wait(admitted["id"].as_str().unwrap(), &["exhausted"])
        .await;
    source.abort();
}

#[tokio::test]
#[ignore = "Requires the real v2 engine and wordlists helper"]
async fn library_mutation_requires_idle_recovery_and_cancel_releases_slot() {
    let (catalog, source) = fixture().await;
    let server = Server::configured(Some(&catalog)).await;
    let response = server.submit("unknown?d?d?d?d?d?d", 0, 0, None).await;
    assert_eq!(response.status(), 201);
    let job: Value = response.json().await.unwrap();
    let job_id = job["id"].as_str().unwrap();
    let operation = json!({"action":"download","catalog_id":"slow"});
    let busy = server
        .http
        .post(format!("{}/v2/library/tasks", server.url))
        .json(&operation)
        .send()
        .await
        .unwrap();
    assert_eq!(busy.status(), 409);
    server.action(job_id, "stop").await;
    server.wait(job_id, &["stopped"]).await;
    let task = begin(&server, operation).await;
    let task_id = task["id"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cancel = server
        .http
        .post(format!("{}/v2/library/tasks/{task_id}/cancel", server.url))
        .send()
        .await
        .unwrap();
    assert!(cancel.status().is_success());
    assert_eq!(finished(&server, task_id).await["state"], "cancelled");
    assert!(server.get("/v2/library/wordlists").await["versions"].is_array());
    source.abort();
}
