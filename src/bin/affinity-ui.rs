#![windows_subsystem = "windows"]
#[path = "ui/icons.rs"]
mod icons;
#[path = "ui/rule_editor.rs"]
mod rule_editor;
use affinity::{
    Cpu, Process, Settings, Thread, Topology, backend as api, platform as hw, presets, tray,
};
use gpui::{prelude::*, *};
use gpui_kit::component::{
    Sizable, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, collections::VecDeque, rc::Rc, time::Duration};
fn main() {
    let minimized = std::env::args_os().any(|a| a == "--minimized");
    if tray::activate_existing(minimized) {
        return;
    }
    // Start the worker independently of window and tray initialization.
    affinity::rules::start();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1130.), px(744.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    show: !minimized,
                    focus: !minimized,
                    window_min_size: Some(size(px(915.), px(560.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Affinity".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| AppView::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
type Target = (u32, u64);
#[derive(Default)]
struct Sample {
    rows: Vec<Process>,
    loads: Vec<f32>,
    total: f32,
    ram: f32,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    light: bool,
    hide_system: bool,
    interval: usize,
    to_tray: bool,
}
#[derive(Clone, Copy)]
struct Colors {
    bg: u32,
    panel: u32,
    fg: u32,
    sub: u32,
    line: u32,
    hover: u32,
    sel: u32,
    blue: u32,
}
fn palette(light: bool) -> Colors {
    if light {
        Colors {
            bg: 0xffffff,
            panel: 0xf5f6f7,
            fg: 0x202428,
            sub: 0x606974,
            line: 0xd9dde2,
            hover: 0xe9edf1,
            sel: 0xd8eaff,
            blue: 0x125ea8,
        }
    } else {
        Colors {
            bg: 0x191b1e,
            panel: 0x202226,
            fg: 0xe3e6eb,
            sub: 0x9ca5b0,
            line: 0x34383e,
            hover: 0x2a2e34,
            sel: 0x213f5d,
            blue: 0x84baff,
        }
    }
}
fn row() -> Div {
    div().flex().flex_row().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn muted(s: impl Into<SharedString>, c: Colors) -> Div {
    div()
        .text_color(rgb(c.sub))
        .text_size(px(12.))
        .child(s.into())
}
fn title(s: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(s.into())
}
fn line(c: Colors) -> Div {
    div().w_full().h(px(1.)).flex_shrink_0().bg(rgb(c.line))
}
fn spacer() -> Div {
    div().flex_1()
}
fn field(
    label: &'static str,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(label))
}
struct AppView {
    icons: icons::Icons,
    sample: Sample,
    top: Topology,
    paused: bool,
    prefs: Prefs,
    startup: bool,
    tray: Option<tray::Tray>,
    close_tray: Rc<Cell<bool>>,
    page: usize,
    query: Entity<InputState>,
    sort: usize,
    desc: bool,
    selected: Vec<Target>,
    base: Settings,
    edit: Settings,
    mode: usize,
    detail_error: String,
    message: String,
    history: VecDeque<String>,
    undo: Vec<(Target, Settings)>,
    presets: presets::Presets,
    preset_name: Entity<InputState>,
    confirm: String,
    threads: Vec<Thread>,
    thread: Option<Thread>,
    thread_mask: Entity<InputState>,
    thread_prio: i32,
    visible: Vec<usize>,
    list_scroll: UniformListScrollHandle,
}

fn identity(p: &Process) -> Target {
    (p.pid, p.started)
}
fn summary(s: &Settings) -> String {
    let mut out = vec![];
    if let Some(v) = &s.affinity {
        out.push(format!("CPUs {}", rule_editor::ranges(v)))
    }
    if let Some(v) = &s.cpu_sets {
        out.push(if v.is_empty() {
            "No preferred CPUs".to_owned()
        } else {
            format!("Preferred {}", rule_editor::ranges(v))
        })
    }
    if let Some(v) = &s.priority {
        out.push(v.clone())
    }
    if let Some(v) = s.eco {
        out.push(format!("EcoQoS {v}"))
    }
    if let Some(v) = s.boost {
        out.push(format!("Boost {v}"))
    }
    if let Some(v) = s.memory_priority {
        out.push(format!("Memory {v}"))
    }
    if let Some(v) = &s.io_priority {
        out.push(format!("I/O {v}"))
    }
    out.join("   ·   ")
}
fn cache_title(c: &Cpu) -> String {
    if c.l3_mb > 0 {
        format!("L3 group {}   ·   {} MB", c.l3, c.l3_mb)
    } else {
        format!("L3 group {}", c.l3)
    }
}

impl AppView {
    fn note(&mut self, s: impl Into<String>) {
        self.message = s.into();
        self.history.push_front(self.message.clone());
        self.history.truncate(100);
    }
    fn select(&mut self, id: Target, add: bool) {
        if !add {
            self.selected.clear()
        }
        if add && self.selected.contains(&id) {
            self.selected.retain(|p| *p != id)
        } else {
            self.selected.push(id)
        }
        self.reload();
    }
    fn reload(&mut self) {
        self.thread = None;
        self.threads.clear();
        self.confirm.clear();
        self.detail_error.clear();
        self.base = Settings::default();
        if let Some(&(pid, t)) = self.selected.first() {
            if t == 0 {
                self.detail_error = "Process details unavailable".into()
            } else {
                match api::get(pid, t) {
                    Ok(v) => self.base = v,
                    Err(e) => self.detail_error = format!("{e:#}"),
                }
            }
        }
        self.edit = self.base.clone();
    }
    fn apply(&mut self, patch: Settings) {
        let mut changes = vec![];
        let mut error = String::new();
        for &(pid, t) in &self.selected {
            let result = (|| -> anyhow::Result<()> {
                anyhow::ensure!(t != 0, "Creation time unavailable");
                let before = api::get(pid, t)?;
                let rollback = before.undo_for(&patch);
                anyhow::ensure!(
                    patch.undo_for(&rollback) == patch,
                    "Cannot read original settings for undo"
                );
                api::apply(pid, t, &patch)?;
                changes.push(((pid, t), rollback));
                Ok(())
            })();
            if let Err(e) = result {
                error = format!("PID {pid}: {e:#}");
            }
        }
        let n = changes.len();
        if n > 0 {
            self.undo = changes;
        }
        self.note(format!(
            "Applied to {n}/{} processes. {error}",
            self.selected.len()
        ));
        self.reload()
    }
    fn undo(&mut self) {
        let mut retry = vec![];
        let mut msg = "Restored previous settings".to_owned();
        for (id, s) in self.undo.drain(..) {
            if let Err(e) = api::apply(id.0, id.1, &s) {
                msg = format!("Could not restore PID {}: {e:#}", id.0);
                retry.push((id, s));
            }
        }
        self.undo = retry;
        self.note(msg);
        self.reload();
    }
    fn sort_rows(&mut self) {
        let key = self.sort;
        let desc = self.desc;
        self.sample.rows.sort_by(|a, b| {
            let c = match key {
                0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                1 => a.pid.cmp(&b.pid),
                2 => a.cpu.total_cmp(&b.cpu),
                _ => a.memory.cmp(&b.memory),
            };
            if desc { c.reverse() } else { c }
        });
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut prefs: Prefs = presets::directory()
            .ok()
            .and_then(|d| std::fs::read(d.join("preferences.json")).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        prefs.interval = prefs.interval.clamp(1, 10);
        Theme::change(
            if prefs.light {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            Some(window),
            cx,
        );
        let mut message = String::new();
        let top = hw::topology().unwrap_or_else(|e| {
            message = e.to_string();
            Topology::default()
        });
        let close_tray = Rc::new(Cell::new(prefs.to_tray));
        let hwnd = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(w)) => w.hwnd.get(),
            _ => 0,
        };
        let tray = tray::Tray::new(hwnd)
            .map_err(|e| message = e.to_string())
            .ok();
        if let Some(t) = &tray {
            let close = t.close_handler();
            let enabled = close_tray.clone();
            window.on_window_should_close(cx, move |_, _| !enabled.get() || close.should_close());
        }
        if tray.is_none() && hwnd != 0 && std::env::args_os().any(|a| a == "--minimized") {
            // Never strand a hidden app when Explorer is unavailable.
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::*;
                ShowWindowAsync(hwnd as _, SW_SHOW);
            }
        }
        let query = field("Filter processes by name or PID", window, cx);
        cx.subscribe(&query, |this, _, _: &InputEvent, cx| {
            this.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify()
        })
        .detach();
        let (jobs, requests) = std::sync::mpsc::channel::<()>();
        let (send, recv) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let mut m = api::Monitor::new();
            let mut sys = sysinfo::System::new();
            sys.refresh_cpu_usage();
            let _ = m.list();
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
            while requests.recv().is_ok() {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                let res = m.list().map(|rows| Sample {
                    rows,
                    loads: sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
                    total: sys.global_cpu_usage(),
                    ram: 100. * sys.used_memory() as f32 / sys.total_memory().max(1) as f32,
                });
                if send.send_blocking(res).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((active, delay)) = this.update(cx, |v, _| {
                    let visible = unsafe {
                        use windows_sys::Win32::UI::WindowsAndMessaging::*;
                        IsWindowVisible(hwnd as _) != 0 && IsIconic(hwnd as _) == 0
                    };
                    (!v.paused && visible, v.prefs.interval)
                }) else {
                    break;
                };
                if active {
                    if jobs.send(()).is_err() {
                        break;
                    }
                    let Ok(sample) = recv.recv().await else { break };
                    if this
                        .update(cx, |v, cx| {
                            match sample {
                                Ok(data) => {
                                    v.sample = data;
                                    v.sort_rows();
                                    if v.selected.is_empty()
                                        && let Some(p) = v
                                            .sample
                                            .rows
                                            .iter()
                                            .find(|p| p.pid == std::process::id())
                                    {
                                        v.select(identity(p), false)
                                    }
                                }
                                Err(e) => v.note(e.to_string()),
                            }
                            cx.notify()
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(if active { delay as u64 } else { 1 }))
                    .await;
            }
        })
        .detach();
        Self {
            icons: icons::Icons::new(cx),
            sample: Sample::default(),
            top,
            paused: false,
            prefs,
            startup: hw::startup().unwrap_or(false),
            tray,
            close_tray,
            page: 0,
            query,
            sort: 3,
            desc: true,
            selected: vec![],
            base: Settings::default(),
            edit: Settings::default(),
            mode: 0,
            detail_error: String::new(),
            message,
            history: VecDeque::new(),
            undo: vec![],
            presets: presets::list().unwrap_or_default(),
            preset_name: field("Preset name", window, cx),
            confirm: String::new(),
            threads: vec![],
            thread: None,
            thread_mask: field("Thread CPUs, e.g. 0–3", window, cx),
            thread_prio: 0,
            visible: vec![],
            list_scroll: UniformListScrollHandle::new(),
        }
    }
    fn colors(&self) -> Colors {
        palette(self.prefs.light)
    }
    fn btn(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        selected: bool,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = self.colors();
        row()
            .id(id)
            .px(px(9.))
            .h(px(27.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if selected { c.blue } else { c.line }))
            .bg(rgb(if selected { c.sel } else { c.panel }))
            .text_color(rgb(if selected { c.blue } else { c.fg }))
            .text_size(px(12.))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(c.hover)).border_color(rgb(c.sub)))
            .child(text.into())
            .on_click(cx.listener(move |v, _, w, cx| {
                f(v, w, cx);
                cx.notify()
            }))
    }
    fn table(&mut self, cx: &mut Context<Self>) -> Div {
        let c = self.colors();
        let q = self.query.read(cx).value().to_lowercase();
        self.visible = self
            .sample
            .rows
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                (!self.prefs.hide_system
                    || (!p.path.is_empty() && !p.path.to_lowercase().contains("\\windows\\")))
                    && (q.is_empty()
                        || p.name.to_lowercase().contains(&q)
                        || p.pid.to_string().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        let mut head = row()
            .h(px(30.))
            .px(px(14.))
            .bg(rgb(c.panel))
            .text_size(px(12.))
            .text_color(rgb(c.sub))
            .border_b_1()
            .border_color(rgb(c.line));
        for (idx, name) in ["Name", "PID", "CPU", "Memory"].iter().enumerate() {
            let sorted = self.sort == idx;
            head = head.child(
                cell(idx)
                    .id(("sort", idx))
                    .cursor_pointer()
                    .when(sorted, |d| d.text_color(rgb(c.fg)))
                    .child(format!(
                        "{name}{}",
                        if !sorted {
                            ""
                        } else if self.desc {
                            "  ↓"
                        } else {
                            "  ↑"
                        }
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.desc = if v.sort == idx { !v.desc } else { idx >= 2 };
                        v.sort = idx;
                        v.sort_rows();
                        cx.notify()
                    })),
            );
        }
        let list = uniform_list(
            "process-list",
            self.visible.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|ix| {
                        let p = v.sample.rows.get(*v.visible.get(ix)?)?;
                        let id = identity(p);
                        let on = v.selected.contains(&id);
                        let mut name = cell(0).gap(px(8.));
                        if let Some(icon) = v.icons.get(&p.path) {
                            name = name.child(img(icon).size(px(17.)).flex_shrink_0())
                        } else {
                            name = name.child(
                                div()
                                    .size(px(16.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(rgb(c.sub)),
                            )
                        }
                        Some(
                            row()
                                .id(("pid", p.pid as usize))
                                .w_full()
                                .h(px(29.))
                                .px(px(14.))
                                .bg(rgb(if on { c.sel } else { c.bg }))
                                .when(!on, |d| d.hover(move |s| s.bg(rgb(c.hover))))
                                .child(name.child(div().truncate().child(p.name.clone())))
                                .child(cell(1).text_color(rgb(c.sub)).child(p.pid.to_string()))
                                .child(
                                    cell(2)
                                        .when(p.cpu >= 2., |d| d.text_color(rgb(c.blue)))
                                        .child(format!("{:.1}%", p.cpu)),
                                )
                                .child(cell(3).child(if p.memory > 0 {
                                    format!("{:.1} MB", p.memory as f64 / 1048576.)
                                } else {
                                    "—".to_string()
                                }))
                                .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| {
                                    v.select(id, e.modifiers().control);
                                    cx.notify()
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |v, _, _, cx| {
                                        v.select(id, false);
                                        v.mode = 3;
                                        cx.notify()
                                    }),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.list_scroll)
        .flex_1()
        .min_h_0();
        col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                row()
                    .px(px(12.))
                    .h(px(48.))
                    .gap(px(12.))
                    .child(
                        div()
                            .w(px(265.))
                            .child(Input::new(&self.query).small().cleanable(true)),
                    )
                    .child(muted(
                        format!(
                            "{} process{}",
                            self.visible.len(),
                            if self.visible.len() == 1 { "" } else { "es" }
                        ),
                        c,
                    ))
                    .child(spacer())
                    .child(self.btn(
                        "pause",
                        if self.paused { "Resume" } else { "Pause" },
                        false,
                        cx,
                        |v, _, _| v.paused = !v.paused,
                    )),
            )
            .child(line(c))
            .child(head)
            .when(self.visible.is_empty(), |d| {
                d.child(div().p_4().child(muted(
                    if self.sample.rows.is_empty() {
                        "Reading processes…"
                    } else {
                        "No matches"
                    },
                    c,
                )))
            })
            .child(list)
    }

    fn core_editor(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let soft = self.mode == 1;
        let Some(selected) = (if soft {
            &self.edit.cpu_sets
        } else {
            &self.edit.affinity
        }) else {
            return col()
                .child("Unavailable for this process. Try CPU Sets on multi-group systems.");
        };
        let mut box_ = col().gap(px(12.)).child(muted(
            if soft {
                "Preferred processors. Clear to let Windows decide."
            } else {
                "Only selected processors may run this process."
            },
            c,
        ));
        let mut tools = row().flex_wrap().gap(px(5.));
        for (idx, (label, expr)) in [
            ("All", "all"),
            ("Physical", "physical"),
            ("P-cores", "p"),
            ("E-cores", "e"),
            ("Invert", "invert"),
            ("Clear", "clear"),
        ]
        .into_iter()
        .enumerate()
        {
            if matches!(expr, "p" | "e") && hw::parse_cpus(expr, &self.top).is_err() {
                continue;
            }
            tools = tools.child(self.btn(("pick", idx), label, false, cx, move |v, _, _| {
                let new = match expr {
                    "clear" => vec![],
                    "invert" => v
                        .top
                        .cpus
                        .iter()
                        .filter(|cpu| !v.mask(soft).contains(&cpu.index))
                        .map(|cpu| cpu.index)
                        .collect(),
                    _ => match hw::parse_cpus(expr, &v.top) {
                        Ok(s) => s,
                        Err(e) => {
                            v.note(e.to_string());
                            return;
                        }
                    },
                };
                *v.mask_mut(soft) = new;
            }));
        }
        box_ = box_.child(tools);
        for (group, cpus) in groups(&self.top) {
            let ids = cpus.iter().map(|p| p.index).collect::<Vec<_>>();
            let mut section = col().gap(px(6.)).child(
                row()
                    .child(title(cache_title(cpus[0])))
                    .child(spacer())
                    .child(self.btn(
                        ("group", group as usize),
                        "Select group",
                        false,
                        cx,
                        move |v, _, _| *v.mask_mut(soft) = ids.clone(),
                    )),
            );
            for chunk in cpus.chunks(8) {
                let mut cells = row().gap(px(4.));
                for cpu in chunk {
                    let n = cpu.index;
                    let on = selected.contains(&n);
                    let caption = if cpu.kind == "Standard" {
                        n.to_string()
                    } else {
                        format!("{}{}", cpu.kind, n)
                    };
                    cells = cells.child(
                        self.btn(("cpu", n as usize), caption, on, cx, move |v, _, _| {
                            let mask = v.mask_mut(soft);
                            if mask.contains(&n) {
                                mask.retain(|i| *i != n)
                            } else {
                                mask.push(n);
                                mask.sort_unstable()
                            }
                        })
                        .px_0()
                        .w(px(40.))
                        .justify_center()
                        .h(px(30.)),
                    );
                }
                section = section.child(cells);
            }
            box_ = box_.child(section);
        }
        box_ = box_.child(muted(
            format!(
                "{} of {} logical processors selected",
                selected.len(),
                self.top.cpus.len()
            ),
            c,
        ));
        if soft
            && self
                .edit
                .affinity
                .as_ref()
                .is_some_and(|a| selected.iter().any(|n| !a.contains(n)))
        {
            box_ = box_.child("Hard affinity takes precedence over conflicting CPU Sets.")
        }
        box_
    }
    fn mask(&self, soft: bool) -> &[u32] {
        if soft {
            &self.edit.cpu_sets
        } else {
            &self.edit.affinity
        }
        .as_deref()
        .unwrap_or(&[])
    }
    fn mask_mut(&mut self, soft: bool) -> &mut Vec<u32> {
        if soft {
            &mut self.edit.cpu_sets
        } else {
            &mut self.edit.affinity
        }
        .get_or_insert_default()
    }
    fn advanced(&self, id: Target, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut body = col().gap(px(10.));
        for (i, (label, value)) in [
            ("Efficiency mode (EcoQoS)", self.edit.eco),
            ("Dynamic priority boost", self.edit.boost),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(on) = value {
                body = body.child(row().child(label).child(spacer()).child(self.btn(
                    ("bool", i),
                    if on { "On" } else { "Off" },
                    on,
                    cx,
                    move |v, _, _| {
                        if i == 0 {
                            v.edit.eco = Some(!on)
                        } else {
                            v.edit.boost = Some(!on)
                        }
                    },
                )));
            }
        }
        if let Some(mem) = self.edit.memory_priority {
            let mut m = row().gap(px(4.)).child("Memory priority").child(spacer());
            for x in 1..=5 {
                m = m.child(self.btn(
                    ("mem", x as usize),
                    x.to_string(),
                    x == mem,
                    cx,
                    move |v, _, _| v.edit.memory_priority = Some(x),
                ));
            }
            body = body.child(m);
        }
        if let Some(io) = &self.edit.io_priority {
            let mut r = row().gap(px(4.)).child("I/O priority").child(spacer());
            for x in ["very-low", "low", "normal"] {
                r = r.child(self.btn(x, x, x == io, cx, move |v, _, _| {
                    v.edit.io_priority = Some(x.into())
                }));
            }
            body = body.child(r);
        }
        if self.selected.len() != 1 {
            return body;
        }
        body = body
            .child(line(c))
            .child(
                row()
                    .child(title("Threads"))
                    .child(spacer())
                    .child(
                        self.btn("threads", "Refresh threads", false, cx, move |v, _, _| {
                            match api::threads(id.0, id.1) {
                                Ok(t) => {
                                    v.threads = t;
                                    v.thread = None;
                                }
                                Err(e) => v.note(e.to_string()),
                            }
                        }),
                    ),
            );
        if let Some(t) = self.thread.clone() {
            let mut choices = row().gap(px(4.)).child("Priority").child(spacer());
            for p in -2..=2 {
                choices = choices.child(self.btn(
                    ("relative", (p + 2) as usize),
                    p.to_string(),
                    self.thread_prio == p,
                    cx,
                    move |v, _, _| v.thread_prio = p,
                ))
            }
            body = body
                .child(title(format!("TID {}", t.tid)))
                .child(choices)
                .child(Input::new(&self.thread_mask).small())
                .child(self.btn(
                    "update-thread",
                    "Apply thread settings",
                    false,
                    cx,
                    move |v, _, cx| {
                        let text = v.thread_mask.read(cx).value();
                        let cpus = (!text.is_empty())
                            .then(|| hw::parse_cpus(&text, &v.top))
                            .transpose();
                        match cpus.and_then(|m| {
                            api::thread_set(id.0, id.1, t.tid, t.started, m, Some(v.thread_prio))
                        }) {
                            Ok(_) => v.note("Thread settings applied"),
                            Err(e) => v.note(format!("{e:#}")),
                        }
                    },
                ));
        }
        for t in &self.threads {
            let t = t.clone();
            body = body.child(self.btn(
                ("tid", t.tid as usize),
                format!("TID {}     Priority {}", t.tid, t.priority),
                self.thread.as_ref().is_some_and(|p| p.tid == t.tid),
                cx,
                move |v, w, cx| {
                    v.thread = Some(t.clone());
                    v.thread_prio = t.priority.clamp(-2, 2);
                    v.thread_mask
                        .update(cx, |field, cx| field.set_value("", w, cx));
                },
            ));
        }
        body
    }
    fn process_actions(&self, p: &Process, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let id = identity(p);
        let path = p.path.clone();
        let mut body = col()
            .gap(px(12.))
            .child(muted(format!("Parent PID {}", p.parent), c))
            .child(path.clone())
            .child(
                row()
                    .gap(px(6.))
                    .child(self.btn("copy", "Copy PID", false, cx, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(id.0.to_string()))
                    }))
                    .when(!path.is_empty(), |r| {
                        r.child(self.btn(
                            "explorer",
                            "Open file location",
                            false,
                            cx,
                            move |_, _, _| {
                                let _ = std::process::Command::new("explorer.exe")
                                    .arg(format!("/select,{path}"))
                                    .spawn();
                            },
                        ))
                    }),
            );
        if self.selected.len() != 1 {
            return body.child("Select a single process to perform actions.");
        }
        for (a, title) in [
            ("suspend", "Suspend"),
            ("resume", "Resume"),
            ("end", "End process"),
        ] {
            body = body.child(self.btn(a, title, false, cx, move |v, _, _| v.confirm = a.into()));
        }
        if !self.confirm.is_empty() {
            body = body
                .child(format!(
                    "{} PID {}? Unsaved work may be lost.",
                    self.confirm, id.0
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .child(self.btn("cancel", "Cancel", false, cx, |v, _, _| v.confirm.clear()))
                        .child(self.btn("confirm", "Confirm", true, cx, move |v, _, _| {
                            match api::action(id.0, id.1, &v.confirm) {
                                Ok(_) => v.note("Process action completed"),
                                Err(e) => v.note(format!("{e:#}")),
                            }
                            v.confirm.clear();
                        })),
                )
        }
        body
    }
    fn inspector(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut pane = col()
            .w(px(394.))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(rgb(c.line))
            .bg(rgb(c.panel));
        let Some(&id) = self.selected.first() else {
            return pane.p_4().child("Select a process to inspect it.");
        };
        let Some(p) = self.sample.rows.iter().find(|p| identity(p) == id) else {
            return pane.p_4().child("Process exited. Select another process.");
        };
        let label = if self.selected.len() == 1 {
            p.name.clone()
        } else {
            format!("{} processes", self.selected.len())
        };
        pane = pane
            .child(
                row()
                    .h(px(48.))
                    .px(px(15.))
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(title(label).truncate())
                    .child(muted(format!("PID {}", p.pid), c))
                    .child(spacer())
                    .child(self.btn("read", "Reload", false, cx, |v, _, _| v.reload())),
            )
            .child(line(c));
        if !self.detail_error.is_empty() {
            return pane.child(div().p_4().child(self.detail_error.clone()));
        }
        let mut body = col().p(px(15.)).gap(px(14.));
        if self.selected.len() > 1 {
            body = body.child(muted(
                "Showing the first process. Edits apply to all selected.",
                c,
            ));
        }
        if let Some(value) = &self.edit.priority {
            let mut priority = row().gap(px(4.));
            for (i, (label, code)) in [
                ("Low", "low"),
                ("Below", "below-normal"),
                ("Normal", "normal"),
                ("Above", "above-normal"),
                ("High", "high"),
            ]
            .into_iter()
            .enumerate()
            {
                priority = priority.child(
                    self.btn(("priority", i), label, code == value, cx, move |v, _, _| {
                        v.edit.priority = Some(code.into())
                    })
                    .flex_1()
                    .justify_center(),
                );
            }
            body = body.child(
                col()
                    .gap(px(7.))
                    .child(title("CPU priority"))
                    .child(priority),
            );
            if value == "high" {
                body = body.child("High priority can affect system responsiveness.")
            }
        }
        let mut tabs = row().gap(px(13.)).border_b_1().border_color(rgb(c.line));
        for (i, label) in ["Affinity", "CPU Sets", "Advanced", "Actions"]
            .iter()
            .enumerate()
        {
            tabs = tabs.child(self.tab(i, label, false, cx));
        }
        body = body.child(tabs).child(match self.mode {
            0 | 1 => self.core_editor(cx),
            2 => self.advanced(id, cx),
            _ => self.process_actions(p, cx),
        });
        let patch = self.edit.changes_from(&self.base);
        let dirty = patch != Settings::default();
        let valid = self.edit.affinity.as_ref().is_none_or(|a| !a.is_empty());
        let pending = patch.clone();
        body = body.child(line(c)).child(
            row()
                .gap(px(7.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.preset_name).small()),
                )
                .child(self.btn("save", "Save preset", false, cx, move |v, _, cx| {
                    let data = if dirty {
                        pending.clone()
                    } else {
                        Settings {
                            affinity: v.edit.affinity.clone(),
                            cpu_sets: v.edit.cpu_sets.clone(),
                            priority: v.edit.priority.clone(),
                            ..Default::default()
                        }
                    };
                    match api::validate(&data)
                        .and_then(|_| presets::save(&v.preset_name.read(cx).value(), &data))
                    {
                        Ok(_) => v.note("Preset saved"),
                        Err(e) => v.note(e.to_string()),
                    }
                })),
        );
        if valid && self.selected.len() == 1 {
            body = body.child(self.rule_button(p, &patch, cx));
        }
        if !valid {
            body = body.child("Select at least one logical processor.")
        }
        pane.child(
            div()
                .id("edit-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
        .child(line(c))
        .child(
            row()
                .px(px(15.))
                .h(px(52.))
                .flex_shrink_0()
                .gap(px(7.))
                .child(
                    self.btn("undo", "Undo last", false, cx, |v, _, _| {
                        if !v.undo.is_empty() {
                            v.undo()
                        }
                    })
                    .when(self.undo.is_empty(), |d| d.opacity(0.45)),
                )
                .child(spacer())
                .child(
                    self.btn("discard", "Discard", false, cx, |v, _, _| {
                        v.edit = v.base.clone()
                    })
                    .when(!dirty, |d| d.opacity(0.45)),
                )
                .child(
                    self.btn("apply", "Apply changes", true, cx, move |v, _, _| {
                        if valid && dirty {
                            v.apply(patch.clone())
                        }
                    })
                    .bg(rgb(0x2068b4))
                    .text_color(rgb(0xffffff))
                    .hover(|d| d.bg(rgb(0x2a78c8)))
                    .when(!valid || !dirty, |d| d.opacity(0.45)),
                ),
        )
    }

    fn tab(&self, i: usize, label: &'static str, main: bool, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        let selected = if main { self.page == i } else { self.mode == i };
        row()
            .id((if main { "page" } else { "section" }, i))
            .h(px(if main { 39. } else { 30. }))
            .border_b_2()
            .border_color(rgb(if selected { c.blue } else { c.panel }))
            .text_color(rgb(if selected { c.fg } else { c.sub }))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(c.blue)))
            .child(label)
            .on_click(cx.listener(move |v, _, _, cx| {
                if main {
                    v.page = i;
                    if i == 2 {
                        match presets::list() {
                            Ok(p) => v.presets = p,
                            Err(e) => v.note(e.to_string()),
                        }
                    }
                    if i == 4 {
                        v.startup = hw::startup().unwrap_or(false);
                    }
                } else {
                    v.mode = i;
                    v.confirm.clear();
                }
                cx.notify();
            }))
    }
    fn topology(&self) -> Div {
        let c = self.colors();
        let mut body = col()
            .gap(px(14.))
            .child(title(self.top.model.clone()).text_size(px(17.)))
            .child(muted(
                format!(
                    "{} logical processors   /   Current utilization by physical core",
                    self.top.cpus.len()
                ),
                c,
            ));
        for (_, cpus) in groups(&self.top) {
            let first = cpus[0];
            body = body.child(line(c)).child(
                row()
                    .gap(px(20.))
                    .child(title(cache_title(first)))
                    .child(muted(
                        format!("NUMA {}   /   Processor group {}", first.numa, first.group),
                        c,
                    )),
            );
            let mut cores = std::collections::BTreeMap::new();
            for t in cpus {
                cores.entry(t.core).or_insert_with(Vec::new).push(t);
            }
            let mut grid = row().flex_wrap().gap(px(12.));
            for (core, processors) in cores {
                let desc = match processors[0].kind.as_str() {
                    "P" => "Performance",
                    "E" => "Efficiency",
                    _ => "",
                };
                let mut item = col().w(relative(0.237)).gap(px(5.)).py(px(8.)).child(
                    row()
                        .gap(px(6.))
                        .child(title(format!("Core {core}")))
                        .child(muted(desc, c)),
                );
                for p in processors {
                    let u = self
                        .sample
                        .loads
                        .get(p.index as usize)
                        .copied()
                        .unwrap_or_default()
                        .clamp(0., 100.);
                    item =
                        item.child(
                            row()
                                .gap(px(7.))
                                .child(muted(format!("CPU {}", p.index), c).w(px(45.)))
                                .child(
                                    div().w(px(95.)).h(px(6.)).bg(rgb(c.line)).child(
                                        div().h_full().bg(rgb(c.blue)).w(relative(u / 100.)),
                                    ),
                                )
                                .child(format!("{u:.0}%")),
                        );
                }
                grid = grid.child(item);
            }
            body = body.child(grid);
        }
        body
    }
    fn saved(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut body=col().gap(px(12.)).max_w(px(840.)).child(title("Presets").text_size(px(17.))).child(muted("Load settings into the editor for review. Changes take effect when you click Apply changes.",c));
        if self.presets.is_empty() {
            body = body.child("Save a preset from the process inspector to see it here.")
        }
        for (idx, (key, data)) in self.presets.iter().enumerate() {
            let key = key.clone();
            let preset = data.clone();
            body=body.child(line(c)).child(row().gap(px(9.)).child(col().gap(px(3.)).child(title(key.clone())).child(muted(summary(data),c))).child(spacer())
 .child(self.btn(("load",idx),"Load",false,cx,move|v,_,_|{
 if v.selected.is_empty(){v.note("Select a process first");return}v.reload();
 macro_rules! copy {($($k:ident),*)=>{$(if preset.$k.is_some(){v.edit.$k=preset.$k.clone();})*}}
 copy!(affinity,cpu_sets,priority,boost,eco,memory_priority,io_priority);
 v.page=0;v.mode=0;v.note("Preset loaded for review.");
 }))
 .child(self.btn(("remove",idx),"Delete",false,cx,move|v,_,_|match presets::delete(&key){Ok(_)=>{v.presets.remove(&key);},Err(e)=>v.note(e.to_string())})));
        }
        body
    }
    fn save_prefs(&mut self) {
        if let Err(e) = presets::store(
            "preferences.json",
            &serde_json::to_vec_pretty(&self.prefs).unwrap(),
        ) {
            self.note(e.to_string())
        }
    }
    fn preferences(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut body = col()
            .max_w(px(700.))
            .gap(px(13.))
            .child(title("Settings").text_size(px(17.)))
            .child(line(c));
        for (idx, (label, on)) in [
            (
                if hw::installed() {
                    "Start as administrator in the tray when I sign in"
                } else {
                    "Start in the tray when I sign in"
                },
                self.startup,
            ),
            ("Close to system tray", self.prefs.to_tray),
            ("Light appearance", self.prefs.light),
            (
                "Hide Windows and inaccessible processes",
                self.prefs.hide_system,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(
                row().child(label).child(spacer()).child(
                    self.btn(
                        ("pref", idx),
                        if on { "On" } else { "Off" },
                        on,
                        cx,
                        move |v, w, cx| {
                            match idx {
                                0 => {
                                    match hw::set_startup(!on) {
                                        Ok(_) => v.startup = !on,
                                        Err(e) => v.note(e.to_string()),
                                    }
                                    return;
                                }
                                1 => {
                                    v.prefs.to_tray = !on;
                                    v.close_tray.set(!on);
                                }
                                2 => {
                                    v.prefs.light = !on;
                                    Theme::change(
                                        if on {
                                            ThemeMode::Dark
                                        } else {
                                            ThemeMode::Light
                                        },
                                        Some(w),
                                        cx,
                                    );
                                }
                                _ => v.prefs.hide_system = !on,
                            }
                            v.save_prefs();
                        },
                    )
                    .w(px(55.))
                    .justify_center(),
                ),
            );
        }
        let mut r = row().gap(px(5.)).child("Refresh interval").child(spacer());
        for n in [1, 2, 5, 10] {
            r = r.child(self.btn(
                ("interval", n),
                format!("{n}s"),
                self.prefs.interval == n,
                cx,
                move |v, _, _| {
                    v.prefs.interval = n;
                    v.save_prefs()
                },
            ))
        }
        let path = std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("affinity.exe")
            .display()
            .to_string();
        body = body
            .child(r)
            .child(line(c))
            .child(title("Agent CLI"))
            .child(muted(path.clone(), c))
            .child(row().child(self.btn(
                "schema",
                "Copy discovery command",
                false,
                cx,
                move |v, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                        "& '{}' schema",
                        path.replace('\'', "''")
                    )));
                    v.note("Copied PowerShell command");
                },
            )))
            .child(line(c))
            .child(title("Session activity"));
        for msg in &self.history {
            body = body.child(muted(msg.clone(), c))
        }
        body
    }
}
fn cell(i: usize) -> Div {
    if i == 0 {
        row().flex_1().min_w_0().overflow_hidden()
    } else {
        row()
            .justify_end()
            .w(px([0., 65., 74., 104.][i]))
            .flex_shrink_0()
    }
}
fn groups(top: &Topology) -> std::collections::BTreeMap<u32, Vec<&Cpu>> {
    let mut map = std::collections::BTreeMap::new();
    for c in &top.cpus {
        map.entry(c.l3).or_insert_with(Vec::new).push(c);
    }
    map
}
impl Render for AppView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let mut nav = row()
            .px(px(15.))
            .gap(px(22.))
            .flex_shrink_0()
            .bg(rgb(c.panel))
            .border_b_1()
            .border_color(rgb(c.line));
        for (i, s) in ["Processes", "CPU topology", "Presets", "Rules", "Settings"]
            .into_iter()
            .enumerate()
        {
            nav = nav.child(self.tab(i, s, true, cx));
        }
        nav = nav.child(spacer()).child(muted(
            format!(
                "CPU  {:.1}%     Memory  {:.0}%",
                self.sample.total, self.sample.ram
            ),
            c,
        ));
        if self.tray.is_some() {
            nav = nav.child(self.btn("hide", "Hide to tray", false, cx, |v, _, _| {
                if let Some(t) = &v.tray {
                    t.hide()
                }
            }))
        }
        let main = if self.page == 0 {
            row()
                .flex_1()
                .min_h_0()
                .child(self.table(cx))
                .child(self.inspector(cx))
                .into_any_element()
        } else {
            div()
                .id(("page-scroll", self.page))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(24.))
                .child(match self.page {
                    1 => self.topology(),
                    2 => self.saved(cx),
                    3 => self.rule_list(cx),
                    _ => self.preferences(cx),
                })
                .into_any_element()
        };
        let status = if self.message.is_empty() {
            self.top.model.clone()
        } else {
            self.message.clone()
        };
        col()
            .size_full()
            .font_family("Segoe UI")
            .text_size(px(13.))
            .bg(rgb(c.bg))
            .text_color(rgb(c.fg))
            .child(nav)
            .child(main)
            .child(
                row()
                    .h(px(27.))
                    .px(px(14.))
                    .gap(px(12.))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(c.line))
                    .bg(rgb(c.panel))
                    .child(muted(status, c).truncate())
                    .child(spacer())
                    .child(muted(
                        if self.paused {
                            "Paused".into()
                        } else {
                            format!("Refresh  {}s", self.prefs.interval)
                        },
                        c,
                    )),
            )
    }
}
