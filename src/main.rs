use anyhow::{Context, Result};
use bot_vm_ops::{
    api::{self, AppState},
    audit::{AuditQuery, AuditResult},
    auth,
    bot::config::{BOT_REGISTRY_FILE_NAME, load_registry_file},
    cli::{
        ApiClient, AuditCommand, Cli, ClientError, Command, FileCommand, HistoryCommand,
        ProcessCommand, RootsCommand, ServeArgs, ServerCommand, SystemCommand,
    },
    collector::{CollectorDeps, CollectorHandle},
    config::{
        RuntimePathOptions, RuntimePaths, StreamLimitConfig, TokioRuntimeConfig, validate_bind,
    },
    doctor::{self, CheckStatus, DoctorReport},
    history::{
        HistoryConfig, HistoryHandle, HistoryObject, HistoryRequest, HistoryResolution,
        HistoryResult, ProcessHistoryResult,
    },
    model::{ErrorResponse, Health, ProcessDetail, ProcessList, Response, SystemMetrics},
    roots::{self, RootConfig, RootMode, RootPurpose},
    roots_registry,
};
use clap::Parser;
use std::{
    future::IntoFuture,
    io::{self, Write},
    process::ExitCode,
    sync::Arc,
};
use tokio::sync::watch;

fn main() -> ExitCode {
    let cli = Cli::parse();

    // Doctor only inspects local capabilities. Keep it outside Tokio so it
    // cannot create service workers, read credentials, or start collection.
    if matches!(&cli.command, Command::Doctor) {
        return finish(&cli, run_doctor(&cli));
    }

    // Follow mode streams log bytes indefinitely; run it without a runtime.
    if let Command::Server(ServerCommand::Log { lines, follow }) = &cli.command
        && *follow
    {
        return finish(
            &cli,
            bot_vm_ops::server::run_log_blocking(&cli, *lines, true),
        );
    }

    // Validate the service runtime request before constructing a runtime or
    // attempting to bind the configured listener.
    let runtime_config = match &cli.command {
        Command::Serve(args) => TokioRuntimeConfig::new(args.worker_threads)
            .and_then(|config| StreamLimitConfig::new(args.max_stream_connections).map(|_| config)),
        _ => Ok(TokioRuntimeConfig::default()),
    };
    let runtime_config = match runtime_config {
        Ok(config) => config,
        Err(error) => return finish(&cli, Err(error)),
    };
    let runtime = match build_runtime(runtime_config) {
        Ok(runtime) => runtime,
        Err(error) => return finish(&cli, Err(error)),
    };
    finish(&cli, runtime.block_on(run(&cli)))
}

fn build_runtime(config: TokioRuntimeConfig) -> Result<tokio::runtime::Runtime> {
    let mut builder = if config.uses_multi_thread() {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder.worker_threads(config.worker_threads());
        builder
    } else {
        tokio::runtime::Builder::new_current_thread()
    };
    builder
        .enable_all()
        .build()
        .context("cannot create Tokio runtime")
}

fn finish(cli: &Cli, result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let (code, exit) = match error.downcast_ref::<ClientError>() {
                Some(error) => (
                    error.code.as_str(),
                    match error.status {
                        401 => 3,
                        503 => 4,
                        _ => 1,
                    },
                ),
                None => ("operation_failed", 1),
            };
            if cli.json {
                let _ = writeln!(
                    io::stderr(),
                    "{}",
                    serde_json::to_string(&ErrorResponse::new(code, format!("{error:#}")))
                        .unwrap_or_default()
                );
            } else {
                eprintln!("error: {error:#}");
            }
            ExitCode::from(exit)
        }
    }
}

fn run_doctor(cli: &Cli) -> Result<()> {
    let report = doctor::inspect(cli.config_dir.as_deref(), cli.token_file.as_deref());
    let ready = report.status == CheckStatus::Available;
    if cli.json {
        output_json(&Response::new(&report))?;
    } else {
        output_doctor(&report);
    }
    anyhow::ensure!(ready, "doctor found unavailable or unsupported checks");
    Ok(())
}

