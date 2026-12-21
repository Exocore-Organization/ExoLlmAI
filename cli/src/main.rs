mod commands;
mod config;
pub mod output;

use clap::{Parser, Subcommand};
use exollmapi_core::Error;
use tracing::Level;
use tracing_subscriber::FmtSubscriber;

#[derive(Parser, Debug)]
#[command(
    name = "exollmai",
    version,
    about = "ExoLlmAI native desktop app and CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    #[arg(short, long, global = true, default_value = "info")]
    log_level: Level,

    #[arg(long, global = true)]
    config: Option<String>,

    #[arg(short, long, global = true)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    #[command(
        about = "Open the native desktop app; closing its window keeps the server running in the system tray"
    )]
    Desktop,

    #[command(about = "Open the dashboard in the system web browser")]
    Web,

    #[command(about = "Manage API keys")]
    Keys {
        #[command(subcommand)]
        command: commands::keys::KeysCommand,
    },

    #[command(about = "Manage models")]
    Models {
        #[command(subcommand)]
        command: commands::models::ModelsCommand,
    },

    #[command(about = "Health checks and diagnostics")]
    Doctor {
        #[command(subcommand)]
        command: commands::doctor::DoctorCommand,
    },

    #[command(about = "Auto-detect providers and models")]
    Detect {
        #[command(subcommand)]
        command: commands::detect::DetectCommand,
    },

    #[command(about = "Interactive setup wizard")]
    Setup {
        #[command(subcommand)]
        command: commands::setup::SetupCommand,
    },

    #[command(about = "Start the server")]
    Serve {
        #[arg(short, long)]
        port: Option<u16>,

        #[arg(long)]
        host: Option<String>,
    },

    #[command(about = "Generate tool definitions")]
    Generate {
        #[command(subcommand)]
        command: commands::generate::GenerateCommand,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Commands::Desktop);
    if matches!(&command, Commands::Desktop) {
        return exollmapi_desktop::native_app::run();
    }
    if matches!(&command, Commands::Web) {
        return exollmapi_desktop::native_app::run_web();
    }

    let subscriber = FmtSubscriber::builder()
        .with_max_level(cli.log_level)
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("Setting default subscriber failed");

    let config = config::load_config(cli.config.as_deref());

    let output_format = if cli.json {
        output::Format::Json
    } else {
        output::Format::Table
    };

    let result: Result<(), Error> = match command {
        Commands::Desktop => unreachable!("desktop command returned above"),
        Commands::Web => unreachable!("web command returned above"),
        Commands::Keys { command } => {
            commands::keys::execute(command, &config, output_format).await
        }
        Commands::Models { command } => {
            commands::models::execute(command, &config, output_format).await
        }
        Commands::Doctor { command } => {
            commands::doctor::execute(command, &config, output_format).await
        }
        Commands::Detect { command } => {
            commands::detect::execute(command, &config, output_format).await
        }
        Commands::Setup { command } => {
            commands::setup::execute(command, &config, output_format).await
        }
        Commands::Serve { port, host } => commands::serve::execute(port, host, &config).await,
        Commands::Generate { command } => {
            commands::generate::execute(command, &config, output_format).await
        }
    };

    if let Err(e) = result {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_subcommand_defaults_to_the_desktop_app() {
        let cli = Cli::try_parse_from(["exollmai"]).unwrap();
        assert!(cli.command.is_none());
    }

    #[test]
    fn desktop_has_a_short_explicit_command() {
        let cli = Cli::try_parse_from(["exollmai", "desktop"]).unwrap();
        assert!(matches!(cli.command, Some(Commands::Desktop)));
    }

    #[test]
    fn web_mode_is_explicit() {
        let cli = Cli::try_parse_from(["exollmai", "web"]).unwrap();
        assert!(matches!(cli.command, Some(Commands::Web)));
    }
}
