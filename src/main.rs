use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use clap::Parser;
use pdf_structure_rs::cli::{self, Cli};
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn,pdf_structure_rs=info";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .with_writer(io::stderr)
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let mut stdout = BufWriter::new(io::stdout().lock());
    match cli::run(cli, &mut stdout).and_then(|code| {
        stdout.flush()?;
        Ok(code)
    }) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use tracing::{Level, event_enabled};

    use super::{DEFAULT_LOG_FILTER, EnvFilter};

    #[test]
    fn default_log_filter_keeps_application_info_and_dependency_warnings() {
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::new(DEFAULT_LOG_FILTER))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            assert!(event_enabled!(target: "pdf_structure_rs::models", Level::INFO));
            assert!(!event_enabled!(target: "ort", Level::INFO));
            assert!(event_enabled!(target: "ort", Level::WARN));
            assert!(event_enabled!(target: "ort", Level::ERROR));
        });
    }

    #[test]
    fn explicit_log_directives_enable_ort_info() -> anyhow::Result<()> {
        for directives in ["info", "ort=info"] {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(EnvFilter::try_new(directives)?)
                .finish();
            tracing::subscriber::with_default(subscriber, || {
                assert!(
                    event_enabled!(target: "ort", Level::INFO),
                    "{directives} should enable ort INFO"
                );
            });
        }
        Ok(())
    }
}