async fn run(cli: &Cli) -> Result<()> {
    if matches!(cli.command, Command::Update { .. }) {
        anyhow::bail!(
            "use the npm-installed bot-vm-ops launcher for updates; standalone installations must run the new release's install.sh"
        );
    }
    if let Command::Serve(args) = &cli.command {
        return serve(args, cli).await;
    }
    // Server lifecycle commands manage a local child process; they never use
    // the authenticated HTTP client.
    if let Command::Server(command) = &cli.command {
        return bot_vm_ops::server::run(command, cli).await;
    }
    if matches!(cli.command, Command::Mcp) {
        // Product entry is intentionally disabled; keep `src/mcp/` for a later
        // remove-or-revive decision. Do not start stdio transport or connect.
        anyhow::bail!("the mcp subcommand is disabled; use the JSON CLI or Agent Skill instead");
    }
    // roots reads and writes local config; it must work before serve has ever
    // created a token file.
    if let Command::Roots(command) = &cli.command {
        return run_roots(command, cli).await;
    }
    let client = ApiClient::new(cli, !matches!(cli.command, Command::Health))?;
    match &cli.command {
        Command::Health => {
            let result: Response<Health> = client.get("/api/health", &[]).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                println!("{} (v{})", result.data.status, result.data.version);
            }
        }
        Command::System(SystemCommand::Current) => {
            let result: Response<SystemMetrics> = client.get("/api/system/current", &[]).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                output_system(&result.data);
            }
        }
        Command::Bots(command) => {
            let result = command.run(&client).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&result.data)?);
            }
        }
        Command::History(HistoryCommand::Query {
            from,
            to,
            limit,
            object,
            resolution,
            device_id,
            pid,
            start_time_unix_seconds,
        }) => {
            let request = HistoryRequest {
                from: *from,
                to: *to,
                limit: usize::from(*limit),
                object: object
                    .parse::<HistoryObject>()
                    .map_err(anyhow::Error::msg)?,
                resolution: resolution
                    .parse::<HistoryResolution>()
                    .map_err(anyhow::Error::msg)?,
                device_id: device_id.clone(),
                pid: *pid,
                start_time_unix_seconds: *start_time_unix_seconds,
            };
            request
                .validate(bot_vm_ops::model::unix_ms(), None)
                .map_err(anyhow::Error::msg)?;
            let params = request.query_pairs();
            if request.object == HistoryObject::Process {
                let result: Response<ProcessHistoryResult> =
                    client.get("/api/history", &params).await?;
                if cli.json {
                    output_json(&result)?;
                } else {
                    println!("{}", serde_json::to_string_pretty(&result.data)?);
                }
            } else {
                let result: Response<HistoryResult> = client.get("/api/history", &params).await?;
                if cli.json {
                    output_json(&result)?;
                } else {
                    println!("{}", serde_json::to_string_pretty(&result.data)?);
                }
            }
        }
        Command::Audit(AuditCommand::Query {
            from,
            to,
            limit,
            cursor,
            operation,
            outcome,
        }) => {
            let request = AuditQuery {
                from: *from,
                to: *to,
                limit: usize::from(*limit),
                cursor: *cursor,
                operation: operation.clone(),
                outcome: outcome.clone(),
            };
            request
                .validate(bot_vm_ops::model::unix_ms())
                .map_err(anyhow::Error::msg)?;
            let result: Response<AuditResult> =
                client.get("/api/audit", &request.query_pairs()).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&result.data)?);
            }
        }
        Command::Processes(ProcessCommand::List {
            sort,
            limit,
            offset,
            name,
        }) => {
            let mut query = vec![
                ("sort".into(), sort.as_str().into()),
                ("limit".into(), limit.to_string()),
                ("offset".into(), offset.to_string()),
            ];
            if let Some(name) = name {
                anyhow::ensure!(name.len() <= 128, "name filter must be <= 128 bytes");
                query.push(("name".into(), name.clone()));
            }
            let result: Response<ProcessList> = client.get("/api/processes", &query).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                output_processes(&result.data);
            }
        }
        Command::Processes(ProcessCommand::Show { pid }) => {
            let result: Response<ProcessDetail> =
                client.get(&format!("/api/processes/{pid}"), &[]).await?;
            if cli.json {
                output_json(&result)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&result)?);
            }
        }
        Command::Serve(_)
        | Command::Doctor
        | Command::Mcp
        | Command::Update { .. }
        | Command::Server(_) => {
            unreachable!()
        }
        Command::Roots(_) => {
            unreachable!()
        }
        Command::Files(command) => {
            let result: Response<serde_json::Value> = match command {
                FileCommand::List { path } => {
                    client
                        .get("/api/files", &[("path".into(), path.clone())])
                        .await?
                }
                FileCommand::Read { path } => {
                    client
                        .get("/api/files/text", &[("path".into(), path.clone())])
                        .await?
                }
                FileCommand::Mkdir { path } => {
                    client
                        .change(
                            "/api/files/mkdir",
                            reqwest::Method::POST,
                            serde_json::json!({"path":path}),
                        )
                        .await?
                }
                FileCommand::Move {
                    path,
                    destination,
                    confirm,
                } => {
                    if *confirm {
                        client.change("/api/files/move",reqwest::Method::POST,serde_json::json!({"path":path,"destination":destination,"confirm":true})).await?
                    } else {
                        let _: Response<serde_json::Value> = client.get("/api/files", &[]).await?;
                        Response::new(
                            serde_json::json!({"preview":true,"operation":"move","path":path,"destination":destination,"requires":"--confirm"}),
                        )
                    }
                }
                FileCommand::Delete { path, confirm } => {
                    if *confirm {
                        client
                            .change(
                                "/api/files/delete",
                                reqwest::Method::POST,
                                serde_json::json!({"path":path,"confirm":true}),
                            )
                            .await?
                    } else {
                        let _: Response<serde_json::Value> = client.get("/api/files", &[]).await?;
                        Response::new(
                            serde_json::json!({"preview":true,"operation":"delete","path":path,"requires":"--confirm"}),
                        )
                    }
                }
                FileCommand::Upload { source, path } => client.upload(source, path).await?,
                FileCommand::Download { path, output } => client.download(path, output).await?,
                FileCommand::Write {
                    path,
                    source,
                    revision,
                    confirm,
                } => {
                    anyhow::ensure!(
                        *confirm,
                        "write requires --confirm; read first and supply --revision"
                    );
                    use tokio::io::AsyncReadExt;
                    let file = tokio::fs::File::open(source).await?;
                    let mut content = String::new();
                    file.take(bot_vm_ops::files::TEXT_LIMIT + 1)
                        .read_to_string(&mut content)
                        .await?;
                    anyhow::ensure!(
                        content.len() as u64 <= bot_vm_ops::files::TEXT_LIMIT,
                        "text exceeds 1 MiB"
                    );
                    client
                        .change(
                            "/api/files/text",
                            reqwest::Method::PUT,
                            serde_json::json!({"path":path,"content":content,"revision":revision}),
                        )
                        .await?
                }
            };
            if cli.json {
                output_json(&result)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&result.data)?);
            }
        }
    }
    Ok(())
}

