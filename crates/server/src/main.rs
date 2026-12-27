use server::{build_router_with_arena, ArenaDb, Db};
use std::env;
use std::path::Path;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

fn default_arena_db_path(stars_db_path: &str) -> String {
    if stars_db_path == ":memory:" {
        return ":memory:".to_string();
    }
    let p = Path::new(stars_db_path);
    match p.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join("arena.db").to_string_lossy().into_owned(),
        _ => "./arena.db".to_string(),
    }
}

#[tokio::main]
async fn main() {
    let addr = env::var("STARS_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".to_string());
    let db_path = env::var("STARS_DB_PATH").unwrap_or_else(|_| "./stars.db".to_string());
    let arena_db_path =
        env::var("STARS_ARENA_DB_PATH").unwrap_or_else(|_| default_arena_db_path(&db_path));
    let web_dir = env::var("STARS_WEB_DIR").unwrap_or_else(|_| "./web".to_string());

    let db = Arc::new(Db::open(&db_path).expect("Failed to open SQLite database"));
    let arena_db = Arc::new(ArenaDb::open(&arena_db_path).expect("Failed to open Arena SQLite database"));
    let app = build_router_with_arena(db, arena_db, &web_dir);

    let listener = TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("Failed to bind {}: {}", addr, e));
    println!(
        "Gaseous Orbs! server listening on http://{} (arena_db={})",
        addr, arena_db_path
    );

    // Registration limits need the peer address.
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service).await.expect("Server error");
}
