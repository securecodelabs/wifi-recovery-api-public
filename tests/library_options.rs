use clap::Parser;
use serde_json::{Value, json};
use wifi_recovery_api::{config::Config, library::Operation, store::Store};

fn request() -> Value {
    json!({"action":"prepare","catalog_id":"lt","case":["original"],"transliteration":"both"})
}

fn config() -> Config {
    Config::parse_from([
        "api",
        "--data-dir",
        "unused",
        "--engine",
        "engine",
        "--converter",
        "converter",
        "--wordlists",
        "words",
    ])
}

#[tokio::test]
async fn preparation_forwards_literal_substitutions_or_the_preset() {
    let mut value = request();
    value["substitutions"] = json!(["o=0", "a= ", "s=$"]);
    let op: Operation = serde_json::from_value(value.clone()).unwrap();
    let args = op.arguments(&config()).await.unwrap();
    let actual: Vec<_> = args.iter().map(|v| v.to_str().unwrap()).collect();
    assert_eq!(
        &actual[actual.len() - 6..],
        &[
            "--substitute",
            "o=0",
            "--substitute",
            "a= ",
            "--substitute",
            "s=$"
        ]
    );
    value.as_object_mut().unwrap().remove("substitutions");
    value["leet"] = true.into();
    let op: Operation = serde_json::from_value(value).unwrap();
    assert_eq!(
        op.arguments(&config()).await.unwrap().last().unwrap(),
        "--leet"
    );
}

#[tokio::test]
async fn invalid_mapping_requests_fail_before_task_creation() {
    for mappings in [
        json!(["a=00"]),
        json!(["a=a"]),
        json!(["ą=a"]),
        json!(["a=\n"]),
        json!(["a=4", "a=@"]),
        json!(vec!["a=4"; 53]),
    ] {
        let mut value = request();
        value["substitutions"] = mappings;
        let op: Operation = serde_json::from_value(value).unwrap();
        assert!(op.arguments(&config()).await.is_err());
    }
    let mut value = request();
    value["leet"] = true.into();
    value["substitutions"] = json!(["o=0"]);
    assert!(
        serde_json::from_value::<Operation>(value)
            .unwrap()
            .arguments(&config())
            .await
            .is_err()
    );
    for extra in [
        json!({"leet":null}),
        json!({"leet":"true"}),
        json!({"substitutions":null}),
        json!({"substitutions":"o=0"}),
        json!({"leet_mode":"all"}),
    ] {
        let mut value = request();
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(serde_json::from_value::<Operation>(value).is_err());
    }
}

#[test]
fn saved_v2_prepare_tasks_without_new_fields_still_load() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("jobs.sqlite3");
    let store = Store::open(&db).unwrap();
    let task = json!({"id":"12345678-1234-4234-8234-123456789abc","operation":request(),"state":"completed","created_at_ms":"1","updated_at_ms":"2","progress":null,"result":null,"error":null});
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("INSERT INTO library_task VALUES(1,?1)", [task.to_string()])
        .unwrap();
    let saved = serde_json::to_value(store.task().unwrap().unwrap()).unwrap();
    assert_eq!(saved["operation"]["leet"], false);
    assert_eq!(saved["operation"]["substitutions"], json!([]));
}

#[tokio::test]
async fn preparation_requires_unique_cases_and_a_positive_optional_cap() {
    for fields in [
        json!({"case":["original","original"]}),
        json!({"max_word_bytes":0}),
    ] {
        let mut value = request();
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let operation: Operation = serde_json::from_value(value).unwrap();
        assert!(operation.arguments(&config()).await.is_err());
    }
    for cap in [None, Some(1_u32), Some(u32::MAX)] {
        let mut value = request();
        value["case"] = json!(["upper", "original"]);
        value["max_word_bytes"] = json!(cap);
        let operation: Operation = serde_json::from_value(value).unwrap();
        let args = operation.arguments(&config()).await.unwrap();
        let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|a| a == ["--case", "upper,original"]));
        assert_eq!(args.contains(&"--max-word-bytes"), cap.is_some());
    }
}
