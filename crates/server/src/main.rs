use server::{build_router, Db};
use std::env;
use std::sync::Arc;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let addr = env::var("STARS_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".to_string());
    let db_path = env::var("STARS_DB_PATH").unwrap_or_else(|_| "./stars.db".to_string());
    let web_dir = env::var("STARS_WEB_DIR").unwrap_or_else(|_| "./web".to_string());

    let db = Arc::new(Db::open(&db_path).expect("Failed to open SQLite database"));
    let app = build_router(db, &web_dir);

    let listener = TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("Failed to bind {}: {}", addr, e));
    println!("Gaseous Orbs! server listening on http://{}", addr);

    axum::serve(listener, app).await.expect("Server error");
}
