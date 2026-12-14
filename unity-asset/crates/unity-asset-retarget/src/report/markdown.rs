//! The report as Markdown (`--report <path.md>`).

use super::{yes, Report, RuleRow};
use std::fmt::Write as _;

impl Report {
    /// The report as Markdown.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# unity-asset retarget: {} -> {}\n",
            self.from, self.to
        );
        let _ = writeln!(out, "- input: `{}`", self.input);
        let _ = writeln!(
            out,
            "- output: `{}` (new file; the input is never modified)",
            self.output
        );
        let _ = writeln!(
            out,
            "- objects: {} in {} file(s), {} converted, {} type trees replaced",
            self.objects, self.files, self.converted, self.types_replaced
        );
        let _ = writeln!(out, "- lossy: {}", if self.lossy() { "yes" } else { "no" });
        let _ = writeln!(out, "- warnings: {}\n", self.warnings.len());

        let _ = writeln!(out, "## Container\n");
        let _ = writeln!(out, "| field | before | after |");
        let _ = writeln!(out, "|---|---|---|");
        let b = &self.container.before;
        let a = &self.container.after;
        let _ = writeln!(out, "| UnityFS format | {} | {} |", b.unity_fs, a.unity_fs);
        let _ = writeln!(out, "| flags | 0x{:x} | 0x{:x} |", b.flags, a.flags);
        let _ = writeln!(
            out,
            "| SerializedFile version | {} | {} |",
            b.serialized, a.serialized
        );
        let _ = writeln!(
            out,
            "| unityVersion | `{}` | `{}` |\n",
            b.unity_version, a.unity_version
        );

        if !self.warnings.is_empty() {
            let _ = writeln!(out, "## Warnings\n");
            for w in &self.warnings {
                let _ = writeln!(out, "- {w}");
            }
            let _ = writeln!(out);
        }

        if self.rules.is_empty() && self.from != self.to {
            let _ = writeln!(out, "## Rule table ({} -> {})\n", self.from, self.to);
            let _ = writeln!(
                out,
                "No value rule was measured for this step: every class measured in a real {} \
                 bundle has a type tree byte-identical to its {} one, and its objects \
                 re-encode to the same bytes. Only the engine string, the SerializedFile \
                 version and the container header change. Classes without a measured tree \
                 are listed under warnings and under `unknown` in the check.\n",
                self.to, self.from
            );
        }
        let _ = writeln!(out, "## Rule table ({} -> {})\n", self.from, self.to);
        let _ = writeln!(out, "`hits` = objects the rule touched in this run, `lost` = objects where it actually discarded or changed a value.\n");
        let mut class: i32 = -1;
        for row in &self.rules {
            if row.class_id != class {
                class = row.class_id;
                let _ = writeln!(out, "### {} ({})\n", row.class, row.class_id);
                let _ = writeln!(
                    out,
                    "| field | action | default / mapping | lossy | verified | hits | lost |"
                );
                let _ = writeln!(out, "|---|---|---|---|---|---|---|");
            }
            let field = if row.path.is_empty() {
                "(node)"
            } else {
                row.path
            };
            let _ = writeln!(
                out,
                "| `{field}` | {} | {} | {} | {} | {} | {} |",
                row.action.replace('|', "\\|"),
                if row.default.is_empty() {
                    "-".to_owned()
                } else {
                    row.default.replace('|', "\\|")
                },
                yes(row.lossy),
                yes(row.verified),
                row.hits,
                row.lost_hits
            );
        }
        let _ = writeln!(out);

        let dropped: Vec<&RuleRow> = self.lost_rules().collect();
        let _ = writeln!(out, "## Dropped or changed in this run\n");
        if dropped.is_empty() {
            let _ = writeln!(out, "Nothing was lost.\n");
        } else {
            let _ = writeln!(
                out,
                "| class | field | action | lossy by rule | verified | objects |"
            );
            let _ = writeln!(out, "|---|---|---|---|---|---|");
            for r in dropped {
                let field = if r.path.is_empty() { "(node)" } else { r.path };
                let _ = writeln!(
                    out,
                    "| {} | `{field}` | {} | {} | {} | {} |",
                    r.class,
                    r.action.replace('|', "\\|"),
                    yes(r.lossy),
                    yes(r.verified),
                    r.lost_hits
                );
            }
            let _ = writeln!(out);
        }

        if let Some(check) = &self.self_check {
            let _ = writeln!(out, "## Self-check of the written file\n");
            let _ = writeln!(out, "- ok: {}", check.ok);
            let _ = writeln!(out, "- objects checked: {}", check.checked);
            let _ = writeln!(
                out,
                "- objects skipped (no measured tree): {}",
                check.skipped
            );
            for p in &check.problems {
                let _ = writeln!(out, "- {} ({}): {}", p.class, p.class_id, p.problem);
            }
            let _ = writeln!(out);
        }
        out
    }
}
