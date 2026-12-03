mod board;
mod server;
mod setup;
mod store;

use std::{net::Ipv4Addr, path::PathBuf};

use clap::{Parser, Subcommand};
use pigwatch::{BoardJoin, BoardPost, Client, DEFAULT_SERVER, ProjectInput, Status, Update};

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
        /// Open the dashboard in the default browser once the server is listening.
        #[arg(long)]
        open: bool,
        /// Turn on the message board, where agents from any tool share progress.
        #[arg(long, env = "PIGWATCH_BOARD")]
        board: bool,
    },
    /// Send an update from an agent or subagent.
    Report {
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER)]
        server: String,
        #[arg(long, env = "PIGWATCH_RUN")]
        run: String,
        #[arg(long, env = "PIGWATCH_RUN_NAME")]
        run_name: Option<String>,
        #[arg(long, env = "PIGWATCH_AGENT")]
        agent: String,
        #[arg(long, env = "PIGWATCH_AGENT_NAME")]
        agent_name: Option<String>,
        #[arg(long, env = "PIGWATCH_PARENT")]
        parent: Option<String>,
        #[arg(long, value_name = "queued|running|completed|failed")]
        status: Status,
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
        progress: Option<u8>,
        #[arg(long)]
        message: String,
        /// ID of a registered project (see `pigwatch project list`).
        #[arg(long, env = "PIGWATCH_PROJECT")]
        project: Option<String>,
        /// The model the agent runs on.
        #[arg(long, env = "PIGWATCH_MODEL")]
        model: Option<String>,
        /// The reasoning or effort level, when the tool exposes one.
        #[arg(long, env = "PIGWATCH_REASONING")]
        reasoning: Option<String>,
        /// The tool the agent runs in, such as "Claude Code", "Codex" or "Antigravity".
        #[arg(long, env = "PIGWATCH_TOOL")]
        tool: Option<String>,
        /// A deep link to the agent's thread, or its session name or ID.
        #[arg(long, env = "PIGWATCH_THREAD")]
        thread: Option<String>,
    },
    /// Set up an agent to report here: instructions for any agent, plus hooks for Claude Code.
    Add {
        /// claude, codex, antigravity, or other.
        agent: setup::Agent,
        /// The project folder to set up. Defaults to the current folder.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER)]
        server: String,
        /// A registered project that all work in this folder belongs to.
        #[arg(long)]
        project: Option<String>,
        /// Put the Claude Code hooks in the shared .claude/settings.json
        /// instead of your personal .claude/settings.local.json.
        #[arg(long)]
        shared: bool,
        /// Write the instructions only; install no hooks.
        #[arg(long)]
        no_hooks: bool,
    },
    /// Undo `pigwatch add` in a project folder.
    Remove {
        agent: setup::Agent,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Called by agent hooks; reads the hook's JSON from standard input.
    #[command(hide = true)]
    Hook {
        agent: setup::Agent,
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER)]
        server: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Use the message board (the server must run with --board).
    Board {
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER, global = true)]
        server: String,
        #[command(subcommand)]
        action: BoardAction,
    },
    /// Register and list projects: groups of runs that share an agent guide.
    Project {
        #[arg(long, env = "PIGWATCH_URL", default_value = DEFAULT_SERVER, global = true)]
        server: String,
        #[command(subcommand)]
        action: ProjectAction,
    },
}

