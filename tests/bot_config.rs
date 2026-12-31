use bot_vm_ops::{
    bot::{
        AdapterCapabilities, BotAdapter, BotConfigError, BotDefinition, BotId, BotMatchConditions,
        BotRegistry, CapabilityStatus,
    },
    files::FileService,
};
use std::fs;
use tempfile::tempdir;

fn supported() -> CapabilityStatus {
    CapabilityStatus::Supported
}

fn definition(id: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).unwrap(),
        name: format!("Bot {id}"),
        adapter_kind: "generic".into(),
        working_dir: "bots/alpha".into(),
        log_root: Some("bots/logs".into()),
        match_conditions: BotMatchConditions {
            process_name: Some("grokbot".into()),
            systemd_unit: Some("grokbot.service".into()),
            cgroup: None,
            env: Default::default(),
        },
        capabilities: AdapterCapabilities {
            process_discovery: supported(),
            resource_usage: supported(),
            logs: CapabilityStatus::Unsupported {
                reason: "No log source is configured".into(),
            },
            diagnostics: CapabilityStatus::Unsupported {
                reason: "Diagnostics are not implemented for this adapter".into(),
            },
        },
    }
}

struct ExampleAdapter;

impl BotAdapter for ExampleAdapter {
    fn kind(&self) -> &'static str {
        "generic"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities::unsupported_all("Capability is not implemented")
    }
}

#[test]
fn registry_json_round_trip_preserves_bot_ids_across_restart() {
    let mut before_restart = BotRegistry::default();
    before_restart.insert(definition("worker-1")).unwrap();
    let encoded = before_restart.to_json().unwrap();
    drop(before_restart);

    let after_restart = BotRegistry::from_json(&encoded).unwrap();
    let id = BotId::new("worker-1").unwrap();
    let restored = after_restart.get(&id).unwrap();
    assert_eq!(restored.id, id);
    assert_eq!(restored, &definition("worker-1"));
}

#[test]
fn duplicate_and_conflicting_ids_are_rejected() {
    let original = definition("stable-bot");
    let mut registry = BotRegistry::new(vec![original.clone()]).unwrap();
    assert_eq!(
        registry.insert(original.clone()).unwrap_err(),
        BotConfigError::DuplicateId(original.id.clone())
    );

    let mut conflict = original.clone();
    conflict.name = "Different Bot".into();
    assert_eq!(
        registry.insert(conflict).unwrap_err(),
        BotConfigError::ConflictingId(original.id.clone())
    );

    let duplicated_json = format!(
        r#"{{"bots":[{encoded},{encoded}]}}"#,
        encoded = serde_json::to_string(&original).unwrap()
    );
    assert!(matches!(
        BotRegistry::from_json(&duplicated_json),
        Err(BotConfigError::InvalidJson(_))
    ));

    let mut conflicting = original.clone();
    conflicting.name = "Another Bot".into();
    let conflicting_json = format!(
        r#"{{"bots":[{first},{second}]}}"#,
        first = serde_json::to_string(&original).unwrap(),
        second = serde_json::to_string(&conflicting).unwrap()
    );
    assert!(matches!(
        BotRegistry::from_json(&conflicting_json),
        Err(BotConfigError::InvalidJson(_))
    ));
}

