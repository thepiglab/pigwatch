mod server;
mod store;

use std::{net::Ipv4Addr, path::PathBuf};

use clap::{Parser, Subcommand};
use pigwatch::{Client, DEFAULT_SERVER, Status, Update};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the dashboard and update API on loopback.
    Serve {
        #[arg(long, default_value_t = 4100)]
        port: u16,
        #[arg(long, env = "PIGWATCH_DB", default_value = "pigwatch.sqlite3")]
        db: PathBuf,
    },
    /// Send an update from an agent or subagent.
    Report {
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER)]
        server: String,
        #[arg(long)]
        run: String,
        #[arg(long)]
        run_name: Option<String>,
        #[arg(long)]
        agent: String,
        #[arg(long)]
        agent_name: Option<String>,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long, value_name = "queued|running|completed|failed")]
        status: Status,
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
        progress: Option<u8>,
        #[arg(long)]
        message: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Serve { port, db } => {
            let app = server::router(store::Store::open(&db)?);
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
            println!("Pigwatch is listening at http://{}", listener.local_addr()?);
            axum::serve(listener, app).await?;
        }
        Command::Report {
            server,
            run,
            run_name,
            agent,
            agent_name,
            parent,
            status,
            progress,
            message,
        } => {
            let update = Update {
                run_id: run,
                run_name,
                agent_id: agent,
                agent_name,
                parent_agent_id: parent,
                status,
                progress,
                message,
            };
            let recorded = Client::new(&server)?.report(&update).await?;
            println!(
                "Recorded update #{} for {}/{}",
                recorded.id, recorded.run_id, recorded.agent_id
            );
        }
    }
    Ok(())
}
