use effect_std::{Effect, Ref, RunError};

use crate::support::{Plain, now};

#[test]
fn reads_and_writes_follow_effect_semantics() {
    let cell = Ref::make_unsafe(1_i32);

    assert_eq!(now(cell.get::<(), _>()), 1);
    now(cell.set::<(), _>(5));
    assert_eq!(now(cell.get_and_set::<(), _>(7)), 5);
    now(cell.update::<(), _>(|n| n + 1));
    assert_eq!(now(cell.update_and_get::<(), _>(|n| n * 2)), 16);
    assert_eq!(now(cell.get_and_update::<(), _>(|n| n - 6)), 16);
    assert_eq!(now(cell.modify::<_, (), _>(|n| (n * 10, n + 1))), 100);
    assert_eq!(now(cell.get::<(), _>()), 11);
}

#[test]
fn partial_updates_change_the_value_only_when_they_apply() {
    let cell = Ref::make_unsafe(String::from("draft"));

    now(cell.update_some::<(), _>(|_| None));
    assert_eq!(now(cell.get::<(), _>()), "draft");
    now(cell.update_some::<(), _>(|text| Some(format!("{text}!"))));
    assert_eq!(now(cell.get::<(), _>()), "draft!");

    assert_eq!(now(cell.modify_some::<_, (), _>(|text| (text.len(), None))), 6);
    assert_eq!(now(cell.get::<(), _>()), "draft!");
    let previous = now(cell.modify_some::<_, (), _>(|text| (text.clone(), Some(String::new()))));
    assert_eq!(previous, "draft!");
    assert_eq!(now(cell.get::<(), _>()), "");
}

#[test]
fn make_creates_a_fresh_cell_each_run() {
    let make: Plain<Ref<u8>> = Ref::make(3);
    let (first, second) = (now(make.clone()), now(make));

    now(first.set::<(), _>(9));
    assert_eq!(now(second.get::<(), _>()), 3);
}

#[test]
fn clones_share_the_cell() {
    let cell = Ref::make_unsafe(0_u8);
    let alias = cell.clone();

    now(alias.update::<(), _>(|n| n + 1));
    assert_eq!(now(cell.get::<(), _>()), 1);
}

#[test]
fn a_panicking_update_dies_and_leaves_the_value_unchanged() {
    let cell = Ref::make_unsafe(4_u8);
    let panicking: Plain<()> = cell.update(|_| panic!("bad update"));

    assert!(matches!(panicking.run_sync(), Err(RunError::Defect(_))));
    assert_eq!(now(cell.get::<(), _>()), 4);
}

#[tokio::test]
async fn ref_effects_unify_with_any_failure_type() {
    let cell = Ref::make_unsafe(2_u32);
    let program: Effect<u32, String> =
        cell.update(|n| n * 21).zip_right(cell.get()).flat_map(|n| {
            if n == 42 { Effect::succeed(n) } else { Effect::fail(String::from("wrong")) }
        });

    assert_eq!(program.run().await.ok(), Some(42));
}
