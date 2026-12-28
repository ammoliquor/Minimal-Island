use std::path::PathBuf;

/// %APPDATA%\Island: settings, token and log.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("Island")
}

pub fn token_path() -> PathBuf {
    data_dir().join("token")
}

/// The overlay's secret. Only this Windows user can read %APPDATA%, so a request carrying it
/// comes from this user's tools, not from a web page or another account.
pub fn read_token() -> Option<String> {
    std::fs::read_to_string(token_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
