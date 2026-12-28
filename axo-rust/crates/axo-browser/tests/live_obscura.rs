//! Live checks against the real Obscura binary and the open internet.
//! Run with `cargo test -p axo-browser --test live_obscura -- --ignored --nocapture`.

use std::path::PathBuf;

use axo_browser::{BrowserSession, EngineKind};

fn search_dirs() -> Vec<PathBuf> {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    vec![crate_dir.join("../../../.build/obscura")]
}

async fn session(url: &str) -> BrowserSession {
    let profile = std::env::temp_dir().join("axo-obscura-live");
    let session = BrowserSession::launch_with(
        &profile,
        url,
        390,
        720,
        Some(EngineKind::ObscuraStealth),
        &search_dirs(),
    )
    .await
    .expect("Obscura starts and renders");
    assert_eq!(session.engine(), EngineKind::ObscuraStealth);
    session
}

#[tokio::test]
#[ignore]
async fn opens_github_with_the_obscura_engine() {
    let session = session("about:blank").await;

    let page = session.navigate("https://github.com").await.unwrap();
    println!("title: {}", page.title);
    assert!(
        page.title.to_lowercase().contains("github"),
        "unexpected title {:?}",
        page.title
    );
    let text = session.text().await.unwrap();
    assert!(text.to_lowercase().contains("github"));
    let frame = session.frame().await.unwrap();
    assert!(frame.starts_with("data:image/png;base64,"));
    assert!(frame.len() > 20_000, "frame is {} bytes", frame.len());
    session.close();
}

#[tokio::test]
#[ignore]
async fn searches_duckduckgo_for_github() {
    let session = session("https://duckduckgo.com/?q=github").await;
    // DuckDuckGo renders results over script; poll until they land.
    let mut text = String::new();
    for round in 0..12 {
        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        text = session.text().await.unwrap().to_lowercase();
        println!("round {round}: {} chars", text.len());
        if text.matches("github").count() > 2 {
            break;
        }
    }
    println!("first 600: {}", &text.chars().take(600).collect::<String>());
    assert!(text.contains("github"), "no results text for github");
    session.close();
}

#[tokio::test]
#[ignore]
async fn passes_a_fingerprint_check_without_the_webdriver_flag() {
    let session = session("https://bot.sannysoft.com").await;
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let text = session.text().await.unwrap();
    println!("{text}");
    let webdriver = text
        .lines()
        .find(|line| line.to_lowercase().contains("webdriver"))
        .unwrap_or("")
        .to_string();
    println!("webdriver row: {webdriver}");
    assert!(text.contains("WebDriver"), "the check page did not render");
    assert!(
        !webdriver.to_lowercase().contains("present"),
        "webdriver leaked: {webdriver}"
    );
    session.close();
}
