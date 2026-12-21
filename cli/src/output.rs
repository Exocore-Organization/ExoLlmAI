use colored::*;
use exollmapi_core::Error;
use serde::Serialize;
use std::io;
use tabled::{Table, Tabled};

#[derive(Debug, Clone, Copy)]
pub enum Format {
    Json,
    Table,
    Csv,
}

pub struct Output {
    format: Format,
}

impl Output {
    pub fn new(format: Format) -> Self {
        Self { format }
    }

    pub fn info(&self, message: &str) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{:?}", message);
            }
            Format::Table | Format::Csv => {
                println!("{}", message.blue());
            }
        }
        Ok(())
    }

    pub fn success(&self, message: &str) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{:?}", message);
            }
            Format::Table | Format::Csv => {
                println!("{}", message.green());
            }
        }
        Ok(())
    }

    pub fn error(&self, message: &str) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{:?}", message);
            }
            Format::Table | Format::Csv => {
                eprintln!("{}", message.red());
            }
        }
        Ok(())
    }

    pub fn warn(&self, message: &str) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{:?}", message);
            }
            Format::Table | Format::Csv => {
                println!("{}", message.yellow());
            }
        }
        Ok(())
    }

    pub fn print_table<T: Tabled + Serialize>(&self, items: &[T]) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{}", serde_json::to_string_pretty(items)?);
            }
            Format::Table => {
                let table = Table::new(items).to_string();
                println!("{}", table);
            }
            Format::Csv => {
                self.print_csv(items)?;
            }
        }
        Ok(())
    }

    fn print_csv<T: Tabled + Serialize>(&self, items: &[T]) -> Result<(), Error> {
        let mut wtr = csv::Writer::from_writer(io::stdout());
        for item in items {
            wtr.serialize(item)
                .map_err(|e| Error::Internal(format!("CSV serialization error: {}", e)))?;
        }
        wtr.flush().map_err(|e| Error::Io(e))?;
        Ok(())
    }

    pub fn print_object<T: Serialize>(&self, item: &T) -> Result<(), Error> {
        match self.format {
            Format::Json => {
                println!("{}", serde_json::to_string_pretty(item)?);
            }
            Format::Table | Format::Csv => {
                println!("{}", serde_json::to_string_pretty(item)?);
            }
        }
        Ok(())
    }
}
