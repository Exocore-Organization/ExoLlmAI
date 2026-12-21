use exollmapi_core::Config;

pub fn load_config(explicit_path: Option<&str>) -> Config {
    match explicit_path {
        Some(path) => Config::load_from(path).unwrap_or_default(),
        None => Config::load().unwrap_or_default(),
    }
}
