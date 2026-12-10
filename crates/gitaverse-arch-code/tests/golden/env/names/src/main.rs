fn main() {
    // std::env::var("COMMENTED_OUT") is not read.
    let port = std::env::var("APP_PORT").unwrap_or_default();
    let version = env!("CARGO_PKG_VERSION");
    let build = option_env!("BUILD_ID");
    let raw = r#"env::var("IN_A_RAW_STRING")"#;
    let dsn = std::env::var_os("SENTRY_DSN");
    println!("{port} {version} {build:?} {raw} {dsn:?}");
}
