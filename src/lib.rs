use serde::{Deserialize, Serialize};
pub mod backend;
pub mod platform;
pub mod presets;
pub mod rules;
pub mod tray;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Process {
    pub pid: u32,
    pub started: u64,
    pub name: String,
    pub path: String,
    pub cpu: f32,
    pub memory: u64,
    pub parent: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub affinity: Option<Vec<u32>>,
    pub cpu_sets: Option<Vec<u32>>,
    pub priority: Option<String>,
    pub boost: Option<bool>,
    pub eco: Option<bool>,
    pub memory_priority: Option<u32>,
    pub io_priority: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Thread {
    pub started: u64,
    pub tid: u32,
    pub priority: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Cpu {
    pub index: u32,
    pub set_id: u32,
    pub group: u16,
    pub logical: u32,
    pub core: u32,
    pub l3: u32,
    pub l3_mb: u32,
    pub numa: u32,
    pub kind: String,
    pub parked: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Topology {
    pub model: String,
    pub cpus: Vec<Cpu>,
}

impl Settings {
    pub fn undo_for(&self, patch: &Self) -> Self {
        let mut old = self.clone();
        macro_rules! field { ($($f:ident),*) => { $(if patch.$f.is_none(){old.$f=None;})* } }
        field!(
            affinity,
            cpu_sets,
            priority,
            boost,
            eco,
            memory_priority,
            io_priority
        );
        old
    }
    pub fn changes_from(&self, previous: &Self) -> Self {
        let mut patch = self.clone();
        macro_rules! field { ($($f:ident),*) => { $(if patch.$f==previous.$f {patch.$f=None;})* } }
        field!(
            affinity,
            cpu_sets,
            priority,
            boost,
            eco,
            memory_priority,
            io_priority
        );
        patch
    }
}
#[test]
fn patch_and_undo_only_touch_changed_fields() {
    let old = Settings {
        priority: Some("normal".into()),
        affinity: Some(vec![0, 1]),
        ..Default::default()
    };
    let desired = Settings {
        affinity: Some(vec![1]),
        ..old.clone()
    };
    let patch = desired.changes_from(&old);
    assert_eq!(patch.priority, None);
    assert_eq!(
        old.undo_for(&patch),
        Settings {
            affinity: old.affinity,
            ..Default::default()
        }
    );
}
