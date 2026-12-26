//! Presentation and request binding only. The server remains the authority.
use serde_json::Value;
#[cfg(target_arch = "wasm32")]
use serde_json::json;

pub(crate) fn profile_error(status: Option<u16>, error: &str) -> &'static str {
    match (status, error) {
        (Some(401), _) => "Your session ended. Sign in again.",
        (_, "DEVELOPER REQUIRED") => "Developer access is required to create an Oracle profile.",
        (Some(403), _) => "Permission denied. Refresh your access before making changes.",
        (Some(404), _) => "Project unavailable or access removed. Refresh Projects.",
        (Some(400 | 422), _) => {
            "Invalid profile. Check the Oracle endpoint, environment and credential reference."
        }
        (_, "ACCESS CHANGED") | (Some(409), _) => {
            "Project access or configuration changed. Review current permissions and settings."
        }
        (None, _) => "Connection unavailable. Check existing profiles before submitting again.",
        _ => "Profile creation could not be confirmed. Refresh profiles before submitting again.",
    }
}

pub(crate) fn decision_record(plan: &Value) -> String {
    use crate::escape;
    let Some(decision) = plan["decision"].as_str() else {
        return String::new();
    };
    let text = |key: &str| escape(plan[key].as_str().unwrap_or("—"));
    let name = plan["decidedByName"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!("<strong>{}</strong> ", escape(name)))
        .unwrap_or_default();
    format!(
        r#"<section class="decision-record" aria-label="Decision record"><h4>Decision record</h4><p>{} · {}</p><p>Decided by: {name}<code>{}</code></p><p class="decision-reason">{}</p></section>"#,
        escape(decision),
        text("decidedAt"),
        text("decidedBy"),
        text("decisionReason")
    )
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn plan_body(validation: &Value) -> Value {
    let report = &validation["report"];
    let target = &report["target"];
    json!({"intentVersion":3,"releaseId":report["releaseId"],"assignmentId":target["assignmentId"],"expectedAssignmentRevision":target["assignmentRevision"],"targetBindingId":target["bindingId"],"expectedBindingRevision":target["bindingRevision"],"validationId":validation["id"],"expectedValidationDigest":validation["digest"]})
}

pub(crate) fn execution_status(state: &str) -> (&'static str, &'static str) {
    match state {
        "WAITING_VALIDATION" => ("Queued", "Waiting for independent worker admission."),
        "ADMITTED" => (
            "Running",
            "A protected worker owns this request. Inspect its evidence for progress.",
        ),
        "VERIFIED_SUCCESS" => (
            "Completed",
            "The worker verified execution evidence and postconditions.",
        ),
        "NOOP" => (
            "Completed · no changes",
            "The approved migrations were already applied. No SQL was dispatched.",
        ),
        "HOLD" => (
            "HOLD · investigation required",
            "The outcome requires reconciliation. Do not replay SQL or treat this as a retryable failure.",
        ),
        "CANCELLED" => ("Cancelled", "This waiting request was cancelled."),
        _ => (
            "Unknown · inspect evidence",
            "No execution outcome can be inferred from this state.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_decider_is_separate_from_assigned_reviewer() {
        let mut plan = serde_json::json!({"decidedBy":"actor-1","reviewerName":"another","decidedByName":"Đỗ <Anh>","decisionReason":"<script>"});
        assert!(decision_record(&plan).is_empty());
        plan["decision"] = "APPROVE".into();
        let copy = plan.clone();
        let html = decision_record(&plan);
        assert!(html.contains("Đỗ &lt;Anh&gt;</strong> <code>actor-1</code>"));
        assert!(!html.contains("another") && !html.contains("<script>"));
        assert_eq!(copy, plan);
        for name in [Value::Null, " ".into()] {
            plan["decidedByName"] = name;
            let html = decision_record(&plan);
            assert_eq!(html.matches("actor-1").count(), 1);
            assert!(!html.contains("<strong>"));
        }
    }

    #[test]
    fn profile_failures_do_not_blame_the_network_for_denials() {
        for (status, code, expected) in [
            (Some(401), "", "session"),
            (Some(403), "DEVELOPER REQUIRED", "Developer"),
            (Some(403), "", "Permission denied"),
            (Some(404), "", "access removed"),
            (Some(400), "", "Invalid profile"),
            (None, "", "Connection unavailable"),
        ] {
            assert!(profile_error(status, code).contains(expected));
        }
    }

    #[test]
    fn uncertain_and_unknown_execution_states_never_look_completed_or_retryable() {
        for state in ["HOLD", "FAILED", "", "future-state"] {
            let (label, explanation) = execution_status(state);
            assert!(!label.starts_with("Completed"));
            assert!(!explanation.contains("Retry this"));
        }
        assert!(execution_status("HOLD").1.contains("Do not replay"));
        assert!(execution_status("NOOP").1.contains("No SQL was dispatched"));
    }
}