async fn serve(args: &ServeArgs, cli: &Cli) -> Result<()> {
    let stream_limit = StreamLimitConfig::new(args.max_stream_connections)?;
    validate_bind(args.bind)?;
    let config = args.collector_config();
    config.validate()?;
    let web_origin = args.web_origin.as_deref().map(browser_origin).transpose()?;
    let mut paths = RuntimePaths::resolve(RuntimePathOptions {
        config_dir: cli.config_dir.clone(),
        data_dir: args.data_dir.clone(),
        log_dir: args.log_dir.clone(),
        token_file: cli.token_file.clone(),
        history_db: args.history_db.clone(),
    })?;
    paths.prepare_for_serve()?;
    let startup_root = args
        .file_root
        .as_ref()
        .map(|root| {
            root.canonicalize()
                .with_context(|| format!("cannot resolve --file-root {}", root.display()))
        })
        .transpose()?;
    let registry = load_registry_file(&paths.config_dir.join(BOT_REGISTRY_FILE_NAME))?;
    let listener = tokio::net::TcpListener::bind(args.bind)
        .await
        .context("cannot bind local service port")?;
    let token = auth::load_or_create_token(&paths.token_file)?;
    let history_path = paths.history_db.clone();
    let history = HistoryHandle::start(HistoryConfig {
        path: history_path.clone(),
        retention_days: args.history_retention_days,
    })
    .await?;
    let history_path = history_path.canonicalize()?;
    // One protected list shared by the startup root and every root loaded
    // later. Protecting only the startup root let a second roots.json entry
    // expose the token, history and tunnel credentials again.
    let protected = Arc::new(roots::service_protected_paths(&paths, &history_path));
    let files = startup_root
        .as_ref()
        .map(|root| {
            bot_vm_ops::files::FileService::open_with_history(
                root,
                history.service.clone(),
                protected.as_slice(),
            )
        })
        .transpose()?;
    let discovery_files = files.clone();
    let grok_agent_root = args.grok_agent_root.clone();
    let grok_window_assignments = args.grok_window_assignments.clone();
    let registry = tokio::task::spawn_blocking(move || {
        let mut registry = registry;
        let discovery = bot_vm_ops::bot::adapters::grok::discover_local_and_register(
            &mut registry,
            discovery_files.as_ref(),
        );
        eprintln!("Grok box discovery {:?}: {:?}", discovery.status, discovery);
        // working_dir for agents mirrors the box-level default: the relative
        // path of /workspace inside the file root ("" when the root *is*
        // /workspace). Agent processes run on virtual desktops, not inside a
        // per-agent working directory, so the box working_dir is the least
        // surprising label.
        let agent_working_dir = "";
        let agent_discovery = bot_vm_ops::bot::adapters::grok::discover_agents_and_register(
            &mut registry,
            grok_agent_root.as_deref(),
            grok_window_assignments.as_deref(),
            agent_working_dir,
        );
        if grok_agent_root.is_some() || grok_window_assignments.is_some() {
            eprintln!(
                "Grok agent discovery {:?}: {} registered, reason: {}",
                agent_discovery.status, agent_discovery.registered, agent_discovery.reason
            );
        }
        let catalog = grok_agent_root.as_deref().and_then(|root| {
            let cursor_stores = std::path::Path::new("/cursor/stores")
                .is_dir()
                .then(|| std::path::PathBuf::from("/cursor/stores"));
            match bot_vm_ops::bot::catalog::GrokCatalog::open(root, cursor_stores) {
                Ok(catalog) => {
                    let grants = catalog
                        .granted_files()
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    eprintln!(
                        "Grok read grants (whitelist only): {}",
                        if grants.is_empty() { "none" } else { &grants }
                    );
                    Some(std::sync::Arc::new(catalog))
                }
                Err(error) => {
                    eprintln!("Grok catalog unavailable: {error}");
                    None
                }
            }
        });
        (registry, catalog)
    })
    .await
    .context("Grok discovery worker failed")?;
    let (registry, grok_catalog) = registry;

    // Load persisted roots and build the registry.
    let mut roots_doc = roots::RootsDocument::load(&paths.config_dir)?;
    // Built-in locked read-only grant for Grok agent discovery on Grok boxes.
    // It is in-memory only (never written to roots.json) so the CLI cannot
    // remove it; --no-grok-discovery disables it.
    if !args.no_grok_discovery
        && let Some(builtin) = roots::builtin_grok_root()
        && roots_doc.get(&builtin.id).is_none()
    {
        roots_doc.roots.push(builtin);
    }
    // A roots.json entry that repeats --file-root used to replace the startup
    // root on hot reload and was opened without the protected list. Drop it
    // here (and on reload) so the startup root stays authoritative.
    if let Some(startup) = startup_root.as_deref() {
        let removed = roots::remove_duplicate_path(&mut roots_doc, startup);
        if removed > 0 {
            eprintln!(
                "warning: ignored {removed} roots.json root(s) duplicating --file-root {}",
                startup.display()
            );
        }
    }
    let removed_protected = roots::remove_protected_roots(&mut roots_doc, protected.as_slice());
    if removed_protected > 0 {
        eprintln!(
            "warning: ignored {removed_protected} roots.json root(s) inside service runtime paths"
        );
    }
    let roots_registry = roots_registry::RootsRegistry::new(&roots_doc, None)?;
    // Register FileService instances for persisted roots that grant the files
    // purpose. Read-only roots get a read-only service wrapper.
    for root in &roots_doc.roots {
        if !root.purposes.contains(&roots::RootPurpose::Files) {
            continue;
        }
        match bot_vm_ops::files::FileService::open_with_history(
            &root.path,
            history.service.clone(),
            protected.as_slice(),
        ) {
            Ok(service) => {
                let service = if root.mode == roots::RootMode::ReadOnly {
                    service.read_only()
                } else {
                    service
                };
                if let Err(error) = roots_registry.register_service(&root.id, service) {
                    eprintln!("cannot register root {}: {error}", root.id);
                }
            }
            Err(error) => {
                eprintln!("cannot open root {}: {error}", root.path.display());
            }
        }
    }
    if let (Some(files_service), Some(startup_path)) = (&files, &startup_root) {
        let startup_id = "startup";
        roots_registry.register_service(startup_id, files_service.clone())?;
        // The startup root is always present and locked.
        roots_registry.set_startup_root(
            startup_id,
            roots::RootConfig {
                id: startup_id.into(),
                path: startup_path.clone(),
                label: "启动参数 --file-root".into(),
                mode: roots::RootMode::ReadWrite,
                purposes: std::collections::HashSet::from([roots::RootPurpose::Files]),
                added_at_unix_ms: bot_vm_ops::model::unix_ms(),
                added_by: "startup".into(),
            },
        )?;
    }

    // Write PID file for SIGHUP-based reload.
    let pid_path = paths.config_dir.join("serve.pid");
    if let Err(error) = std::fs::write(&pid_path, std::process::id().to_string()) {
        eprintln!(
            "warning: cannot write PID file {}: {error}",
            pid_path.display()
        );
    }

    let (sender, snapshots) = watch::channel(None);
    let state = AppState {
        snapshots,
        stale_after: config.stale_after(),
        listener_origin: format!("http://{}", listener.local_addr()?),
        web_origin: web_origin.clone().unwrap_or(browser_origin(&format!(
            "http://{}",
            listener.local_addr()?
        ))?),
        roots: Some(roots_registry.clone()),
    };
    let bot_service = api::bot_service::BotService::new(registry.clone(), history.service.clone())
        .with_catalog(grok_catalog);
    let collector = CollectorHandle::start(
        config,
        sender,
        CollectorDeps {
            history: Some(history.service.clone()),
            registry,
        },
    )?;
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("cannot register SIGTERM handler")?;
    let shutdown = async move {
        #[cfg(unix)]
        {
            tokio::select! { result = tokio::signal::ctrl_c() => { if let Err(error) = result { eprintln!("signal handler failed: {error}"); } },
            _ = terminate.recv() => {} }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    };
    eprintln!("listening on http://{}", listener.local_addr()?);
    eprintln!(
        "local credentials: {} (token content is never logged)",
        paths.token_file.display()
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();

    // SIGHUP triggers a hot reload of roots.json.
    let roots_reload = roots_registry.clone();
    let roots_config_dir = paths.config_dir.clone();
    let roots_history = history.service.clone();
    let grok_discovery_enabled = !args.no_grok_discovery;
    let reload_protected = protected.clone();
    let reload_startup_root = startup_root.clone();
    #[cfg(unix)]
    let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .context("cannot register SIGHUP handler")?;
    let reload_task = tokio::spawn(async move {
        #[cfg(unix)]
        {
            while sighup.recv().await.is_some() {
                eprintln!(
                    "SIGHUP received, reloading roots from {}",
                    roots_config_dir.display()
                );
                match roots::RootsDocument::load(&roots_config_dir) {
                    Ok(mut doc) => {
                        // Re-attach the in-memory built-in grant on every reload.
                        if grok_discovery_enabled
                            && let Some(builtin) = roots::builtin_grok_root()
                            && doc.get(&builtin.id).is_none()
                        {
                            doc.roots.push(builtin);
                        }
                        if let Some(startup) = reload_startup_root.as_deref() {
                            let removed = roots::remove_duplicate_path(&mut doc, startup);
                            if removed > 0 {
                                eprintln!(
                                    "warning: ignored {removed} roots.json root(s) duplicating --file-root {}",
                                    startup.display()
                                );
                            }
                        }
                        let removed_protected =
                            roots::remove_protected_roots(&mut doc, reload_protected.as_slice());
                        if removed_protected > 0 {
                            eprintln!(
                                "warning: ignored {removed_protected} roots.json root(s) inside service runtime paths"
                            );
                        }
                        match roots_reload.reload(&doc) {
                            Err(error) => {
                                eprintln!("roots reload failed: {error}");
                                let _ = roots::audit_roots_change(
                                    &roots_history,
                                    "roots_reload",
                                    "all",
                                    &roots_config_dir,
                                    "failure",
                                );
                            }
                            Ok(to_register) => {
                                // Create FileService instances for newly added roots.
                                for root_id in &to_register {
                                    let Some(config) = doc.get(root_id) else {
                                        continue;
                                    };
                                    match bot_vm_ops::files::FileService::open_with_history(
                                        &config.path,
                                        roots_history.clone(),
                                        reload_protected.as_slice(),
                                    ) {
                                        Ok(service) => {
                                            let service =
                                                if config.mode == roots::RootMode::ReadOnly {
                                                    service.read_only()
                                                } else {
                                                    service
                                                };
                                            if let Err(error) =
                                                roots_reload.register_service(root_id, service)
                                            {
                                                eprintln!(
                                                    "cannot register root {root_id}: {error}"
                                                );
                                            }
                                        }
                                        Err(error) => {
                                            eprintln!(
                                                "cannot open root {}: {error}",
                                                config.path.display()
                                            );
                                        }
                                    }
                                }
                                eprintln!("roots reloaded: {} roots", doc.roots.len());
                                let _ = roots::audit_roots_change(
                                    &roots_history,
                                    "roots_reload",
                                    "all",
                                    &roots_config_dir,
                                    "success",
                                );
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("roots reload failed to load: {error}");
                        let _ = roots::audit_roots_change(
                            &roots_history,
                            "roots_reload",
                            "all",
                            &roots_config_dir,
                            "failure",
                        );
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = roots_reload;
            let _ = roots_config_dir;
            let _ = roots_history;
        }
    });

    let trusted_proxies = parse_trusted_proxies(&args.trusted_proxy)?;
    let server = axum::serve(
        listener,
        api::router_with_services(
            state,
            token,
            api::AppServices {
                files,
                history: Some(history.service.clone()),
                bots: Some(bot_service),
                stream_limit,
                roots: Some(roots_registry),
                review: Some(review_service(
                    &paths,
                    args.file_root.as_deref(),
                    &roots_doc,
                    args,
                    web_origin.as_deref(),
                    &history_path,
                )),
                trusted_proxies,
                ..api::AppServices::default()
            },
        )
        .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = stopped.await;
    })
    .into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        _ = shutdown => {
            let _ = stop.send(());
            match tokio::time::timeout(std::time::Duration::from_secs(4), &mut server).await {
                Ok(result) => result,
                Err(_) => { eprintln!("shutdown drain timed out; closing remaining connections"); Ok(()) }
            }
        }
    };
    reload_task.abort();
    collector.stop()?;
    history.stop().await?;
    result.context("HTTP service failed")
}

fn review_service(
    paths: &bot_vm_ops::config::RuntimePaths,
    file_root: Option<&std::path::Path>,
    roots_doc: &bot_vm_ops::roots::RootsDocument,
    args: &ServeArgs,
    web_origin: Option<&str>,
    history_path: &std::path::Path,
) -> bot_vm_ops::review::ReviewService {
    let mut allowed = Vec::new();
    if let Some(root) = file_root {
        match bot_vm_ops::roots::validate_root_path(root) {
            Ok(path) => allowed.push(path),
            Err(error) => eprintln!("review packs: ignoring --file-root: {error}"),
        }
    }
    for root in &roots_doc.roots {
        if root
            .purposes
            .contains(&bot_vm_ops::roots::RootPurpose::Files)
        {
            allowed.push(root.path.clone());
        }
    }
    if let Ok(root) = std::env::var("BOT_REVIEW_ROOT") {
        let root = root.trim();
        if !root.is_empty() {
            match bot_vm_ops::roots::validate_root_path(std::path::Path::new(root)) {
                Ok(path) => allowed.push(path),
                Err(error) => eprintln!("review packs: ignoring BOT_REVIEW_ROOT: {error}"),
            }
        }
    }
    let database = paths.history_db.with_file_name("review.sqlite");
    let mut protected = roots::service_protected_paths(paths, history_path);
    protected.extend(bot_vm_ops::history::protected_paths(&database));
    let public_base =
        bot_vm_ops::review::configured_public_base(args.public_base.as_deref(), web_origin);
    match bot_vm_ops::review::ReviewConfig::new(
        database.clone(),
        allowed,
        protected,
        public_base.as_deref(),
    ) {
        Ok(config) => {
            let scheme = web_origin
                .and_then(|origin| origin.split_once("://").map(|(scheme, _)| scheme))
                .unwrap_or("http");
            let config = config
                .with_data_dir(paths.data_dir.clone())
                .with_link_scheme(scheme);
            let origin = config
                .public_base()
                .unwrap_or("request Host or relative link")
                .to_owned();
            match bot_vm_ops::review::ReviewService::open(config) {
                Ok(service) => {
                    eprintln!(
                        "review packs: {origin} local registry {} (capability tokens are never logged)",
                        database.display()
                    );
                    service
                }
                Err(message) => {
                    eprintln!("review packs unavailable: {message}");
                    bot_vm_ops::review::ReviewService::unconfigured(message)
                }
            }
        }
        Err(message) => {
            eprintln!("review packs unavailable: {message}");
            bot_vm_ops::review::ReviewService::unconfigured(message)
        }
    }
}

fn parse_trusted_proxies(values: &[String]) -> Result<Vec<std::net::IpAddr>> {
    let mut proxies = Vec::new();
    for value in values {
        for part in value.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            proxies.push(
                part.parse()
                    .with_context(|| format!("invalid --trusted-proxy address {part}"))?,
            );
        }
    }
    if let Ok(extra) = std::env::var("BOT_TRUSTED_PROXY") {
        for part in extra.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            proxies.push(
                part.parse()
                    .with_context(|| format!("invalid BOT_TRUSTED_PROXY address {part}"))?,
            );
        }
    }
    proxies.sort();
    proxies.dedup();
    Ok(proxies)
}

fn browser_origin(value: &str) -> Result<String> {
    let url = reqwest::Url::parse(value).context("invalid browser origin")?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "web origin must be an HTTP(S) origin without credentials, path or query"
    );
    Ok(url.origin().ascii_serialization())
}

fn output_json<T: serde::Serialize>(value: &T) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}

fn output_doctor(report: &DoctorReport) {
    println!("bot-vm-ops v{}: {}", report.version, report.status.as_str());
    for check in &report.checks {
        println!(
            "{}: {} — {}",
            check.id,
            check.status.as_str(),
            check.evidence
        );
        println!("  recommendation: {}", check.recommendation);
    }
}

fn percent(value: Option<f32>) -> String {
    value.map_or_else(|| "warming up".into(), |value| format!("{value:.1}%"))
}
fn mib(value: u64) -> f64 {
    value as f64 / 1_048_576.0
}
fn optional_mib(value: Option<u64>) -> String {
    value.map_or_else(
        || "unavailable".into(),
        |value| format!("{:.1}", mib(value)),
    )
}
fn printable(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(40)
        .collect()
}

fn output_system(value: &SystemMetrics) {
    println!(
        "{} / {} | {} CPUs | scope: {}",
        value.platform, value.architecture, value.cpu_count, value.scope
    );
    println!("CPU: {}", percent(value.cpu_percent));
    println!(
        "Memory: {} / {} MiB (available {} MiB)",
        optional_mib(value.memory_used_bytes),
        optional_mib(value.memory_total_bytes),
        optional_mib(value.memory_available_bytes)
    );
    println!(
        "Swap: {} / {} MiB",
        optional_mib(value.swap_used_bytes),
        optional_mib(value.swap_total_bytes)
    );
    println!(
        "Load: {:.2} {:.2} {:.2}",
        value.load_average[0], value.load_average[1], value.load_average[2]
    );
    for disk in value.disks.iter() {
        println!(
            "Disk {}: {} / {} MiB available",
            printable(&disk.mount_point),
            optional_mib(disk.available_bytes),
            optional_mib(disk.total_bytes)
        );
    }
    for network in &value.networks {
        let rate = |value: Option<f64>| {
            value.map_or_else(
                || "warming up".into(),
                |value| format!("{:.1} KiB/s", value / 1024.0),
            )
        };
        println!(
            "Network {}: RX {} / TX {}",
            printable(&network.name),
            rate(network.received_bytes_per_second),
            rate(network.transmitted_bytes_per_second)
        );
    }
}

fn output_processes(value: &ProcessList) {
    println!(
        "{:>7} {:>7} {:>12} {:>12} NAME",
        "PID", "PPID", "CPU", "RSS MiB"
    );
    for process in &value.processes {
        println!(
            "{:>7} {:>7} {:>12} {:>12.1} {}",
            process.pid,
            process
                .parent_pid
                .map_or_else(|| "-".into(), |pid| pid.to_string()),
            percent(process.cpu_percent),
            mib(process.rss_bytes),
            printable(&process.name)
        );
    }
    println!(
        "{} matched / {} cached / {} visible; sampled_at={}{}",
        value.matched_count,
        value.cached_count,
        value.total_visible,
        value.sampled_at_unix_ms,
        if value.cache_truncated {
            " (cache truncated to largest RSS processes)"
        } else {
            ""
        }
    );
}

/// Run the `roots` subcommand: list, add, or remove authorized folder roots.
/// Only the local CLI may mutate roots; the running service is signaled to reload.
async fn run_roots(command: &RootsCommand, cli: &Cli) -> Result<()> {
    let paths = RuntimePaths::resolve(RuntimePathOptions {
        config_dir: cli.config_dir.clone(),
        ..RuntimePathOptions::default()
    })?;
    let config_dir = paths.config_dir.clone();
    let mut doc = roots::RootsDocument::load(&config_dir)?;

    match command {
        RootsCommand::List => {
            if cli.json {
                output_json(&Response::new(&doc))?;
            } else if doc.roots.is_empty() {
                println!("No authorized roots configured.");
            } else {
                println!(
                    "{:<16} {:<8} {:<12} {:<12} PATH",
                    "ID", "MODE", "PURPOSE", "ADDED BY"
                );
                for root in &doc.roots {
                    let mode = match root.mode {
                        RootMode::ReadOnly => "ro",
                        RootMode::ReadWrite => "rw",
                    };
                    let purposes: Vec<&str> = root
                        .purposes
                        .iter()
                        .map(|p| match p {
                            RootPurpose::Files => "files",
                            RootPurpose::GrokAgents => "grok-agents",
                        })
                        .collect();
                    println!(
                        "{:<16} {:<8} {:<12} {:<12} {}",
                        root.id,
                        mode,
                        purposes.join(","),
                        root.added_by,
                        root.path.display()
                    );
                }
            }
        }
        RootsCommand::Add {
            path,
            mode,
            purpose,
            label,
        } => {
            let canonical = roots::validate_root_path(path)?;
            let id = roots::root_id(&canonical);
            let root = RootConfig {
                id: id.clone(),
                path: canonical.clone(),
                label: label.clone().unwrap_or_else(|| {
                    canonical
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("root")
                        .to_owned()
                }),
                mode: match mode {
                    bot_vm_ops::cli::RootsMode::ReadOnly => RootMode::ReadOnly,
                    bot_vm_ops::cli::RootsMode::ReadWrite => RootMode::ReadWrite,
                },
                purposes: std::collections::HashSet::from([match purpose {
                    bot_vm_ops::cli::RootsPurpose::Files => RootPurpose::Files,
                    bot_vm_ops::cli::RootsPurpose::GrokAgents => RootPurpose::GrokAgents,
                }]),
                added_at_unix_ms: bot_vm_ops::model::unix_ms(),
                added_by: "cli".into(),
            };
            doc.add(root)?;
            doc.save(&config_dir)?;
            audit_cli_roots_change(&paths, "roots_add", &id, &canonical, "success").await;
            if let Err(error) = roots::signal_reload(&config_dir) {
                eprintln!("warning: could not signal running service to reload: {error}");
            }
            if cli.json {
                output_json(&Response::new(&doc))?;
            } else {
                println!("Added root {} ({})", id, canonical.display());
            }
        }
        RootsCommand::Remove { id } => {
            // Locked entries (startup/builtin) cannot be removed via the CLI.
            if let Some(root) = doc.get(id) {
                anyhow::ensure!(
                    root.added_by == "cli",
                    "root {id} is managed by {} and cannot be removed",
                    root.added_by
                );
            }
            let removed = doc.remove(id);
            anyhow::ensure!(removed, "root not found: {id}");
            doc.save(&config_dir)?;
            audit_cli_roots_change(
                &paths,
                "roots_remove",
                id,
                std::path::Path::new(id),
                "success",
            )
            .await;
            if let Err(error) = roots::signal_reload(&config_dir) {
                eprintln!("warning: could not signal running service to reload: {error}");
            }
            if cli.json {
                output_json(&Response::new(&doc))?;
            } else {
                println!("Removed root {id}");
            }
        }
    }
    Ok(())
}

/// Best-effort audit of a CLI roots change. Audit failures never block the
/// local mutation, which is already persisted to roots.json.
async fn audit_cli_roots_change(
    paths: &RuntimePaths,
    operation: &str,
    root_id: &str,
    root_path: &std::path::Path,
    outcome: &str,
) {
    let history = match HistoryHandle::start(HistoryConfig {
        path: paths.history_db.clone(),
        retention_days: 30,
    })
    .await
    {
        Ok(history) => history,
        Err(error) => {
            eprintln!("warning: cannot open history for roots audit: {error}");
            return;
        }
    };
    if let Err(error) =
        roots::audit_roots_change(&history.service, operation, root_id, root_path, outcome)
    {
        eprintln!("warning: cannot record roots audit: {error}");
    }
    if let Err(error) = history.stop().await {
        eprintln!("warning: cannot stop history audit writer: {error}");
    }
}
