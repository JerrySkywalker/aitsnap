// SPDX-License-Identifier: Apache-2.0

use aitsnap_project_core::legacy::{Input, InputKind, import_new, inspect, render_legacy_scene};
use std::{env, ffi::OsStr, path::PathBuf, process::ExitCode};

const USAGE: &str = "\
aitsnap-legacy-import --workspace-dir <new-path> --batch <batch.json> [--settings <settings-v1.json>] [--scene <template.json>] [--context <source.json>] [--report-history <job.json>]
aitsnap-legacy-import --inspect <existing-workspace-path>
aitsnap-legacy-import --render <workspace> <legacy-batch-id> <scene-id> <new-output.png>

Repeat file flags to import multiple explicitly selected records. The source files are read only. Workspaces must use a fixed local Windows drive.";

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let command = args.next();
    match command.as_deref().and_then(OsStr::to_str) {
        Some("--help") | None
            if command.is_none() || command.as_deref() == Some(OsStr::new("--help")) =>
        {
            println!("{USAGE}");
            Ok(())
        }
        Some("--inspect") => {
            let workspace = args
                .next()
                .map(PathBuf::from)
                .ok_or("expected a workspace path")?;
            if args.next().is_some() {
                return Err("inspect accepts one workspace path".into());
            }
            let bytes = inspect(&workspace)?;
            println!("{}", std::str::from_utf8(&bytes)?);
            Ok(())
        }
        Some("--render") => {
            let workspace = args
                .next()
                .map(PathBuf::from)
                .ok_or("expected a workspace path")?;
            let batch = args
                .next()
                .and_then(|item| item.into_string().ok())
                .ok_or("expected a batch ID")?;
            let scene = args
                .next()
                .and_then(|item| item.into_string().ok())
                .ok_or("expected a scene ID")?;
            let destination = args
                .next()
                .map(PathBuf::from)
                .ok_or("expected a new PNG path")?;
            if args.next().is_some() {
                return Err("--render expects exactly four arguments".into());
            }
            let rendered = render_legacy_scene(&workspace, &batch, &scene, &destination)?;
            println!("{}", serde_json::to_string_pretty(&rendered)?);
            Ok(())
        }
        Some("--workspace-dir") => {
            let output = args
                .next()
                .map(PathBuf::from)
                .ok_or("expected a new workspace path")?;
            let mut inputs = Vec::new();
            while let Some(flag) = args.next() {
                let kind = match flag.to_str() {
                    Some("--settings") => InputKind::Settings,
                    Some("--scene") => InputKind::Scene,
                    Some("--batch") => InputKind::Batch,
                    Some("--context") => InputKind::Context,
                    Some("--report-history") => InputKind::ReportHistory,
                    _ => return Err("unknown legacy input flag; use --help".into()),
                };
                let path = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or("expected a legacy file path after the input flag")?;
                inputs.push(Input { kind, path });
            }
            let receipt = import_new(&inputs, &output)?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
            Ok(())
        }
        _ => Err("expected --workspace-dir or --inspect; use --help".into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("AITSnap legacy import: {error}");
            ExitCode::FAILURE
        }
    }
}
