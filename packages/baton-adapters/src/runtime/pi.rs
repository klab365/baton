use super::ConfiguredRuntime;
use crate::process::ProcessGroup;
use baton_core::{
    domain::{
        pipeline::{ModelUsage, RunTraceEntry},
        project::{Agent, Outcome},
        runtime::RuntimeModel,
    },
    ports::runtime::{
        AgentDecision, RuntimeObservation, TurnReport, TurnRequest, TurnResult, TurnSession,
        report_outcome_description,
    },
};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

pub(super) async fn list_models(directory: &Path) -> Result<Vec<RuntimeModel>, String> {
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new("pi")
            .current_dir(directory)
            .arg("--list-models")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "Pi model discovery timed out")?
    .map_err(|_| "Could not start Pi CLI; check that pi is on the Baton server's PATH")?;
    if !output.status.success() {
        return Err(
            "Pi CLI could not list models; check pi --list-models on the Baton server".into(),
        );
    }
    parse_model_list(std::str::from_utf8(&output.stdout).map_err(|_| "Invalid Pi model list")?)
}

fn parse_model_list(output: &str) -> Result<Vec<RuntimeModel>, String> {
    let mut lines = output.lines().filter(|line| !line.trim().is_empty());
    let Some(header) = lines.next() else {
        return Ok(Vec::new());
    };
    if header.trim() == "No models available" {
        return Ok(Vec::new());
    }
    if !header.split_whitespace().take(2).eq(["provider", "model"]) {
        return Err(
            "Unrecognized Pi model list; check pi --list-models on the Baton server".into(),
        );
    }
    lines
        .map(|line| {
            let mut fields = line.split_whitespace();
            match (fields.next(), fields.next()) {
                (Some(provider), Some(model)) if !provider.contains('/') => Ok(RuntimeModel {
                    provider: provider.into(),
                    model: model.into(),
                }),
                _ => Err("Invalid Pi model list row".into()),
            }
        })
        .collect()
}

#[test]
fn parses_pi_model_catalog_with_provider_and_full_model_id() {
    let models = parse_model_list(
        "provider  model  context  max-out  thinking  images\nopenrouter  org/model  1M  16K  yes  yes\n",
    )
    .unwrap();
    assert_eq!(
        models,
        [RuntimeModel {
            provider: "openrouter".into(),
            model: "org/model".into()
        }]
    );
    assert!(parse_model_list("unexpected output").is_err());
    assert!(parse_model_list("").unwrap().is_empty());
}

