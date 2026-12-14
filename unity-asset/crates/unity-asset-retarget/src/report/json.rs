//! The report as one stable JSON document: the machine-readable acceptance artifact.

use super::Report;
use crate::check::CheckSummary;
use serde_json::{json, Value};

impl Report {
    /// The report as a stable JSON document.
    pub fn to_json(&self) -> Value {
        let rules: Vec<Value> = self
            .rules
            .iter()
            .map(|r| {
                json!({
                    "classId": r.class_id,
                    "class": r.class,
                    "field": r.path,
                    "kind": r.kind,
                    "action": r.action,
                    "default": r.default,
                    "lossy": r.lossy,
                    "verified": r.verified,
                    "note": r.note,
                    "hits": r.hits,
                    "lostHits": r.lost_hits,
                })
            })
            .collect();
        let dropped: Vec<Value> = self
            .rules
            .iter()
            .filter(|r| r.hits > 0 && matches!(r.kind, "drop" | "retype"))
            .map(|r| {
                json!({
                    "class": r.class, "classId": r.class_id, "field": r.path,
                    "detail": r.action, "lossy": r.lossy, "verified": r.verified,
                    "hits": r.hits, "lostHits": r.lost_hits,
                })
            })
            .collect();
        let meaning: Vec<Value> = self
            .rules
            .iter()
            .filter(|r| r.hits > 0 && r.lossy && !matches!(r.kind, "drop" | "retype"))
            .map(|r| {
                json!({
                    "class": r.class, "classId": r.class_id, "field": r.path,
                    "detail": r.action, "lossy": r.lossy, "verified": r.verified,
                    "hits": r.hits, "lostHits": r.lost_hits,
                })
            })
            .collect();
        let classes: Vec<Value> = self
            .classes
            .iter()
            .map(|(id, name, n)| json!({"classId": id, "class": name, "objects": n}))
            .collect();
        json!({
            "tool": "unity-asset retarget",
            "from": self.from.label(),
            "to": self.to.label(),
            "input": self.input,
            "output": self.output,
            "alreadyAtTarget": self.already_at_target,
            "container": {
                "unityFsVersion": {"before": self.container.before.unity_fs, "after": self.container.after.unity_fs},
                "flags": {"before": self.container.before.flags, "after": self.container.after.flags},
                "flagsHex": {
                    "before": format!("0x{:x}", self.container.before.flags),
                    "after": format!("0x{:x}", self.container.after.flags),
                },
                "serializedVersion": {"before": self.container.before.serialized, "after": self.container.after.serialized},
                "unityVersion": {"before": self.container.before.unity_version, "after": self.container.after.unity_version},
            },
            "objects": {
                "files": self.files,
                "total": self.objects,
                "converted": self.converted,
                "typeTreesReplaced": self.types_replaced,
                "classes": classes,
                "unconvertible": self.rules.iter()
                    .filter(|r| r.class == "Shader")
                    .map(|r| r.class)
                    .collect::<Vec<_>>(),
            },
            "rules": rules,
            "dropped": dropped,
            "changedMeaning": meaning,
            "warnings": self.warnings,
            "lossy": self.lossy(),
            "selfCheck": self.self_check.as_ref().map(CheckSummary::to_json),
        })
    }
}
