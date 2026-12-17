use renamite_history::{EditorCommand, History, NodeTree, ProjectMut};
use renamite_machine::{ClipMap, MachineMap};
use renamite_model::{Document, Node, NodeKind, Parent, PropPath, Value};

struct Fixture {
    document: Document,
    clips: ClipMap,
    clip_order: Vec<renamite_machine::ClipId>,
    machines: MachineMap,
    machine_order: Vec<renamite_machine::MachineId>,
    start_machine: Option<renamite_machine::MachineId>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            document: Document::empty(),
            clips: ClipMap::default(),
            clip_order: Vec::new(),
            machines: MachineMap::default(),
            machine_order: Vec::new(),
            start_machine: None,
        }
    }

    fn project(&mut self) -> ProjectMut<'_> {
        ProjectMut {
            document: &mut self.document,
            clips: &mut self.clips,
            clip_order: &mut self.clip_order,
            machines: &mut self.machines,
            machine_order: &mut self.machine_order,
            start_machine: &mut self.start_machine,
        }
    }
}

#[test]
fn coalesced_property_edit_undo_redo_uses_latest_value() {
    let mut fixture = Fixture::new();
    let id = fixture
        .document
        .create_node(Node::new("node", NodeKind::Group));
    let mut history = History::new();

    history.begin("opacity");
    history
        .apply(
            &mut fixture.project(),
            EditorCommand::SetStatic {
                id,
                prop: PropPath::new("opacity"),
                value: Value::F64(0.25),
            },
        )
        .unwrap();
    history
        .apply(
            &mut fixture.project(),
            EditorCommand::SetStatic {
                id,
                prop: PropPath::new("opacity"),
                value: Value::F64(0.75),
            },
        )
        .unwrap();
    history.commit();

    assert_eq!(fixture.document.nodes[id].opacity.base, 0.75);
    history.undo(&mut fixture.project()).unwrap();
    assert_eq!(fixture.document.nodes[id].opacity.base, 1.0);
    history.redo(&mut fixture.project()).unwrap();
    assert_eq!(fixture.document.nodes[id].opacity.base, 0.75);
}

#[test]
fn cancelling_structural_transaction_detaches_created_node() {
    let mut fixture = Fixture::new();
    let main = fixture.document.main;
    let mut history = History::new();
    history.begin("insert");

    let applied = history
        .apply(
            &mut fixture.project(),
            EditorCommand::InsertNode {
                parent: Parent::Comp(main),
                index: 0,
                tree: NodeTree::leaf(Node::new("inserted", NodeKind::Group)),
            },
        )
        .unwrap();
    let id = applied.created.unwrap();
    assert_eq!(fixture.document.compositions[main].children, vec![id]);

    history.cancel(&mut fixture.project()).unwrap();
    assert!(fixture.document.compositions[main].children.is_empty());
    assert!(fixture.document.nodes.contains_key(id));
}

#[test]
fn grouping_undo_restores_original_sibling_order() {
    let mut fixture = Fixture::new();
    let main = fixture.document.main;
    let a = fixture
        .document
        .create_node(Node::new("a", NodeKind::Group));
    let b = fixture
        .document
        .create_node(Node::new("b", NodeKind::Group));
    let c = fixture
        .document
        .create_node(Node::new("c", NodeKind::Group));
    let group = fixture
        .document
        .create_node(Node::new("group", NodeKind::Group));
    for id in [a, b, c, group] {
        fixture
            .document
            .attach(id, Parent::Comp(main), usize::MAX)
            .unwrap();
    }
    let original = fixture.document.compositions[main].children.clone();
    let mut history = History::new();

    history
        .apply(
            &mut fixture.project(),
            EditorCommand::GroupNodes {
                ids: vec![a, c],
                group,
            },
        )
        .unwrap();
    history.commit();
    assert_eq!(fixture.document.nodes[group].children, vec![a, c]);

    history.undo(&mut fixture.project()).unwrap();
    assert_eq!(fixture.document.compositions[main].children, original);
    history.redo(&mut fixture.project()).unwrap();
    assert_eq!(fixture.document.nodes[group].children, vec![a, c]);
}

#[test]
fn grouping_selection_undo_restores_original_sibling_order() {
    let mut fixture = Fixture::new();
    let main = fixture.document.main;
    let a = fixture
        .document
        .create_node(Node::new("a", NodeKind::Group));
    let b = fixture
        .document
        .create_node(Node::new("b", NodeKind::Group));
    let c = fixture
        .document
        .create_node(Node::new("c", NodeKind::Group));
    for id in [a, b, c] {
        fixture
            .document
            .attach(id, Parent::Comp(main), usize::MAX)
            .unwrap();
    }
    let original = fixture.document.compositions[main].children.clone();
    let mut history = History::new();

    history
        .apply(
            &mut fixture.project(),
            EditorCommand::GroupSelection {
                ids: vec![b, c],
                parent: Parent::Comp(main),
                index: 0,
                group: None,
            },
        )
        .unwrap();
    history.commit();
    history.undo(&mut fixture.project()).unwrap();
    assert_eq!(fixture.document.compositions[main].children, original);
}

#[test]
fn moving_one_clip_key_keeps_the_rest() {
    use renamite_animation::{EasingHandle, Frame, Interpolation};
    use renamite_history::ClipKeyMove;
    use renamite_machine::{Clip, Track};
    use renamite_model::KeyframeData;

    let mut fixture = Fixture::new();
    let node = fixture
        .document
        .create_node(Node::new("node", NodeKind::Group));
    let prop = PropPath::new("opacity");
    let key = |frame: i64, value: f64| KeyframeData {
        frame: Frame(frame),
        value: Value::F64(value),
        interpolation: Interpolation::Linear,
        ease_out: EasingHandle::LINEAR_OUT,
        ease_in: EasingHandle::LINEAR_IN,
    };
    let clip = fixture.clips.insert(Clip {
        name: "clip".into(),
        range: (Frame(0), Frame(20)),
        tracks: vec![Track {
            node,
            prop: prop.clone(),
            keys: vec![key(0, 0.0), key(10, 0.5), key(20, 1.0)],
        }],
        events: Vec::new(),
    });
    fixture.clip_order.push(clip);
    let frames = |fixture: &Fixture| -> Vec<i64> {
        fixture.clips[clip].tracks[0]
            .keys
            .iter()
            .map(|key| key.frame.0)
            .collect()
    };
    let mut history = History::new();

    history
        .apply(
            &mut fixture.project(),
            EditorCommand::MoveClipKeys {
                moves: vec![ClipKeyMove {
                    clip,
                    node,
                    prop,
                    from: Frame(0),
                    to: Frame(5),
                }],
            },
        )
        .unwrap();
    assert_eq!(frames(&fixture), vec![5, 10, 20]);
    history.undo(&mut fixture.project()).unwrap();
    assert_eq!(frames(&fixture), vec![0, 10, 20]);
}
