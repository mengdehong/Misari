use proptest::prelude::*;
use proptest_derive::Arbitrary;

use super::*;

fn create_thumbnail() -> Thumbnail {
    Thumbnail {
        id: MappedId::next(),
        timestamp: None,
        on_current_output: false,
        on_current_workspace: false,
        app_id: None,
        size: Size::new(100, 100),
        clock: Clock::with_time(Duration::ZERO),
        config: niri_config::MruPreviews::default(),
        open_animation: None,
        move_animation: None,
        title_texture: Default::default(),
        background: RefCell::new(FocusRing::new(Default::default())),
        border: RefCell::new(FocusRing::new(Default::default())),
    }
}

#[test]
fn remove_last_window_out_of_two() {
    let ops = [Op::Backward, Op::Remove(1)];

    let thumbnails = vec![create_thumbnail(), create_thumbnail()];
    let current_id = thumbnails.first().map(|t| t.id);
    let mut mru = WindowMru {
        thumbnails,
        workspace_rows: Vec::new(),
        current_id,
        scope: MruScope::All,
        app_id_filter: None,
    };

    check_ops(&mut mru, &ops);
}

fn workspace_row(label: &str, windows: Vec<MappedId>) -> WorkspaceRow {
    WorkspaceRow {
        label: label.to_owned(),
        texture: Default::default(),
        windows,
        on_current_workspace: false,
    }
}

#[test]
fn workspace_layout_keeps_visual_order_separate_from_mru_order() {
    let mut first = create_thumbnail();
    let second = create_thumbnail();
    let mut third = create_thumbnail();
    first.app_id = Some("app".into());
    third.app_id = Some("app".into());
    let (a, b, c) = (first.id, second.id, third.id);
    let mut mru = WindowMru {
        thumbnails: vec![third, second, first],
        workspace_rows: vec![
            workspace_row("Work", vec![a, b]),
            workspace_row("Workspace 2", vec![c]),
        ],
        current_id: Some(c),
        scope: MruScope::All,
        app_id_filter: None,
    };

    let size = Size::new(1280., 720.);
    let coords = |mru: &WindowMru| {
        let layout = WorkspaceLayout::new(mru, size, 1., 30.);
        layout
            .thumbnails()
            .map(|(t, geo)| (t.id, geo))
            .collect::<Vec<_>>()
    };
    let previews = coords(&mru);
    assert_eq!(
        previews.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [a, b, c]
    );
    assert_eq!(previews[0].1.loc.x, previews[2].1.loc.x);
    assert_eq!(previews[0].1.loc.y, previews[1].1.loc.y);
    assert!(previews[0].1.loc.y < previews[2].1.loc.y);
    assert!(previews[0].1.loc.x < previews[1].1.loc.x);

    mru.forward();
    assert_eq!(mru.current_id, Some(b));
    assert_eq!(coords(&mru), previews);
    mru.forward();
    assert_eq!(mru.current_id, Some(a));
    mru.set_filter(MruFilter::AppId);
    assert_eq!(
        coords(&mru).iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [a, c]
    );
    let idx = mru.idx_of(a).unwrap();
    mru.remove_by_idx(idx);
    let layout = WorkspaceLayout::new(&mru, size, 1., 30.);
    assert_eq!(layout.rows.len(), 1);
    assert_eq!(layout.rows[0].workspace.label, "Workspace 2");
}

