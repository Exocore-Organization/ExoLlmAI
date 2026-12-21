use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum SetupCommand {
    #[command(about = "Run interactive setup wizard")]
    Wizard,

    #[command(about = "Configure a specific provider")]
    Provider {
        #[arg(short, long)]
        name: String,
    },

    #[command(about = "Create default configuration")]
    Init,

    #[command(about = "Validate current setup")]
    Validate,
}

pub async fn execute(command: SetupCommand, _config: &Config, format: Format) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        SetupCommand::Wizard => {
            output.info("Starting interactive setup wizard...")?;
        }
        SetupCommand::Provider { name } => {
            output.info(&format!("Configuring provider: {}", name))?;
        }
        SetupCommand::Init => {
            output.info("Creating default configuration...")?;
        }
        SetupCommand::Validate => {
            output.info("Validating current setup...")?;
        }
    }

    Ok(())
}
