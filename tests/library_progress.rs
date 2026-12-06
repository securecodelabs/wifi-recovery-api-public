pub mod support;

use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::Server;
use tokio::process::Command;

const WORDS: &str = "synthetic-password\n";

async fn completed(server: &Server, action: &str) -> Value {
    let response = server
        .http
        .post(format!("{}/v2/library/tasks", server.url))
        .json(&json!({"action":action,"catalog_id":"words"}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "{response:?}");
    let created: Value = response.json().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let task = server.get("/v2/library/task").await;
        assert_eq!(task["id"], created["id"]);
        if task["state"] != "running" {
            assert_eq!(task["state"], "completed", "{task}");
            return task;
        }
        assert!(Instant::now() < deadline, "Task timed out: {task}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn assert_client_views(server: &Server, task: &Value, phase: &str) {
    let client =
        std::env::var_os("WIFI_TEST_CLIENT").expect("Set WIFI_TEST_CLIENT to the v2 client");
    let expected = format!("{phase}: {} / {} bytes", WORDS.len(), WORDS.len());
    for flags in [vec![], vec!["--details"], vec!["--watch"], vec!["--json"]] {
        let mut command = Command::new(&client);
        command
            .args(["--server", &server.url, "wordlists", "task"])
            .args(&flags)
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .expect("Client timed out")
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if flags == ["--json"] {
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                *task
            );
        } else {
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(text.contains(&expected), "{flags:?}: {text}");
            assert!(!text.contains("unknown / unknown unknown"), "{text}");
        }
    }
}

#[tokio::test]
#[ignore = "Requires matched API, engine, converter, wordlists helper and client binaries"]
async fn download_and_unpack_progress_reaches_every_client_view() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes = axum::Router::new().route("/words", axum::routing::get(|| async { WORDS }));
    let source = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let catalog = format!(
        "schema_version = 2\nstorage_dir = 'unused'\n\
         [[wordlists]]\nid='words'\nname='Synthetic words'\ncategory='Test'\n\
         description='Synthetic progress fixture'\nsource_page='http://127.0.0.1:{port}/'\n\
         url='http://127.0.0.1:{port}/words'\nfilename='words.txt'\nformat='plain'\n\
         license='CC0'\nmax_download_bytes=1048576\nmax_unpacked_bytes=1048576\n"
    );
    let mut server = Server::configured(Some(&catalog)).await;
    // Download finishes by verifying the saved archive before publishing its receipt.
    for (action, phase) in [("download", "Verifying archive"), ("unpack", "Unpacking")] {
        let task = completed(&server, action).await;
        let progress = &task["progress"];
        assert_eq!(progress["schema_version"], 2);
        assert_eq!(progress["type"], "progress");
        assert_eq!(progress["phase"], phase);
        assert_eq!(progress["done"], WORDS.len());
        assert_eq!(progress["total"], WORDS.len());
        assert_eq!(progress["unit"], "bytes");
        assert_eq!(progress["total_estimated"], false);
        assert!(progress["bytes_per_second"].as_f64().unwrap().is_finite());
        assert!(progress.get("bytes_done").is_none());
        assert!(progress.get("bytes_total").is_none());
        assert_client_views(&server, &task, phase).await;
        server.restart().await;
        assert_eq!(server.get("/v2/library/task").await, task);
    }
    assert_eq!(
        std::fs::read_to_string(server.data.path().join("wordlists/words/ready/words.txt"))
            .unwrap(),
        WORDS
    );
    source.abort();
}
