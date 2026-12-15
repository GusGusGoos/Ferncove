use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use ferncove_relay::client::{
    default_agent_id, join_and_save, load_credentials, normalize_relay_url, publish_once,
    random_client_nonce, Observer, ObserverConfig, OnceOutcome,
};
use ferncove_relay::http::{RelayServer, ServerConfig};
use ferncove_relay::protocol::{DEFAULT_WAIT_MS, MAX_WAIT_MS};
use ferncove_relay::server::AppState;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    name = "ferncove-relay",
    version,
    about = "Observation-only remote relay for Ferncove Luanti players"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the relay HTTP/TLS server.
    Serve(ServeArgs),
    /// Manage observation streams (tokens are printed only by `create`).
    Stream {
        /// Directory holding the relay state.json (default: ./relay-state).
        #[arg(long, global = true)]
        state_dir: Option<PathBuf>,
        #[command(subcommand)]
        command: StreamCommand,
    },
    /// Exchange a one-time join token for a subscribe credential file.
    Join(JoinArgs),
    /// Long-poll a stream and mirror validated state to state.json.
    Observe(ObserveArgs),
    /// Dev helper (intended for loopback testing): publish one raw state JSON snapshot.
    Publish(PublishArgs),
}

#[derive(Args, Debug)]
struct ServeArgs {
    /// Listen address, e.g. 127.0.0.1:8787.
    #[arg(long)]
    bind: String,
    /// Directory for persistent hashed auth/session metadata (default: ./relay-state).
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// TLS certificate chain PEM (required for non-loopback binds).
    #[arg(long)]
    cert: Option<PathBuf>,
    /// TLS private key PEM (PKCS#8, PKCS#1 or SEC1).
    #[arg(long)]
    key: Option<PathBuf>,
    /// Explicitly allow plaintext HTTP (even on non-loopback binds); conflicts with --cert/--key.
    #[arg(long)]
    loopback_http: bool,
}

#[derive(Subcommand, Debug)]
enum StreamCommand {
    /// Create a stream and print its one-time tokens as JSON.
    Create {
        #[arg(long)]
        label: String,
        #[arg(long)]
        player: String,
    },
    /// List streams (metadata only; never tokens or hashes).
    List,
    /// Revoke a stream and all of its credentials.
    Revoke {
        #[arg(long)]
        stream_id: String,
    },
}

#[derive(Args, Debug)]
struct JoinArgs {
    /// Relay base URL, e.g. https://relay.example:8787 (http only for loopback).
    #[arg(long)]
    relay: String,
    #[arg(long)]
    stream_id: String,
    /// File containing the one-time join token (never passed on argv).
    #[arg(long)]
    token_file: PathBuf,
    /// Output credential file (contains the subscribe token; do not log it).
    #[arg(long)]
    cred_out: PathBuf,
    #[arg(long, default_value = "ferncove-observer")]
    agent_id: String,
    #[arg(long)]
    client_nonce: Option<String>,
}

#[derive(Args, Debug)]
struct ObserveArgs {
    #[arg(long)]
    relay: String,
    #[arg(long)]
    stream_id: String,
    /// Credential JSON produced by `join`.
    #[arg(long)]
    cred: PathBuf,
    /// Output mirror path, typically <run>/state.json.
    #[arg(long)]
    state_out: PathBuf,
    /// Long-poll wait in milliseconds (1..=20000 for continuous mode; 0 allowed with --once).
    #[arg(long, default_value_t = DEFAULT_WAIT_MS)]
    wait_ms: u64,
    /// Write the minimal disconnected state after this many ms without a valid observation (> 0).
    #[arg(long, default_value_t = 10_000)]
    stale_ms: u64,
    /// Poll once, write state.json and exit (0 = valid snapshot mirrored, 1 = disconnected written).
    #[arg(long)]
    once: bool,
}

#[derive(Args, Debug)]
struct PublishArgs {
    #[arg(long)]
    relay: String,
    #[arg(long)]
    stream_id: String,
    #[arg(long)]
    session_id: String,
    #[arg(long)]
    first_seq: u64,
    #[arg(long)]
    publish_token_file: PathBuf,
    #[arg(long)]
    state_file: PathBuf,
}

