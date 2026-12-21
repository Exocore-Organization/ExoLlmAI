use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum DetectCommand {
    #[command(about = "Auto-detect all providers")]
    All,

    #[command(about = "Detect local providers (Ollama, LM Studio)")]
    Local,

    #[command(about = "Detect cloud providers from environment")]
    Cloud,

    #[command(about = "Scan for available models on a provider")]
    Models {
        #[arg(short, long)]
        provider: String,
    },
}

pub async fn execute(
    command: DetectCommand,
    _config: &Config,
    format: Format,
) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        DetectCommand::All => {
            output.info("Auto-detecting all providers...")?;
        }
        DetectCommand::Local => {
            output.info("Detecting local providers...")?;
        }
        DetectCommand::Cloud => {
            output.info("Detecting cloud providers from environment...")?;
        }
        DetectCommand::Models { provider } => {
            output.info(&format!("Scanning models for provider: {}", provider))?;
        }
    }

    Ok(())
}
