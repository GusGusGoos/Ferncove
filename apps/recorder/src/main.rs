use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};

use ferncove_recorder::app::App;
use ferncove_recorder::headless::{self, SmokeOptions};
use ferncove_recorder::paths::BundlePaths;

const HELP: &str = "\
Ferncove Recorder - local-first human gameplay recorder for Luanti / Mineclonia

USAGE:
  ferncove-recorder.exe [OPTIONS]                  Open the desktop app
  ferncove-recorder.exe smoke [OPTIONS]            Run one automated end-to-end take (no window)
  ferncove-recorder.exe verify [--bundle DIR]      Verify bundled files and print VERSION.json
  ferncove-recorder.exe --version | --help

OPTIONS:
  --bundle DIR         Bundle root that contains luanti\\, tools\\ and VERSION.json
                       (default: the folder containing this executable)
  --data-dir DIR       Where worlds, sessions and logs are stored
                       (default: %LOCALAPPDATA%\\Ferncove\\Recorder)
  --skip-verify        Skip file hash checks (development only)
  --seconds N          smoke: how long to record before stopping (default 6)
  --export-dir DIR     smoke: where to write the exported bundle
";

struct Args {
    command: Option<String>,
    bundle: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    skip_verify: bool,
    seconds: f64,
    export_dir: Option<PathBuf>,
}

fn parse_args() -> Result<Args> {
    let mut out = Args {
        command: None,
        bundle: None,
        data_dir: None,
        skip_verify: false,
        seconds: 6.0,
        export_dir: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let mut value = |name: &str| -> Result<String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            it.next()
                .with_context(|| format!("{name} needs a value"))
        };
        match key.as_str() {
            "--help" | "-h" => {
                out.command = Some("help".into());
            }
            "--version" | "-V" => {
                out.command = Some("version".into());
            }
            "--bundle" => out.bundle = Some(PathBuf::from(value("--bundle")?)),
            "--data-dir" => out.data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--skip-verify" => out.skip_verify = true,
            "--seconds" => {
                let v = value("--seconds")?;
                let seconds = v.parse::<f64>().context("--seconds must be a number")?;
                if !seconds.is_finite() || seconds < 0.0 {
                    anyhow::bail!("--seconds must be a finite, non-negative number");
                }
                out.seconds = seconds;
            }
            "--export-dir" => out.export_dir = Some(PathBuf::from(value("--export-dir")?)),
            "smoke" | "verify" | "help" | "version" if out.command.is_none() && inline.is_none() => {
                out.command = Some(key);
            }
            other => {
                anyhow::bail!("unknown argument {other:?}. Run with --help for usage.");
            }
        }
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Ferncove Recorder: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    match args.command.as_deref() {
        Some("help") => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("version") => {
            println!("Ferncove Recorder {}", ferncove_recorder::APP_VERSION);
            ExitCode::SUCCESS
        }
        Some("verify") => match run_verify(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Ferncove Recorder: {e:#}");
                ExitCode::FAILURE
            }
        },
        Some("smoke") => match run_smoke(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Ferncove Recorder smoke failed: {e:#}");
                ExitCode::FAILURE
            }
        },
        Some(other) => {
            eprintln!("Ferncove Recorder: unknown command {other}");
            ExitCode::FAILURE
        }
        None => match run_gui(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                show_gui_error(&format!("{e:#}"));
                ExitCode::FAILURE
            }
        },
    }
}

fn run_verify(args: Args) -> Result<()> {
    let bundle = BundlePaths::resolve(args.bundle)?;
    let version = bundle.verify(true)?;
    println!("{}", serde_json::to_string_pretty(&version)?);
    Ok(())
}

fn run_smoke(args: Args) -> Result<()> {
    let data = match args.data_dir {
        Some(d) => d,
        None => default_data_dir().context("resolve default data directory")?,
    };
    let value = headless::smoke(SmokeOptions {
        bundle: args.bundle,
        data,
        seconds: args.seconds.max(0.5),
        skip_verify: args.skip_verify,
        export_dir: args.export_dir,
    })?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        anyhow::bail!("the smoke take was saved but did not pass validation")
    }
}

fn default_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Ferncove").join("Recorder"))
}

fn run_gui(args: Args) -> Result<()> {
    let app = App::new(args.bundle, args.data_dir, args.skip_verify)
        .context("start Ferncove Recorder")?;
    // The binary is built as a console application so `smoke` and `verify` can
    // print to a terminal. Release the console now that the window is about to
    // be created, so a desktop launch does not leave a black console behind.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::FreeConsole();
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Ferncove Recorder")
            .with_inner_size([900.0, 600.0])
            .with_min_inner_size([820.0, 560.0])
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Ferncove Recorder",
        options,
        Box::new(move |cc| {
            ferncove_recorder::ui::install_fonts(&cc.egui_ctx);
            ferncove_recorder::ui::install_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

fn show_gui_error(text: &str) {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::FreeConsole();
    }
    eprintln!("Ferncove Recorder: {text}");
    let _ = rfd::MessageDialog::new()
        .set_title("Ferncove Recorder")
        .set_description(text)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

/// Draw a 32x32 application icon: pine rounded square with a cream sprout.
fn app_icon() -> eframe::egui::IconData {
    let n = 32usize;
    let mut rgba = vec![0u8; n * n * 4];
    let pine = [0x23u8, 0x5C, 0x43, 0xFF];
    let cream = [0xF8u8, 0xF2, 0xE2, 0xFF];
    let leaf = [0x58u8, 0xA3, 0x7B, 0xFF];
    let radius = 7.0_f32;
    for y in 0..n {
        for x in 0..n {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // rounded rectangle coverage
            let dx = (fx - 16.0).abs() - (16.0 - radius);
            let dy = (fy - 16.0).abs() - (16.0 - radius);
            let dist = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
            if dist > 0.0 {
                continue;
            }
            let mut px = pine;
            // stem
            if (15.0..17.0).contains(&fx) && (14.0..24.0).contains(&fy) {
                px = cream;
            }
            // left leaf
            let dl = ((fx - 11.5) / 5.0).powi(2) + ((fy - 13.5) / 3.2).powi(2);
            if dl <= 1.0 {
                px = leaf;
            }
            // right leaf
            let dr = ((fx - 21.0) / 5.4).powi(2) + ((fy - 11.0) / 3.4).powi(2);
            if dr <= 1.0 {
                px = cream;
            }
            let i = (y * n + x) * 4;
            rgba[i..i + 4].copy_from_slice(&px);
        }
    }
    eframe::egui::IconData {
        rgba,
        width: n as u32,
        height: n as u32,
    }
}
