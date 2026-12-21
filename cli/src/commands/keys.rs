use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum KeysCommand {
    #[command(about = "List all API keys")]
    List {
        #[arg(short, long)]
        provider: Option<String>,
    },

    #[command(about = "Add a new API key")]
    Add {
        #[arg(short, long)]
        provider: String,

        #[arg(short, long)]
        key: String,

        #[arg(short, long)]
        name: Option<String>,
    },

    #[command(about = "Remove an API key")]
    Remove {
        #[arg(short, long)]
        id: String,
    },

    #[command(about = "Test an API key")]
    Test {
        #[arg(short, long)]
        id: String,
    },

    #[command(about = "Set default key for provider")]
    Default {
        #[arg(short, long)]
        provider: String,

        #[arg(short, long)]
        id: String,
    },
}

pub async fn execute(command: KeysCommand, _config: &Config, format: Format) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        KeysCommand::List { provider } => {
            output.info(&format!("Listing keys for provider: {:?}", provider))?;
        }
        KeysCommand::Add {
            provider,
            key: _,
            name,
        } => {
            output.info(&format!(
                "Adding key for provider: {} with name: {:?}",
                provider, name
            ))?;
        }
        KeysCommand::Remove { id } => {
            output.info(&format!("Removing key: {}", id))?;
        }
        KeysCommand::Test { id } => {
            output.info(&format!("Testing key: {}", id))?;
        }
        KeysCommand::Default { provider, id } => {
            output.info(&format!(
                "Setting default key {} for provider: {}",
                id, provider
            ))?;
        }
    }

    Ok(())
}
