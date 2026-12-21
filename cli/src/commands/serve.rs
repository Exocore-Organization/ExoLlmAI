use crate::output::{Format, Output};
use exollmapi_core::{Config, Error};

fn server_config(config: &Config, port: Option<u16>, host: Option<String>) -> Config {
    let mut server_config = config.clone();
    if let Some(port) = port {
        server_config.server.port = port;
    }
    if let Some(host) = host {
        server_config.server.host = host;
    }
    server_config
}

pub async fn execute(
    port: Option<u16>,
    host: Option<String>,
    config: &Config,
) -> Result<(), Error> {
    let server_config = server_config(config, port, host);

    let output = Output::new(Format::Table);

    output.info(&format!(
        "Starting server on {}:{}",
        server_config.server.host, server_config.server.port
    ))?;

    exollmapi_server::start_server(server_config).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::server_config;
    use exollmapi_core::Config;

    #[test]
    fn serve_overrides_only_explicit_bind_options() {
        let mut config = Config::default();
        config.server.host = "127.0.0.2".into();
        config.server.port = 9000;

        let unchanged = server_config(&config, None, None);
        assert_eq!(unchanged.server.host, "127.0.0.2");
        assert_eq!(unchanged.server.port, 9000);

        let overridden = server_config(&config, Some(8088), Some("127.0.0.1".into()));
        assert_eq!(overridden.server.host, "127.0.0.1");
        assert_eq!(overridden.server.port, 8088);
    }
}