#[test]
fn workspace_layout_navigates_across_pages() {
    let thumbnails: Vec<_> = (0..6)
        .map(|_| {
            let mut thumb = create_thumbnail();
            thumb.size = Size::new(800, 450);
            thumb
        })
        .collect();
    let ids: Vec<_> = thumbnails.iter().map(|thumb| thumb.id).collect();
    let mut mru = WindowMru {
        thumbnails,
        workspace_rows: vec![
            workspace_row("Workspace 1", ids[..3].to_vec()),
            workspace_row("Workspace 2", ids[3..5].to_vec()),
            workspace_row("Workspace 3", vec![ids[5]]),
        ],
        current_id: Some(ids[2]),
        scope: MruScope::All,
        app_id_filter: None,
    };
    let adjacent = |mru: &WindowMru, direction| {
        WorkspaceLayout::new(mru, Size::new(700., 560.), 1., 10.).adjacent(direction)
    };
    let visible = |mru: &WindowMru| {
        let layout = WorkspaceLayout::new(mru, Size::new(700., 560.), 1., 10.);
        layout
            .thumbnails()
            .map(|(t, geo)| (t.id, geo))
            .collect::<Vec<_>>()
    };

    let previews = visible(&mru);
    assert_eq!(
        previews.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ids[2..5]
    );
    assert_eq!(adjacent(&mru, MruArrow::Right), None);
    assert_eq!(adjacent(&mru, MruArrow::Up), None);
    assert_eq!(adjacent(&mru, MruArrow::Left), Some(ids[1]));

    mru.set_current(ids[3]);
    let previews_after_pointer = visible(&mru);
    assert_eq!(previews_after_pointer[2..], previews[1..]);

    mru.set_current(ids[1]);
    assert_eq!(visible(&mru), previews_after_pointer);
    assert_eq!(adjacent(&mru, MruArrow::Right), Some(ids[2]));
    assert_eq!(adjacent(&mru, MruArrow::Down), Some(ids[4]));

    mru.set_current(ids[4]);
    assert_eq!(adjacent(&mru, MruArrow::Up), Some(ids[1]));
    assert_eq!(adjacent(&mru, MruArrow::Down), Some(ids[5]));

    mru.set_current(ids[5]);
    let previews = visible(&mru);
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].0, ids[5]);
    assert_eq!(adjacent(&mru, MruArrow::Down), None);
    assert_eq!(adjacent(&mru, MruArrow::Up), Some(ids[3]));
}

fn arbitrary_scope() -> impl Strategy<Value = MruScope> {
    prop_oneof![
        Just(MruScope::All),
        Just(MruScope::Output),
        Just(MruScope::Workspace),
    ]
}

fn arbitrary_filter() -> impl Strategy<Value = MruFilter> {
    prop_oneof![Just(MruFilter::All), Just(MruFilter::AppId)]
}

fn arbitrary_app_id() -> impl Strategy<Value = Option<String>> {
    prop_oneof![Just(None), Just(Some(1)), Just(Some(2))]
        .prop_map(|id| id.map(|id| format!("app-{id}")))
}

prop_compose! {
    fn arbitrary_thumbnail()(
        timestamp: Option<Duration>,
        on_current_output: bool,
        on_current_workspace: bool,
        app_id in arbitrary_app_id(),
    ) -> Thumbnail {
        let mut thumbnail = create_thumbnail();
        thumbnail.timestamp = timestamp;
        thumbnail.on_current_workspace = on_current_workspace;
        thumbnail.on_current_output = on_current_output;
        thumbnail.app_id = app_id;
        thumbnail
    }
}

prop_compose! {
    fn arbitrary_mru()(
        thumbnails in proptest::collection::vec(arbitrary_thumbnail(), 1..10),
    ) -> WindowMru {
        let current_id = thumbnails.first().map(|t| t.id);
        WindowMru {
            thumbnails,
            workspace_rows: Vec::new(),
            current_id,
            scope: MruScope::All,
            app_id_filter: None,
        }
    }
}

#[derive(Debug, Clone, Arbitrary)]
enum Op {
    Forward,
    Backward,
    First,
    Last,
    SetScope(#[proptest(strategy = "arbitrary_scope()")] MruScope),
    SetFilter(#[proptest(strategy = "arbitrary_filter()")] MruFilter),
    Remove(#[proptest(strategy = "1..10usize")] usize),
}

impl Op {
    fn apply(&self, mru: &mut WindowMru) {
        match self {
            Op::Forward => mru.forward(),
            Op::Backward => mru.backward(),
            Op::First => mru.first(),
            Op::Last => mru.last(),
            Op::SetScope(scope) => {
                mru.set_scope(*scope);
            }
            Op::SetFilter(filter) => {
                mru.set_filter(*filter);
            }
            Op::Remove(idx) => {
                if *idx < mru.thumbnails.len() {
                    mru.remove_by_idx(*idx);
                }
            }
        }
    }
}

fn check_ops(mru: &mut WindowMru, ops: &[Op]) {
    for op in ops {
        op.apply(mru);
        mru.verify_invariants();
    }
}

proptest! {
    #[test]
    fn random_operations_dont_panic(
        mut mru in arbitrary_mru(),
        ops: Vec<Op>,
    ) {
        check_ops(&mut mru, &ops);
    }
}
