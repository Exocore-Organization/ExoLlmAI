use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum ModelsCommand {
    #[command(about = "List all available models")]
    List {
        #[arg(short, long)]
        provider: Option<String>,

        #[arg(long)]
        capability: Option<String>,
    },

    #[command(about = "Show model details")]
    Show {
        #[arg(short, long)]
        id: String,
    },

    #[command(about = "Refresh model catalog from providers")]
    Refresh,

    #[command(about = "Search models by name or capability")]
    Search { query: String },
}

pub async fn execute(
    command: ModelsCommand,
    _config: &Config,
    format: Format,
) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        ModelsCommand::List {
            provider,
            capability,
        } => {
            output.info(&format!(
                "Listing models for provider: {:?}, capability: {:?}",
                provider, capability
            ))?;
        }
        ModelsCommand::Show { id } => {
            output.info(&format!("Showing model: {}", id))?;
        }
        ModelsCommand::Refresh => {
            output.info("Refreshing model catalog...")?;
        }
        ModelsCommand::Search { query } => {
            output.info(&format!("Searching models: {}", query))?;
        }
    }

    Ok(())
}
