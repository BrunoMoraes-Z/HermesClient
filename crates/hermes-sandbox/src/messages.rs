//! Localizable (user-facing) messages. Fluent resources live in
//! `crates/hermes-sandbox/locales/<locale>/hermes-sandbox.ftl`.

use hermes_core::{Localize, Message};

use crate::{AppContainerStage, SandboxError, SandboxEvent};

impl Localize for SandboxEvent {
    fn message(&self) -> Message {
        match self {
            Self::ProcessCreated { pid } => Message::new("sandbox-event-process-created").arg("pid", *pid),
            Self::ChildProcessBlocked => Message::new("sandbox-event-child-process-blocked"),
            Self::ProcessExited { pid } => Message::new("sandbox-event-process-exited").arg("pid", *pid),
            Self::AbnormalExit { pid } => Message::new("sandbox-event-abnormal-exit").arg("pid", *pid),
            Self::MemoryLimitExceeded { pid } => Message::new("sandbox-event-memory-limit").arg("pid", *pid),
            Self::AllProcessesExited => Message::new("sandbox-event-all-exited"),
            Self::Other { message, pid } => {
                Message::new("sandbox-event-other").arg("code", *message).arg("pid", *pid)
            }
        }
    }
}

fn stage_id(stage: AppContainerStage) -> &'static str {
    match stage {
        AppContainerStage::Profile => "profile",
        AppContainerStage::Capabilities => "capabilities",
        AppContainerStage::CreateProcess => "create-process",
        AppContainerStage::EarlyExit => "early-exit",
    }
}

impl Localize for SandboxError {
    fn message(&self) -> Message {
        match self {
            Self::InvalidPlan(detail) => Message::new("sandbox-error-invalid-plan").arg("detail", detail.as_str()),
            Self::Unsupported(detail) => Message::new("sandbox-error-unsupported").arg("detail", detail.as_str()),
            Self::CommandLineTooLong { len } => {
                Message::new("sandbox-error-command-line-too-long").arg("length", *len as u64)
            }
            Self::Os { op, code, .. } => Message::new("sandbox-error-os").arg("operation", *op).arg("code", format!("0x{code:08X}")),
            Self::AclFailed { path, code, .. } => Message::new("sandbox-error-acl")
                .arg("path", path.display().to_string())
                .arg("code", format!("0x{code:08X}")),
            Self::AppContainerFailed { stage, profile, code, .. } => Message::new("sandbox-error-appcontainer")
                .arg("stage", stage_id(*stage))
                .arg("profile", profile.as_str())
                .arg("code", code.map(|c| format!("0x{c:08X}")).unwrap_or_else(|| "-".into())),
            Self::Io(e) => Message::new("sandbox-error-io").arg("detail", e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftl_ids(src: &str) -> std::collections::BTreeSet<String> {
        src.lines()
            .filter(|l| l.starts_with("sandbox-"))
            .filter_map(|l| l.split('=').next())
            .map(|s| s.trim().to_owned())
            .collect()
    }

    #[test]
    fn every_message_id_exists_in_both_locales() {
        let en = ftl_ids(include_str!("../locales/en-US/hermes-sandbox.ftl"));
        let pt = ftl_ids(include_str!("../locales/pt-BR/hermes-sandbox.ftl"));
        assert_eq!(en, pt, "en-US and pt-BR must define the same ids");
        let samples = [
            SandboxEvent::ProcessCreated { pid: 1 }.message(),
            SandboxEvent::ChildProcessBlocked.message(),
            SandboxEvent::ProcessExited { pid: 1 }.message(),
            SandboxEvent::AbnormalExit { pid: 1 }.message(),
            SandboxEvent::MemoryLimitExceeded { pid: 1 }.message(),
            SandboxEvent::AllProcessesExited.message(),
            SandboxEvent::Other { message: 99, pid: 1 }.message(),
            SandboxError::InvalidPlan("x".into()).message(),
            SandboxError::Unsupported("x".into()).message(),
            SandboxError::CommandLineTooLong { len: 1 }.message(),
            SandboxError::Os { op: "x", code: 1, message: "x".into() }.message(),
            SandboxError::AclFailed { path: "x".into(), code: 1, message: "x".into() }.message(),
            SandboxError::AppContainerFailed {
                stage: AppContainerStage::EarlyExit,
                profile: "p".into(),
                code: None,
                detail: "d".into(),
            }
            .message(),
            SandboxError::Io(std::io::Error::other("x")).message(),
        ];
        for m in samples {
            assert!(en.contains(&m.id), "missing Fluent id {}", m.id);
        }
    }
}
