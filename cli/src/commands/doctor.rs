use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum DoctorCommand {
    #[command(about = "Run all health checks")]
    Check,

    #[command(about = "Test provider connectivity")]
    Providers,

    #[command(about = "Validate configuration")]
    Config,

    #[command(about = "Check database connectivity")]
    Database,
}

pub async fn execute(
    command: DoctorCommand,
    _config: &Config,
    format: Format,
) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        DoctorCommand::Check => {
            output.info("Running all health checks...")?;
        }
        DoctorCommand::Providers => {
            output.info("Testing provider connectivity...")?;
        }
        DoctorCommand::Config => {
            output.info("Validating configuration...")?;
        }
        DoctorCommand::Database => {
            output.info("Checking database connectivity...")?;
        }
    }

    Ok(())
}
