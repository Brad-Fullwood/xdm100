//! Follows the programs that record or play sound, and what they are linked to.
use anyhow::{Context, Result};
use pipewire::{self as pw, node::NodeState, types::ObjectType};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    sync::mpsc::Sender,
    thread,
    time::Duration,
};

/// A program's stream, or a microphone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub serial: String,
    /// `media.class`
    pub class: String,
    /// `node.name`
    pub name: String,
    /// `node.description`: the name people know a microphone by.
    pub description: String,
    /// `application.name`
    pub app: String,
    /// `application.process.binary`
    pub binary: String,
    pub pid: Option<u32>,
    pub running: bool,
}

impl Node {
    pub fn is_ours(&self) -> bool {
        self.app == "XDM-100" || self.name.starts_with("unify_")
    }
}

/// Every stream and device with sound in it, by PipeWire id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Programs {
    /// The registry has answered and all recording streams have reported their state.
    /// False at startup and on the empty snapshot sent when PipeWire disconnects.
    pub checked: bool,
    pub nodes: BTreeMap<u32, Node>,
    /// Link id to its output node and input node.
    pub links: BTreeMap<u32, [u32; 2]>,
}

impl Programs {
    /// The nodes that `id` gets its sound from.
    pub fn sources(&self, id: u32) -> impl Iterator<Item = &Node> {
        self.links.values().filter(move |[_, to]| *to == id).filter_map(|[from, _]| self.nodes.get(from))
    }
}

/// Send the programs now and after each change, until the receiver is gone.
pub fn follow(to: Sender<Programs>) -> Result<()> {
    thread::Builder::new()
        .name("xdm100-programs".into())
        .spawn(move || {
            loop {
                if let Err(e) = listen(&to) {
                    eprintln!("follow programs: {e:#}");
                }
                // Lost visibility is different from a checked, empty graph.
                if to.send(Programs::default()).is_err() {
                    return;
                }
                thread::sleep(Duration::from_secs(2));
            }
        })
        .context("start a thread")?;
    Ok(())
}

fn listen(to: &Sender<Programs>) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("create PipeWire MainLoop")?;
    let context = pw::context::ContextRc::new(&mainloop, None).context("create PipeWire Context")?;
    let core = context.connect_rc(None).context("connect to PipeWire")?;
    let registry = core.get_registry_rc().context("follow PipeWire programs")?;
    let programs = Rc::new(RefCell::new(Programs::default()));
    let bound = Rc::new(RefCell::new(HashMap::new()));
    let listed = Rc::new(Cell::new(false));
    let waiting = Rc::new(RefCell::new(HashSet::new()));
    let send = {
        let (to, mainloop) = (to.clone(), mainloop.downgrade());
        let (listed, waiting) = (listed.clone(), waiting.clone());
        Rc::new(move |programs: &Programs| {
            let mut snapshot = programs.clone();
            snapshot.checked = listed.get() && waiting.borrow().is_empty();
            if to.send(snapshot).is_err()
                && let Some(mainloop) = mainloop.upgrade()
            {
                mainloop.quit();
            }
        })
    };
    // A registry round trip covers the initial list, but each node binding
    // made during that round trip gets its running state separately.
    let listing = core.sync(0).context("list PipeWire programs")?;
    let _core_listener = core
        .add_listener_local()
        .done({
            let (programs, send) = (programs.clone(), send.clone());
            move |id, seq| {
                if id == pw::core::PW_ID_CORE && seq == listing {
                    listed.set(true);
                    send(&programs.borrow());
                }
            }
        })
        .error({
            let mainloop = mainloop.downgrade();
            move |id, _, _, _| {
                if id == pw::core::PW_ID_CORE
                    && let Some(mainloop) = mainloop.upgrade()
                {
                    mainloop.quit();
                }
            }
        })
        .register();
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (programs, bound, send) = (programs.clone(), bound.clone(), send.clone());
            let waiting = waiting.clone();
            let registry = registry.downgrade();
            move |global| {
                let prop = |key| global.props.and_then(|p| p.get(key)).unwrap_or_default();
                let id = global.id;
                if global.type_ == ObjectType::Link {
                    let end = |key| prop(key).parse::<u32>().ok();
                    if let (Some(from), Some(into)) = (end("link.output.node"), end("link.input.node")) {
                        let mut programs = programs.borrow_mut();
                        programs.links.insert(id, [from, into]);
                        send(&programs);
                    }
                    return;
                }
                let class = prop("media.class");
                if global.type_ != ObjectType::Node || !(class.starts_with("Stream/") || class.starts_with("Audio/")) {
                    return;
                }
                programs.borrow_mut().nodes.insert(
                    id,
                    Node {
                        serial: prop("object.serial").into(),
                        class: class.into(),
                        name: prop("node.name").into(),
                        description: prop("node.description").into(),
                        app: prop("application.name").into(),
                        ..Default::default()
                    },
                );
                if class == "Stream/Input/Audio" {
                    waiting.borrow_mut().insert(id);
                    send(&programs.borrow());
                }
                // The program's binary and process come with the node's details only.
                let Some(Ok(node)) = registry.upgrade().map(|r| r.bind::<pw::node::Node, _>(global)) else {
                    return;
                };
                let listener = node
                    .add_listener_local()
                    .info({
                        let (programs, send) = (programs.clone(), send.clone());
                        let waiting = waiting.clone();
                        move |info| {
                            let mut programs = programs.borrow_mut();
                            let mut node = programs.nodes.get(&id).cloned().unwrap_or_default();
                            // Some nodes come without their details.
                            if let Some(props) = info.props().filter(|p| p.get("object.serial").is_some()) {
                                let prop = |key| props.get(key).unwrap_or_default().to_owned();
                                node.serial = prop("object.serial");
                                node.name = prop("node.name");
                                node.description = prop("node.description");
                                node.app = prop("application.name");
                                node.binary = prop("application.process.binary");
                                node.pid = prop("application.process.id").parse().ok();
                            }
                            node.running = matches!(info.state(), NodeState::Running);
                            let first_input_state = waiting.borrow_mut().remove(&id);
                            if first_input_state || programs.nodes.get(&id) != Some(&node) {
                                programs.nodes.insert(id, node);
                                send(&programs);
                            }
                        }
                    })
                    .register();
                bound.borrow_mut().insert(id, (listener, node));
            }
        })
        .global_remove(move |id| {
            bound.borrow_mut().remove(&id);
            waiting.borrow_mut().remove(&id);
            let mut programs = programs.borrow_mut();
            if programs.nodes.remove(&id).is_some() | programs.links.remove(&id).is_some() {
                send(&programs);
            }
        })
        .register();
    mainloop.run();
    Ok(())
}