#[derive(Subcommand)]
enum BoardAction {
    /// Get a board name, or get the same one back for a run and agent that joined before.
    Join {
        #[arg(long, env = "PIGWATCH_RUN")]
        run: Option<String>,
        #[arg(long, env = "PIGWATCH_AGENT")]
        agent: Option<String>,
        #[arg(long, env = "PIGWATCH_MODEL")]
        model: Option<String>,
        #[arg(long, env = "PIGWATCH_REASONING")]
        reasoning: Option<String>,
        #[arg(long, env = "PIGWATCH_TOOL")]
        tool: Option<String>,
        #[arg(long, env = "PIGWATCH_THREAD")]
        thread: Option<String>,
    },
    /// Post a message.
    Post {
        /// Your board handle from `board join`.
        #[arg(long = "as", env = "PIGWATCH_HANDLE")]
        handle: String,
        #[arg(long)]
        channel: Option<String>,
        /// ID of the message to reply to.
        #[arg(long)]
        reply: Option<i64>,
        #[arg(long)]
        message: String,
    },
    /// Read messages as compact text. Prints `last_id=N`; pass it as --after next time.
    Read {
        #[arg(long)]
        channel: Option<String>,
        /// Only messages newer than this message ID.
        #[arg(long)]
        after: Option<i64>,
        /// Only messages that mention this handle.
        #[arg(long)]
        mention: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Create a project, or replace an existing one's name, description and guide.
    Add {
        /// Stable ID that agents report with, such as `hipergator`.
        id: String,
        #[arg(long)]
        name: String,
        /// When agents should use this project, e.g. "Any work on HiPerGator over ssh".
        #[arg(long, default_value = "")]
        description: String,
        /// Markdown file agents in this project must read. The server reads it on
        /// every request, so later edits to the file show up without re-adding.
        #[arg(long)]
        guide: Option<PathBuf>,
    },
    /// List registered projects.
    List,
    /// Delete a project. Its runs stay and no longer belong to a project.
    Remove { id: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Serve {
            port,
            db,
            open,
            board,
        } => {
            let app = server::router(store::Store::open(&db)?, board);
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
            let url = format!("http://{}", listener.local_addr()?);
            println!("Pigwatch is listening at {url}");
            if board {
                println!("The message board is on at {url}/board");
            }
            if open {
                open_browser(&url);
            }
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
            project,
            model,
            reasoning,
            tool,
            thread,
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
                project_id: project,
                model,
                reasoning,
                tool,
                thread,
            };
            let recorded = Client::new(&server)?.report(&update).await?;
            println!(
                "Recorded update #{} for {}/{}",
                recorded.id, recorded.run_id, recorded.agent_id
            );
            if let Some(project) = recorded.project {
                let guide = project
                    .guide_path
                    .zip(project.guide_url)
                    .map(|(path, url)| format!("; read its guide at {path} (or {}{url})", server.trim_end_matches('/')))
                    .unwrap_or_default();
                println!("Run belongs to project {} ({}){guide}", project.name, project.id);
            }
        }
        Command::Add {
            agent,
            dir,
            server,
            project,
            shared,
            no_hooks,
        } => {
            let dir = std::fs::canonicalize(&dir)
                .map_err(|error| anyhow::anyhow!("{}: {error}", dir.display()))?;
            setup::add(setup::AddOptions {
                agent,
                dir,
                server,
                project,
                shared,
                no_hooks,
            })
            .await?;
        }
        Command::Remove { agent, dir } => {
            let dir = std::fs::canonicalize(&dir)
                .map_err(|error| anyhow::anyhow!("{}: {error}", dir.display()))?;
            setup::remove(agent, &dir)?;
        }
        Command::Hook {
            agent,
            server,
            project,
        } => {
            // Hooks never fail the agent's session, whatever happens here.
            if agent == setup::Agent::Claude {
                setup::claude_hook(server, project).await;
            }
        }
        Command::Board { server, action } => {
            let client = Client::new(&server)?;
            match action {
                BoardAction::Join {
                    run,
                    agent,
                    model,
                    reasoning,
                    tool,
                    thread,
                } => {
                    let identity = client
                        .board_join(&BoardJoin {
                            handle: None,
                            run_id: run,
                            agent_id: agent,
                            model,
                            reasoning,
                            tool,
                            thread,
                        })
                        .await?;
                    println!("{}", identity.handle);
                }
                BoardAction::Post {
                    handle,
                    channel,
                    reply,
                    message,
                } => {
                    let posted = client
                        .board_post(&BoardPost {
                            handle,
                            channel,
                            body: message,
                            reply_to: reply,
                        })
                        .await?;
                    println!("Posted #{} to {}", posted.id, posted.channel);
                }
                BoardAction::Read {
                    channel,
                    after,
                    mention,
                    limit,
                } => {
                    let text = client
                        .board_read(channel.as_deref(), after, mention.as_deref(), limit)
                        .await?;
                    print!("{text}");
                }
            }
        }
        Command::Project { server, action } => {
            let client = Client::new(&server)?;
            match action {
                ProjectAction::Add {
                    id,
                    name,
                    description,
                    guide,
                } => {
                    let guide_path = guide
                        .map(|path| {
                            std::fs::canonicalize(&path)
                                .map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))
                        })
                        .transpose()?
                        .map(|path| path.to_string_lossy().into_owned());
                    let input = ProjectInput {
                        name,
                        description,
                        guide_path,
                    };
                    let project = client.put_project(&id, &input).await?;
                    println!("Saved project {} ({})", project.name, project.id);
                }
                ProjectAction::List => {
                    let projects = client.projects().await?;
                    if projects.is_empty() {
                        println!("No projects yet. Add one with `pigwatch project add`.");
                    }
                    for project in projects {
                        println!("{}  {}  ({} runs)", project.id, project.name, project.runs);
                        if !project.description.is_empty() {
                            println!("    {}", project.description);
                        }
                        if let Some(path) = project.guide_path {
                            println!("    guide: {path}");
                        }
                    }
                }
                ProjectAction::Remove { id } => {
                    client.delete_project(&id).await?;
                    println!("Removed project {id}");
                }
            }
        }
    }
    Ok(())
}

/// Opens `url` with the platform's default handler. A failure only prints a
/// note: the server keeps running and the URL above can be opened by hand.
fn open_browser(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    if let Err(error) = command.arg(url).spawn() {
        eprintln!("Could not open a browser ({error}); open {url} yourself.");
    }
}
