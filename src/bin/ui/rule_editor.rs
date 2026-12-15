use super::*;
use affinity::rules::{self, Config, Rule};

pub(super) fn ranges(cpus: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut iter = cpus.iter().copied().peekable();
    while let Some(first) = iter.next() {
        let mut last = first;
        while iter.peek().is_some_and(|&n| n == last.saturating_add(1)) {
            last = iter.next().unwrap();
        }
        parts.push(if first == last {
            first.to_string()
        } else {
            format!("{first}–{last}")
        });
    }
    parts.join(", ")
}

impl AppView {
    fn update_rules(&mut self, edit: impl FnOnce(&mut Config), msg: &str) {
        let result = rules::load().and_then(|mut cfg| {
            edit(&mut cfg);
            rules::save(&cfg)
        });
        match result {
            Ok(()) => self.note(msg),
            Err(e) => self.note(format!("{e:#}")),
        }
    }

    pub(super) fn rule_button(&self, p: &Process, patch: &Settings, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let name = p.name.to_lowercase();
        let settings = if *patch != Settings::default() {
            patch.clone()
        } else {
            Settings {
                affinity: self.edit.affinity.clone(),
                cpu_sets: self.edit.cpu_sets.clone(),
                priority: self.edit.priority.clone(),
                ..Default::default()
            }
        };
        let mut body = col()
            .gap(px(5.))
            .child(line(c))
            .child(title("Launch rule"))
            .child(muted(format!("Apply to every instance of {name}."), c))
            .child(muted(summary(&settings), c));
        let existing = rules::load()
            .ok()
            .is_some_and(|r| r.apps.contains_key(&name));
        body = body.child(row().child(self.btn(
            "save-rule",
            if existing {
                "Replace launch rule"
            } else {
                "Save launch rule"
            },
            false,
            cx,
            move |v, _, _| {
                let enabled = rules::load().is_ok_and(|config| config.enabled);
                v.update_rules(
                    |cfg| {
                        cfg.apps.insert(
                            name.clone(),
                            Rule {
                                enabled: true,
                                settings: settings.clone(),
                            },
                        );
                    },
                    if enabled {
                        "Launch rule saved."
                    } else {
                        "Launch rule saved. Enable rules on the Rules page to run it."
                    },
                );
            },
        )));
        body
    }

    pub(super) fn rule_list(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut body = col().max_w(px(950.)).gap(px(10.));
        let config = match rules::load() {
            Ok(x) => x,
            Err(e) => return body.child(format!("Cannot load rules: {e:#}")),
        };
        let enabled = config.enabled;
        body=body.child(row().child(title(format!("Launch rules  ({})",config.apps.len())).text_size(px(17.))).child(spacer())
           .child(self.btn("rules-switch",if enabled{"Rules on"}else{"Rules off"},enabled,cx,move|v,_,_|{
               v.update_rules(|cfg|cfg.enabled = !enabled,if enabled{"Rules paused. Current process settings stay in place."}else{"Launch rules enabled."});
           })))
           .child(muted("Rules apply to matching programs at startup and when they open. Keep Affinity in the tray to run them.",c))
           .child(muted("To change a rule, select a process, edit its settings and use Replace launch rule. Disabling a rule leaves running processes unchanged.",c));
        let status = rules::status().unwrap_or_default();
        for (i, (name, rule)) in config.apps.into_iter().enumerate() {
            let toggle_name = name.clone();
            let on = rule.enabled;
            let mut info = col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(title(name.clone()))
                .child(muted(summary(&rule.settings), c));
            let matches: Vec<_> = status
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["name"].as_str() == Some(&name))
                .collect();
            if !matches.is_empty() {
                let mut counts = std::collections::BTreeMap::new();
                for m in matches {
                    *counts
                        .entry(m["outcome"].as_str().unwrap_or("Unknown"))
                        .or_insert(0usize) += 1;
                }
                for (outcome, count) in counts {
                    info = info.child(muted(format!("{count} × {outcome}"), c));
                }
            }
            body = body.child(line(c)).child(
                row()
                    .gap(px(8.))
                    .child(info)
                    .child(self.btn(
                        ("rule", i),
                        if on { "On" } else { "Off" },
                        on,
                        cx,
                        move |v, _, _| {
                            v.update_rules(
                                |cfg| {
                                    if let Some(current) = cfg.apps.get_mut(&toggle_name) {
                                        current.enabled = !on;
                                    }
                                },
                                "Rule updated.",
                            )
                        },
                    ))
                    .child(
                        self.btn(("delete-rule", i), "Remove", false, cx, move |v, _, _| {
                            v.update_rules(
                                |cfg| {
                                    cfg.apps.remove(&name);
                                },
                                "Rule removed.",
                            )
                        }),
                    ),
            );
        }
        body
    }
}
#[cfg(test)]
#[core::prelude::v1::test]
fn format_cpu_groups() {
    assert_eq!(ranges(&[0, 1, 2, 4, 7, 8]), "0–2, 4, 7–8");
}