fn default_state_dir() -> PathBuf {
    PathBuf::from("relay-state")
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve(args) => cmd_serve(args),
        Command::Stream { state_dir, command } => {
            let dir = state_dir.unwrap_or_else(default_state_dir);
            let app = AppState::open(Some(dir))?;
            match command {
                StreamCommand::Create { label, player } => {
                    let bundle = app
                        .create_stream(&label, &player)
                        .map_err(|e| anyhow!("create stream failed: {e}"))?;
                    println!("{}", serde_json::to_string_pretty(&bundle)?);
                    eprintln!(
                        "stream created: save publish_token and join_token now; only hashes are stored"
                    );
                    Ok(())
                }
                StreamCommand::List => {
                    let list = app
                        .list_streams()
                        .map_err(|e| anyhow!("list streams failed: {e}"))?;
                    println!("{}", serde_json::to_string_pretty(&list)?);
                    Ok(())
                }
                StreamCommand::Revoke { stream_id } => {
                    let ok = app
                        .revoke_stream(&stream_id)
                        .map_err(|e| anyhow!("revoke failed: {e}"))?;
                    if !ok {
                        bail!("stream not found");
                    }
                    println!(
                        "{}",
                        serde_json::json!({"ok": true, "stream_id": stream_id, "revoked": true})
                    );
                    Ok(())
                }
            }
        }
        Command::Join(args) => {
            let token = read_secret_file(&args.token_file, "join token")?;
            let nonce = match args.client_nonce {
                Some(n) => n,
                None => random_client_nonce()?,
            };
            let agent_id = if args.agent_id.is_empty() {
                default_agent_id()
            } else {
                args.agent_id
            };
            let creds = join_and_save(
                &args.relay,
                &args.stream_id,
                &token,
                &agent_id,
                &nonce,
                &args.cred_out,
            )?;
            println!(
                "joined stream {}; credentials written to {}",
                creds.stream_id,
                args.cred_out.display()
            );
            Ok(())
        }
        Command::Observe(args) => cmd_observe(args),
        Command::Publish(args) => {
            let token = read_secret_file(&args.publish_token_file, "publish token")?;
            let state_path = args
                .state_file
                .to_str()
                .ok_or_else(|| anyhow!("state file path must be UTF-8"))?;
            let ack = publish_once(
                &args.relay,
                &args.stream_id,
                &token,
                &args.session_id,
                args.first_seq,
                state_path,
            )?;
            println!("{}", serde_json::to_string(&ack)?);
            Ok(())
        }
    }
}

fn read_secret_file(path: &std::path::Path, what: &str) -> Result<String> {
    let raw = fs::read_to_string(path).with_context(|| format!("read {what} file {}", path.display()))?;
    let token = raw.trim();
    if token.is_empty() || token.len() > 256 {
        bail!("{what} file is empty or malformed");
    }
    Ok(token.to_string())
}

fn cmd_serve(args: ServeArgs) -> Result<()> {
    let dir = args.state_dir.unwrap_or_else(default_state_dir);
    let cfg = ServerConfig {
        bind: args.bind,
        state_dir: Some(dir.clone()),
        cert: args.cert,
        key: args.key,
        loopback_http: args.loopback_http,
        log: None,
    };
    let server = RelayServer::start(cfg)?;
    let addr = server.addr();
    let scheme = server.scheme();
    println!(
        "ferncove-relay listening on {scheme}://{addr} state_dir={}",
        dir.display()
    );
    // The accept loop runs on its own thread; keep the process alive.
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

fn cmd_observe(args: ObserveArgs) -> Result<()> {
    if args.wait_ms > MAX_WAIT_MS {
        bail!("--wait-ms must be <= {MAX_WAIT_MS}");
    }
    if args.stale_ms == 0 {
        bail!("--stale-ms must be > 0");
    }
    if !args.once && args.wait_ms == 0 {
        bail!("--wait-ms must be > 0 unless --once is used");
    }
    let _ = normalize_relay_url(&args.relay)?;
    let creds = load_credentials(&args.cred, &args.stream_id)?;
    let cfg = ObserverConfig {
        relay: args.relay,
        stream_id: args.stream_id,
        subscribe_token: creds.subscribe_token,
        state_out: args.state_out,
        wait_ms: args.wait_ms,
        stale_ms: args.stale_ms,
        once: args.once,
    };
    let mut observer = Observer::new(cfg)?;
    if args.once {
        match observer.run_once()? {
            OnceOutcome::Mirrored => {
                println!("mirrored");
                Ok(())
            }
            OnceOutcome::Disconnected(reason) => {
                eprintln!("disconnected: {reason}");
                std::process::exit(1);
            }
        }
    } else {
        let stop = AtomicBool::new(false);
        observer.run(&stop)?;
        Ok(())
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