fn spawn_with_retry<T>(
    mut spawn: impl FnMut() -> std::io::Result<T>,
    cancelled: &dyn Fn() -> bool,
    mut on_retry: impl FnMut(u32) -> Result<(), String>,
) -> Result<T, String> {
    for retry in 0..=2 {
        if cancelled() {
            return Err("Agent execution cancelled".into());
        }
        match spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && retry < 2 => {
                on_retry(retry + 1)?;
                for _ in 0..(10 << retry) {
                    if cancelled() {
                        return Err("Agent execution cancelled".into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err("Pi CLI could not start after 2 retries; system resources are temporarily unavailable".into());
            }
            Err(_) => {
                return Err(
                    "Failed to start Pi CLI; check its installation and configuration".into(),
                );
            }
        }
    }
    unreachable!()
}

#[cfg(test)]
mod retry_tests {
    use super::spawn_with_retry;
    use std::io::{Error, ErrorKind};

    #[test]
    fn retries_only_transient_spawn_failures() {
        let mut attempts = 0;
        let mut retries = vec![];
        let result = spawn_with_retry(
            || {
                attempts += 1;
                if attempts < 3 {
                    Err(Error::from(ErrorKind::WouldBlock))
                } else {
                    Ok(42)
                }
            },
            &|| false,
            |retry| {
                retries.push(retry);
                Ok(())
            },
        );
        assert_eq!(result.unwrap(), 42);
        assert_eq!(retries, [1, 2]);
        let mut attempts = 0;
        let error = spawn_with_retry::<()>(
            || {
                attempts += 1;
                Err(Error::from(ErrorKind::WouldBlock))
            },
            &|| false,
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(attempts, 3);
        assert!(error.contains("2 retries"));
        attempts = 0;
        let _ = spawn_with_retry::<()>(
            || {
                attempts += 1;
                Err(Error::from(ErrorKind::PermissionDenied))
            },
            &|| false,
            |_| Ok(()),
        );
        assert_eq!(attempts, 1);
    }

    #[test]
    fn provider_classification_ignores_old_and_sensitive_messages() {
        use super::{ProviderFailure, provider_failure};
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test_id.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(
            file,
            "{{\"type\":\"session\",\"id\":\"id\",\"cwd\":\"{}\"}}",
            root.path().display()
        )
        .unwrap();
        writeln!(
            file,
            "{{\"type\":\"message\",\"message\":{{\"role\":\"user\"}}}}"
        )
        .unwrap();
        writeln!(file, "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"stopReason\":\"error\",\"errorMessage\":\"rate_limit private prompt\"}}}}").unwrap();
        let previous_len = file.metadata().unwrap().len();
        assert_eq!(
            provider_failure(root.path(), root.path(), 0),
            Some(ProviderFailure::Transient)
        );
        assert_eq!(
            provider_failure(root.path(), root.path(), previous_len),
            None
        );
        writeln!(file, "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"stopReason\":\"error\",\"errorMessage\":\"content_policy private prompt\"}}}}").unwrap();
        assert_eq!(
            provider_failure(root.path(), root.path(), previous_len),
            Some(ProviderFailure::Policy)
        );
    }

    #[test]
    fn session_usage_counts_only_the_current_turn_and_hides_unknown_prices() {
        use super::session_usage;
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        assert_eq!(session_usage(root.path(), 0), None);
        let mut file = std::fs::File::create(root.path().join("t_id.jsonl")).unwrap();
        let mut call = |input: u64, cached: u64, cost: f64| {
            let usage = serde_json::json!({"input":input,"output":5,"cacheRead":cached,"cacheWrite":0,"cost":{"total":cost}});
            let entry =
                serde_json::json!({"type":"message","message":{"role":"assistant","usage":usage}});
            writeln!(file, "{entry}").unwrap();
            file.metadata().unwrap().len()
        };
        let previous_turn = call(1000, 0, 1.0);
        call(100, 0, 0.0005057000000000001);
        let priced = call(20, 80, 0.00006884);
        let usage = session_usage(root.path(), previous_turn).unwrap();
        assert_eq!(usage.input_tokens, Some(200));
        assert_eq!(usage.output_tokens, Some(10));
        assert_eq!(usage.cache_read_tokens, Some(80));
        assert_eq!(usage.estimated_cost.as_deref(), Some("0.00057454"));
        assert_eq!(usage.coverage.as_deref(), Some("complete"));
        call(10, 0, 0.0);
        let usage = session_usage(root.path(), priced).unwrap();
        assert_eq!(usage.input_tokens, Some(10));
        assert_eq!(usage.estimated_cost, None);
        assert_eq!(usage.coverage.as_deref(), Some("partial"));
    }

    #[test]
    fn cancellation_interrupts_retry_backoff() {
        use std::cell::Cell;
        let cancelled = Cell::new(false);
        let mut attempts = 0;
        let error = spawn_with_retry::<()>(
            || {
                attempts += 1;
                Err(Error::from(ErrorKind::WouldBlock))
            },
            &|| cancelled.get(),
            |_| {
                cancelled.set(true);
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(attempts, 1);
        assert_eq!(error, "Agent execution cancelled");
    }
}

fn read_capped(mut reader: impl Read, limit: usize) -> (Vec<u8>, bool) {
    let mut output = Vec::new();
    let mut truncated = false;
    let mut buffer = [0; 8192];
    while let Ok(read) = reader.read(&mut buffer) {
        if read == 0 {
            break;
        }
        let keep = (limit - output.len()).min(read);
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < read;
    }
    (output, truncated)
}

struct CollectedPiIo {
    stdout: Vec<u8>,
    stdout_truncated: bool,
    stderr: Vec<u8>,
    stderr_truncated: bool,
    prompt_error: Option<String>,
}

fn collect_pi_io(
    child: &mut ProcessGroup,
    stdout: mpsc::Receiver<(Vec<u8>, bool)>,
    stderr: mpsc::Receiver<(Vec<u8>, bool)>,
    prompt: mpsc::Receiver<std::io::Result<()>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<CollectedPiIo, String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let (mut stdout_result, mut stderr_result, mut prompt_result) = (None, None, None);
    while stdout_result.is_none() || stderr_result.is_none() || prompt_result.is_none() {
        if cancelled() {
            child.kill_tree();
            return Err("Agent execution cancelled".into());
        }
        if Instant::now() >= deadline {
            child.kill_tree();
            return Err("Pi CLI descendants kept its output pipes open".into());
        }
        if stdout_result.is_none() {
            stdout_result = stdout.try_recv().ok();
        }
        if stderr_result.is_none() {
            stderr_result = stderr.try_recv().ok();
        }
        if prompt_result.is_none() {
            prompt_result = prompt.try_recv().ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let (output, truncated) = stdout_result.unwrap();
    let (diagnostics, diagnostics_truncated) = stderr_result.unwrap();
    let prompt_error = prompt_result
        .and_then(Result::err)
        .map(|error| format!("Could not send Pi prompt: {error}"));
    Ok(CollectedPiIo {
        stdout: output,
        stdout_truncated: truncated,
        stderr: diagnostics,
        stderr_truncated: diagnostics_truncated,
        prompt_error,
    })
}

fn session_path(directory: &Path) -> Result<Option<PathBuf>, String> {
    let mut files = Vec::new();
    for entry in
        std::fs::read_dir(directory).map_err(|e| format!("Read Pi session directory: {e}"))?
    {
        let entry = entry.map_err(|e| format!("Read Pi session directory: {e}"))?;
        if entry.path().extension().is_some_and(|ext| ext == "jsonl") {
            files.push(entry.path());
        }
    }
    if files.len() > 1 {
        return Err("Multiple Pi sessions found; manual recovery required".into());
    }
    Ok(files.pop())
}

fn session_file(directory: &Path, worktree: &Path) -> Result<Option<PathBuf>, String> {
    let Some(path) = session_path(directory)? else {
        return Ok(None);
    };
    let file = std::fs::File::open(&path).map_err(|e| format!("Open Pi session: {e}"))?;
    let (data, truncated) = read_capped(file, 16 * 1024 * 1024);
    if truncated {
        return Err("Pi session exceeds 16 MiB; manual recovery required".into());
    }
    let text = std::str::from_utf8(&data)
        .map_err(|_| "Pi session is invalid; manual recovery required")?;
    let mut lines = text.lines();
    let header: serde_json::Value = serde_json::from_str(
        lines
            .next()
            .ok_or("Pi session is empty; manual recovery required")?,
    )
    .map_err(|_| "Pi session is invalid; manual recovery required")?;
    let id = header
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("Pi session identity is missing; manual recovery required")?;
    if header.get("type").and_then(|v| v.as_str()) != Some("session")
        || id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || !path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(&format!("_{id}.jsonl")))
    {
        return Err("Pi session identity is invalid; manual recovery required".into());
    }
    let saved_cwd = header
        .get("cwd")
        .and_then(|v| v.as_str())
        .ok_or("Pi session working directory is missing; manual recovery required")?;
    let expected_cwd =
        std::fs::canonicalize(worktree).map_err(|e| format!("Inspect Pi worktree: {e}"))?;
    let actual_cwd = std::fs::canonicalize(saved_cwd)
        .map_err(|_| "Pi session working directory is unavailable; manual recovery required")?;
    if expected_cwd != actual_cwd {
        return Err("Pi session belongs to a different worktree; manual recovery required".into());
    }
    let (mut user, mut assistant) = (false, false);
    for line in lines {
        let entry: serde_json::Value = serde_json::from_str(line)
            .map_err(|_| "Pi session is invalid; manual recovery required")?;
        if entry.get("type").and_then(|v| v.as_str()) == Some("message") {
            match entry
                .get("message")
                .and_then(|m| m.get("role"))
                .and_then(|r| r.as_str())
            {
                Some("user") => user = true,
                Some("assistant") => assistant = true,
                _ => {}
            }
        }
    }
    if !user || !assistant {
        return Err("Pi session history is missing; manual recovery required".into());
    }
    Ok(Some(path))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailure {
    Transient,
    Authentication,
    Policy,
}

fn provider_failure(
    session: &Path,
    directory: &Path,
    previous_len: u64,
) -> Option<ProviderFailure> {
    let path = session_file(session, directory).ok()??;
    let (data, truncated) = read_capped(std::fs::File::open(path).ok()?, 16 * 1024 * 1024);
    if truncated {
        return None;
    }
    let appended = data.get(usize::try_from(previous_len).ok()?..)?;
    let text = std::str::from_utf8(appended).ok()?;
    let message = text
        .lines()
        .filter_map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).ok()?;
            let message = entry.get("message")?;
            (entry.get("type")?.as_str()? == "message"
                && message.get("role")?.as_str()? == "assistant")
                .then(|| message.clone())
        })
        .next_back()?;
    if message.get("stopReason")?.as_str()? != "error" {
        return None;
    }
    let error = message.get("errorMessage")?.as_str()?.to_ascii_lowercase();
    if error.contains("authentication")
        || error.contains("unauthorized")
        || error.contains("invalid api key")
    {
        Some(ProviderFailure::Authentication)
    } else if error.contains("content policy")
        || error.contains("content_policy")
        || error.contains("prompt policy")
        || error.contains("prompt_policy")
        || error.contains("responsibleaipolicyviolation")
    {
        Some(ProviderFailure::Policy)
    } else if error.contains("rate_limit")
        || error.contains("rate limit")
        || error.contains("too many requests")
        || error.contains("overloaded_error")
    {
        Some(ProviderFailure::Transient)
    } else {
        None
    }
}

fn session_directory(runtime: &ConfiguredRuntime, agent: &Agent) -> Result<PathBuf, String> {
    if agent.id.is_empty()
        || !agent
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Agent ID contains invalid path characters".into());
    }
    Ok(runtime
        .auth_root
        .join("runtime-sessions")
        .join(&runtime.run_id)
        .join(format!("agent-{}", agent.id))
        .join("pi"))
}

/// Usage Pi appended to its session after `offset`. Best effort: it never fails a turn.
fn session_usage(directory: &Path, offset: u64) -> Option<ModelUsage> {
    let mut file = std::fs::File::open(session_path(directory).ok()??).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let (data, truncated) = read_capped(file, 16 * 1024 * 1024);
    let (mut calls, mut tokens, mut cost, mut priced) = (0u64, [0u64; 4], 0.0, !truncated);
    for line in data.split(|byte| *byte == b'\n') {
        let Ok(entry) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        // Assistant messages carry usage; Pi records other calls as entry-level usage.
        let Some(usage) = entry
            .pointer("/message/usage")
            .or_else(|| entry.get("usage"))
            .filter(|usage| usage.is_object())
        else {
            continue;
        };
        calls += 1;
        let mut used = 0;
        for (total, key) in tokens
            .iter_mut()
            .zip(["input", "output", "cacheRead", "cacheWrite"])
        {
            let count = usage.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
            *total = total.saturating_add(count);
            used += count;
        }
        let price = usage.pointer("/cost/total").and_then(|v| v.as_f64());
        cost += price.unwrap_or(0.0);
        // Pi reports zero for models without known prices; do not present that as free.
        priced &= used == 0 || price.is_some_and(|price| price > 0.0);
    }
    if calls == 0 {
        return None;
    }
    let [input, output, cache_read, cache_write] = tokens;
    let priced = priced && cost > 0.0;
    Some(ModelUsage {
        // Pi counts cached input separately; Baton's input total includes it.
        input_tokens: Some(input.saturating_add(cache_read).saturating_add(cache_write)),
        output_tokens: Some(output),
        cache_read_tokens: Some(cache_read),
        cache_write_tokens: Some(cache_write),
        estimated_cost: priced.then(|| {
            let cost = format!("{cost:.10}");
            cost.trim_end_matches('0').trim_end_matches('.').to_owned()
        }),
        price_source: priced.then(|| "Pi".into()),
        price_checked_at: None,
        currency: priced.then(|| "USD".into()),
        price_unit: priced.then(|| "perMillionTokens".into()),
        coverage: Some(if priced { "complete" } else { "partial" }.into()),
        price_snapshot: None,
        input_price: None,
        output_price: None,
        cache_read_price: None,
        cache_write_price: None,
    })
}

pub(super) fn execute(
    runtime: &ConfiguredRuntime,
    request: TurnRequest<'_>,
    cancelled: &dyn Fn() -> bool,
    observer: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
) -> Result<TurnResult, String> {
    let session = session_directory(runtime, request.agent)?;
    let offset = session_path(&session)
        .ok()
        .flatten()
        .and_then(|path| std::fs::metadata(path).ok())
        .map_or(0, |metadata| metadata.len());
    let result = execute_turn(runtime, &session, request, cancelled, &mut |entry| {
        observer(RuntimeObservation::Trace(entry))
    });
    let usage = session_usage(&session, offset);
    match result {
        Ok(turn) => Ok(TurnResult { usage, ..turn }),
        Err(error) => {
            if let Some(mut usage) = usage {
                // A failed turn may include a call Pi never recorded. Keep the turn's own error.
                usage.coverage = Some("partial".into());
                let _ = observer(RuntimeObservation::Usage(Box::new(usage)));
            }
            Err(error)
        }
    }
}

fn execute_turn(
    runtime: &ConfiguredRuntime,
    session: &Path,
    request: TurnRequest<'_>,
    cancelled: &dyn Fn() -> bool,
    observer: &mut dyn FnMut(RunTraceEntry) -> Result<(), String>,
) -> Result<TurnResult, String> {
    let TurnRequest {
        worktree: directory,
        agent,
        prompt: input,
        allowed_outcomes,
        session: session_mode,
    } = request;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(session)
        .map_err(|e| format!("Create Pi session directory: {e}"))?;
    let prompt = input.to_owned();
    {
        let existing = session_file(session, directory)?;
        if session_mode == TurnSession::ResumeRequired && existing.is_none() {
            return Err("Pi agent session is missing; manual recovery required".into());
        }
        let marker = session.join("baton-inflight");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&marker).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { "Previous Pi execution was interrupted or failed; reconcile side effects and remove its baton-inflight marker before resuming".to_owned() } else { format!("Create Pi execution marker: {e}") })?;
        file.write_all(b"Agent execution requires reconciliation if interrupted.\n")
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("Write Pi execution marker: {e}"))?;
        drop(file);
        let mut resume = existing;
        let mut retries = 0;
        let output = loop {
            let previous_len = resume
                .as_ref()
                .and_then(|path| std::fs::metadata(path).ok())
                .map_or(0, |metadata| metadata.len());
            match execute_once(
                runtime,
                directory,
                agent,
                &prompt,
                allowed_outcomes,
                PiExecution {
                    cancelled,
                    observer,
                    session,
                    existing: resume.as_deref(),
                },
            ) {
                Ok(output) => break output,
                Err(error) => {
                    if !error.starts_with("Pi CLI failed with status ") {
                        return Err(error);
                    }
                    match provider_failure(session, directory, previous_len) {
                        Some(ProviderFailure::Authentication) => return Err("Pi provider authentication failed; check credentials".into()),
                        Some(ProviderFailure::Policy) => return Err("Pi provider rejected the prompt under its content policy; revise the request or provider configuration".into()),
                        Some(ProviderFailure::Transient) => {
                            // Retrying with tools enabled could repeat external side effects.
                            let safe = allowed_outcomes.is_empty() && agent.allowed_tools.as_ref().is_some_and(Vec::is_empty);
                            if !safe { return Err("Pi provider is temporarily unavailable; reconcile side effects before retrying".into()); }
                            if retries == 2 { return Err("Pi provider is temporarily unavailable after 2 retries".into()); }
                            resume = session_file(session, directory)?;
                            if resume.is_none() { return Err("Pi agent session is missing; manual recovery required".into()); }
                            retries += 1;
                            observer(RunTraceEntry {
                                attempt: None,
                                occurred_at: baton_core::features::pipeline_engine::utc_now(),
                                kind: "runtimeRetry".into(),
                                content: format!("Pi provider temporarily unavailable; retry {retries} of 2"),
                            })?;
                            for _ in 0..(10 << (retries - 1)) {
                                if cancelled() { return Err("Agent execution cancelled".into()); }
                                std::thread::sleep(Duration::from_millis(10));
                            }
                        }
                        None => return Err(error),
                    }
                }
            }
        };
        if session_file(session, directory)?.is_none() {
            return Err("Pi did not persist its session; manual recovery required".into());
        }
        std::fs::remove_file(marker).map_err(|e| format!("Clear Pi execution marker: {e}"))?;
        Ok(output)
    }
}

