use crate::output::{Format, Output};
use clap::Subcommand;
use exollmapi_core::{Config, Error};

#[derive(Subcommand, Debug)]
pub enum GenerateCommand {
    #[command(about = "Generate OpenAPI schema")]
    Openapi {
        #[arg(short, long)]
        output: Option<String>,
    },

    #[command(about = "Generate TypeScript types")]
    Typescript {
        #[arg(short, long)]
        output: Option<String>,
    },

    #[command(about = "Generate Python client")]
    Python {
        #[arg(short, long)]
        output: Option<String>,
    },

    #[command(about = "Generate shell completions")]
    Completions {
        #[arg(short, long)]
        shell: String,

        #[arg(short, long)]
        output: Option<String>,
    },
}

pub async fn execute(
    command: GenerateCommand,
    _config: &Config,
    format: Format,
) -> Result<(), Error> {
    let output = Output::new(format);

    match command {
        GenerateCommand::Openapi { output: path } => {
            output.info(&format!("Generating OpenAPI schema to: {:?}", path))?;
        }
        GenerateCommand::Typescript { output: path } => {
            output.info(&format!("Generating TypeScript types to: {:?}", path))?;
        }
        GenerateCommand::Python { output: path } => {
            output.info(&format!("Generating Python client to: {:?}", path))?;
        }
        GenerateCommand::Completions {
            shell,
            output: path,
        } => {
            output.info(&format!("Generating {} completions to: {:?}", shell, path))?;
        }
    }

    Ok(())
}