#[test]
fn unsupported_capabilities_are_explicit_and_reasoned() {
    let adapter = ExampleAdapter;
    assert_eq!(adapter.kind(), "generic");
    let declaration = adapter.capabilities();
    assert!(matches!(
        declaration.logs,
        CapabilityStatus::Unsupported { ref reason } if !reason.is_empty()
    ));

    let mut invalid = definition("bad-capability");
    invalid.capabilities.logs = CapabilityStatus::Unsupported { reason: "".into() };
    assert_eq!(
        BotRegistry::new(vec![invalid]).unwrap_err(),
        BotConfigError::InvalidField("capabilities.logs")
    );

    let mut missing = serde_json::to_value(definition("missing-capability")).unwrap();
    missing["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("logs");
    let missing = serde_json::json!({ "bots": [missing] }).to_string();
    assert!(matches!(
        BotRegistry::from_json(&missing),
        Err(BotConfigError::InvalidJson(_))
    ));
}

#[test]
fn registry_and_field_limits_are_enforced() {
    let too_many = (0..=bot_vm_ops::bot::config::MAX_BOTS)
        .map(|index| definition(&format!("bot-{index}")))
        .collect();
    assert_eq!(
        BotRegistry::new(too_many).unwrap_err(),
        BotConfigError::TooManyBots
    );

    let mut long_name = definition("long-name");
    long_name.name = "x".repeat(129);
    assert_eq!(
        BotRegistry::new(vec![long_name]).unwrap_err(),
        BotConfigError::InvalidField("name")
    );

    assert_eq!(
        BotRegistry::from_json(&" ".repeat(bot_vm_ops::bot::config::MAX_REGISTRY_BYTES + 1))
            .unwrap_err(),
        BotConfigError::RegistryTooLarge
    );
}

#[test]
fn env_match_conditions_are_bounded_and_validated() {
    use std::collections::HashMap;

    let mut env_definition = definition("env-bot");
    env_definition.match_conditions.env = HashMap::from([("DISPLAY".into(), ":12".into())]);
    let registry = BotRegistry::new(vec![env_definition]).unwrap();
    let encoded = registry.to_json().unwrap();
    assert!(encoded.contains(r#""env":{"DISPLAY":":12"}"#));
    let restored = BotRegistry::from_json(&encoded).unwrap();
    assert_eq!(registry, restored);

    // Missing env defaults to empty, keeping old configs readable.
    let legacy = serde_json::json!({
        "bots": [{
            "id": "legacy-bot",
            "name": "Legacy",
            "adapter_kind": "generic",
            "working_dir": "",
            "match_conditions": {"process_name": "worker"},
            "capabilities": {
                "process_discovery": {"status": "supported"},
                "resource_usage": {"status": "supported"},
                "logs": {"status": "unsupported", "reason": "none"},
                "diagnostics": {"status": "unsupported", "reason": "none"}
            }
        }]
    })
    .to_string();
    let legacy = BotRegistry::from_json(&legacy).unwrap();
    assert!(legacy.bots()[0].match_conditions.env.is_empty());

    for (key, value) in [
        ("", ":1"),                    // empty key
        ("1DISPLAY", ":1"),            // leading digit
        ("DISPLAY NAME", ":1"),        // invalid character
        (&"K".repeat(65), ":1"),       // key too long
        ("DISPLAY", ""),               // empty value
        ("DISPLAY", &"v".repeat(257)), // value too long
        ("DISPLAY", " :1"),            // untrimmed value
    ] {
        let mut invalid = definition("env-invalid");
        invalid.match_conditions.env = HashMap::from([(key.to_owned(), value.to_owned())]);
        assert_eq!(
            BotRegistry::new(vec![invalid]).unwrap_err(),
            BotConfigError::InvalidField("match_conditions.env"),
            "{key}={value}"
        );
    }

    let mut too_many = definition("env-too-many");
    too_many.match_conditions.env = (0..=8)
        .map(|index| (format!("KEY_{index}"), format!("value-{index}")))
        .collect();
    assert_eq!(
        BotRegistry::new(vec![too_many]).unwrap_err(),
        BotConfigError::InvalidField("match_conditions.env")
    );
}

#[test]
fn work_and_log_paths_use_authorized_root_and_reject_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().unwrap();
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("bots/alpha")).unwrap();
    fs::create_dir_all(root.join("bots/logs")).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    let files = FileService::open(&root, &temp.path().join("audit"), &[]).unwrap();

    let authorized = BotRegistry::new(vec![definition("authorized")]).unwrap();
    authorized.validate_file_authority(&files).unwrap();

    let mut outside_root = definition("outside-root");
    outside_root.working_dir = "../outside".into();
    assert_eq!(
        outside_root.validate_file_authority(&files).unwrap_err(),
        BotConfigError::PathNotAuthorized("working_dir")
    );

    let mut symlink_workdir = definition("symlink-workdir");
    symlink_workdir.working_dir = "escape".into();
    assert_eq!(
        symlink_workdir.validate_file_authority(&files).unwrap_err(),
        BotConfigError::PathNotAuthorized("working_dir")
    );

    let mut symlink_logs = definition("symlink-logs");
    symlink_logs.log_root = Some("escape".into());
    assert_eq!(
        symlink_logs.validate_file_authority(&files).unwrap_err(),
        BotConfigError::PathNotAuthorized("log_root")
    );
}