struct PiExecution<'a> {
    cancelled: &'a dyn Fn() -> bool,
    observer: &'a mut dyn FnMut(RunTraceEntry) -> Result<(), String>,
    session: &'a Path,
    existing: Option<&'a Path>,
}

fn execute_once(
    runtime: &ConfiguredRuntime,
    directory: &Path,
    agent: &Agent,
    input: &str,
    allowed_outcomes: &[Outcome],
    context: PiExecution<'_>,
) -> Result<TurnResult, String> {
    let PiExecution {
        cancelled,
        observer,
        session,
        existing,
    } = context;
    let supported = [
        "read",
        "list",
        "search",
        "shell",
        "write",
        "edit",
        "report_outcome",
        "get_structured_handoff",
    ];
    if let Some(tool) = agent.allowed_tools.as_ref().and_then(|tools| {
        tools
            .iter()
            .find(|tool| !supported.contains(&tool.as_str()))
    }) {
        return Err(format!(
            "Pi runtime does not support the configured {tool:?} tool"
        ));
    }
    use std::{process::Stdio, thread, time::Duration};
    if cancelled() {
        return Err("Agent execution cancelled".into());
    }
    let mut command = std::process::Command::new(&runtime.pi_command);
    let mut system_prompt = agent.instructions.clone();
    let extension_dir =
        tempfile::tempdir().map_err(|error| format!("Could not prepare Pi extension: {error}"))?;
    let extension = extension_dir.path().join("report-outcome.mjs");
    std::fs::write(&extension, include_str!("pi_report_outcome.js"))
        .map_err(|error| format!("Could not prepare Pi extension: {error}"))?;
    command.arg("--extension").arg(extension);
    command.env(
        "BATON_PI_OUTCOME_FILE",
        extension_dir.path().join("outcome.json"),
    );
    let history_path = extension_dir.path().join("structured-handoff-history.json");
    std::fs::write(
        &history_path,
        serde_json::to_vec(&runtime.structured_history).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("Write structured handoff history: {error}"))?;
    command.env("BATON_PI_HANDOFF_HISTORY_PATH", history_path);
    command.env(
        "BATON_PI_REPORT_OUTCOME_DESCRIPTION",
        report_outcome_description(allowed_outcomes),
    );
    let tool_outcomes = if allowed_outcomes.is_empty() {
        vec![Outcome::Completed]
    } else {
        allowed_outcomes.to_vec()
    };
    command.env(
        "BATON_PI_ALLOWED_OUTCOMES",
        serde_json::to_string(&tool_outcomes).map_err(|error| error.to_string())?,
    );
    // With configured outcomes the report is the result; skip Pi's closing model call.
    command.env(
        "BATON_PI_TERMINATE_ON_REPORT",
        if allowed_outcomes.is_empty() {
            "0"
        } else {
            "1"
        },
    );
    if !runtime.structured_history.is_empty() {
        system_prompt.push_str("\n\nUse get_structured_handoff(attempt) to retrieve the complete persisted report when a bounded-context notice says details were omitted.");
    }
    command.current_dir(directory).args([
        "--print",
        "--no-extensions",
        "--no-mcp",
        "--no-skills",
        "--system-prompt",
        &system_prompt,
    ]);
    command.arg("--session-dir").arg(session);
    if let Some(path) = existing {
        command.arg("--session").arg(path);
    } else {
        command.args(["--session-id", &uuid::Uuid::now_v7().to_string()]);
    }
    if let Some(model) = &agent.model {
        command.args(["--model", &format!("{}/{}", model.provider, model.model)]);
    }
    if let Some(level) = agent.thinking_level {
        let level = match level {
            baton_core::domain::project::ThinkingLevel::Off => "off",
            baton_core::domain::project::ThinkingLevel::Minimal => "minimal",
            baton_core::domain::project::ThinkingLevel::Low => "low",
            baton_core::domain::project::ThinkingLevel::Medium => "medium",
            baton_core::domain::project::ThinkingLevel::High => "high",
            baton_core::domain::project::ThinkingLevel::XHigh => "xhigh",
            baton_core::domain::project::ThinkingLevel::Max => "max",
        };
        command.args(["--thinking", level]);
    }
    let default_tools = ["read", "list", "search", "shell", "write", "edit"].map(str::to_owned);
    let tools = agent.allowed_tools.as_deref().unwrap_or(&default_tools);
    let mut mapped = tools
        .iter()
        .filter(|tool| tool.as_str() != "report_outcome")
        .flat_map(|tool| match tool.as_str() {
            "shell" => vec!["bash"],
            "list" => vec!["ls"],
            "search" => vec!["grep", "find"],
            name => vec![name],
        })
        .collect::<Vec<_>>();
    mapped.push("report_outcome");
    if !runtime.structured_history.is_empty() && !mapped.contains(&"get_structured_handoff") {
        mapped.push("get_structured_handoff");
    }
    command.args(["--tools", &mapped.join(",")]);
    let setup_trace = RunTraceEntry {
                    attempt: None,
                    occurred_at: baton_core::features::pipeline_engine::utc_now(),
                    kind: "runtimeSetup".into(),
                    content: serde_json::json!({"agentId": agent.id, "runtime": "pi", "model": agent.model.as_ref().map(|model| format!("{}/{}", model.provider, model.model)), "allowedOutcomes": allowed_outcomes}).to_string(),
                };
    observer(setup_trace)?;
    command
        .arg("--")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_with_retry(
        || ProcessGroup::spawn(&mut command),
        cancelled,
        |retry| {
            observer(RunTraceEntry {
                attempt: None,
                occurred_at: baton_core::features::pipeline_engine::utc_now(),
                kind: "runtimeRetry".into(),
                content: format!("Pi process could not start; retry {retry} of 2"),
            })
        },
    )?;
    let (prompt_tx, prompt_rx) = mpsc::channel();
    let stdin = child.stdin.take().ok_or("Could not send Pi prompt")?;
    let input = input.to_owned();
    thread::spawn(move || {
        let mut stdin = stdin;
        let _ = prompt_tx.send(stdin.write_all(input.as_bytes()));
    });
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    let stdout = child.stdout.take().ok_or("Could not read Pi output")?;
    let stderr = child.stderr.take().ok_or("Could not read Pi diagnostics")?;
    thread::spawn(move || {
        let _ = stdout_tx.send(read_capped(stdout, 16 * 1024 * 1024));
    });
    thread::spawn(move || {
        let _ = stderr_tx.send(read_capped(stderr, 64 * 1024));
    });
    let status = loop {
        if cancelled() {
            child.kill_tree();
            let _ = child.wait();
            return Err("Agent execution cancelled".into());
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("Could not wait for Pi CLI: {error}"))?
        {
            child.kill_tree();
            break status;
        }
        thread::sleep(Duration::from_millis(25));
    };
    let collected = collect_pi_io(&mut child, stdout_rx, stderr_rx, prompt_rx, cancelled)?;
    if collected.stdout_truncated {
        return Err("Pi output exceeded the 16 MiB limit".into());
    }
    if !status.success() {
        let stderr = String::from_utf8_lossy(&collected.stderr).to_ascii_lowercase();
        let stderr = stderr.trim();
        let diagnostic =
            if stderr.starts_with("authentication failed") || stderr.starts_with("unauthorized") {
                "authentication failed"
            } else if stderr.starts_with("error: unknown option:") {
                "unsupported CLI option"
            } else if stderr.starts_with("error: model ")
                && stderr.contains(" not found. use --list-models to see available models.")
            {
                "configured model was not found"
            } else if stderr.lines().next().is_some_and(|line| {
                line.starts_with("no api key found for ") && line.ends_with('.')
            }) {
                "provider API key is not configured"
            } else {
                "no safe diagnostic available"
            };
        return Err(format!(
            "Pi CLI failed with status {status}: {diagnostic}{}",
            if collected.stderr_truncated {
                " (diagnostics truncated)"
            } else {
                ""
            }
        ));
    }
    if let Some(error) = collected.prompt_error {
        return Err(error);
    }
    let output = String::from_utf8(collected.stdout)
        .map_err(|_| "Pi returned non-UTF-8 output".to_owned())?;
    let path = extension_dir.path().join("outcome.json");
    let report = match std::fs::File::open(path) {
        Ok(file) => {
            let (data, truncated) = read_capped(file, 16 * 1024 * 1024);
            if truncated {
                return Err("Pi outcome exceeded the 16 MiB limit".into());
            }
            match serde_json::from_slice::<serde_json::Value>(&data) {
                Ok(report) => match AgentDecision::from_report(report, allowed_outcomes) {
                    Ok(decision) => TurnReport::Reported(decision),
                    Err(error) => TurnReport::Invalid(error),
                },
                Err(error) => {
                    TurnReport::Invalid(format!("Invalid report_outcome payload: {error}"))
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => TurnReport::Missing,
        Err(error) => return Err(format!("Read Pi outcome: {error}")),
    };
    Ok(TurnResult {
        output,
        report,
        usage: None,
    })
}
